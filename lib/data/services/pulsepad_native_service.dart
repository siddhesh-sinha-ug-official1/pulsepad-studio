import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:ffi/ffi.dart';
import 'package:flutter/foundation.dart';
import 'package:pulsepad_studio/data/ffi/pulsepad_abi.dart';
import 'package:pulsepad_studio/data/services/native_rpc_worker.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';

/// Abstract engine contract enabling deterministic headless & widget testing alongside live DLL execution.
abstract interface class PulsePadBackend {
  bool get isNativeLoaded;
  int get nativeAbiVersion;
  int get nativeSnapshotSize;
  int get nativeSlotSize;
  String get lastError;

  EngineSnapshot pollSnapshot();
  void setEmergencyStop(bool active);
  bool dispatchCommand(Map<String, dynamic> payload);

  /// Lane 2 blocking probes (BT radio inquiry & WASAPI COM topology scans).
  Future<List<BtCandidate>> queryBtCandidates({bool activeInquiry = false});
  Future<AudioTopology> queryAudioTopology();

  /// Lane 1 serialized control/profile/driver RPCs.
  Future<DriverEnvModel> queryDriverEnv();
  Future<HidHideStatusModel?> hidhideWhitelistSelf();
  Future<HidHideStatusModel?> hidhideSetActive(bool active);
  Future<HidHideStatusModel?> hidhideSetCloak({
    required int slot,
    required int generation,
    required bool cloaked,
  });
  Future<ProfileStoreModel> getProfiles();
  Future<ProfileStoreModel?> upsertProfile(
    ControllerProfileModel profile, {
    bool flushNow = true,
  });
  Future<ProfileStoreModel?> setActiveProfile(String profileId);
  Future<ProfileStoreModel?> assignSlotProfile({
    required int slot,
    required int generation,
    required String profileId,
  });
  Future<ProfileStoreModel?> deleteProfile(String profileId);
  Future<bool> flushProfiles();

  /// Lane 1 non-blocking Component Package Manager & Self-Updater RPCs (`< 5 ms` dispatch).
  Future<ComponentInventoryModel> queryComponents();
  Future<ComponentTaskStatusModel?> checkComponentUpdates();
  Future<ComponentTaskStatusModel> queryComponentTaskStatus();
  Future<ComponentTaskStatusModel?> installOrUpdateComponent(
    ComponentId component,
  );
  Future<ComponentTaskStatusModel?> uninstallComponent(ComponentId component);
  Future<ComponentTaskStatusModel?> cancelComponentTask();

  void dispose();
}

/// Live `dart:ffi` service backed by `pulsepad_engine.dll` (ABI v4).
///
/// Architecture guarantees:
/// - Strict startup ABI v4 + byte-size verification (`8 / 352 / 3048 B`, 8 slots).
/// - Strict release-mode DLL resolution (`$exeDir\pulsepad_engine.dll` only).
/// - Reusable scratch snapshot pointer + zero-alloc cached inactive slot templates for 30 Hz polling.
/// - Two persistent background isolates (opening the DLL ONCE each):
///   - `_controlWorker` (Lane 1): FIFO profile/driver/HidHide RPCs.
///   - `_probeWorker` (Lane 2): BT inquiry & WASAPI topology scans with duplicate coalescing.
class PulsePadNativeService implements PulsePadBackend {
  static final List<ControllerSlotSnapshot> _inactiveSlotTemplates =
      List<ControllerSlotSnapshot>.generate(
        kPulsePadMaxSlots,
        (i) => ControllerSlotSnapshot(
          slotIndex: i,
          active: false,
          generationId: 0,
          model: ControllerModel.unknown,
          transport: ControllerTransport.unknown,
          fullExtendedMode: false,
          deviceName: '',
          btMac: const [0, 0, 0, 0, 0, 0],
          batteryPct: 0,
          chargingState: 0,
          jackFlags: 0,
          competingHandle: false,
          competingProcess: '',
          audioStreamingLive: false,
          activeAudioDest: 0,
          buttons: 0,
          lx: 128,
          ly: 128,
          rx: 128,
          ry: 128,
          l2: 0,
          r2: 0,
          gyroDps: const [0, 0, 0],
          accelG: const [0, 0, 0],
          touches: const [
            TouchPoint(active: false, trackingId: 0, x: 0, y: 0),
            TouchPoint(active: false, trackingId: 0, x: 0, y: 0),
          ],
          p50WriteUs: 0,
          p95WriteUs: 0,
          droppedTx: 0,
          droppedRxCrc: 0,
          rxHz: 0,
          asrcPpm: 0,
          hapticRmsL: 0,
          hapticRmsR: 0,
          fftBands: const [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
        growable: false,
      );
  PulsePadNativeService._(
    String dllPath,
    this._bindings,
    this._handle,
    this._scratchSnapshot,
  ) : _controlWorker = NativeRpcWorker(
        dllPath: dllPath,
        handleAddress: _handle.address,
        debugName: 'pulsepad-rpc-control',
      ),
      _probeWorker = NativeRpcWorker(
        dllPath: dllPath,
        handleAddress: _handle.address,
        debugName: 'pulsepad-rpc-probe',
      );

  final PulsePadNativeBindings _bindings;
  ffi.Pointer<PulsePadEngineHandle> _handle;
  final ffi.Pointer<PulsePadEngineSnapshotC> _scratchSnapshot;
  final NativeRpcWorker _controlWorker;
  final NativeRpcWorker _probeWorker;
  bool _disposed = false;
  String _lastError = '';

  // In-flight probe coalescing so rapid Refresh/Scan clicks never stack blocking OS scans.
  Future<List<BtCandidate>>? _inflightBtCache;
  Future<List<BtCandidate>>? _inflightBtActive;
  Future<AudioTopology>? _inflightAudioTopo;

  static PulsePadNativeService open({String? overrideDllPath}) {
    final dllPath = _resolveDllPath(overrideDllPath);
    final dylib = ffi.DynamicLibrary.open(dllPath);
    final bindings = PulsePadNativeBindings(dylib);

    final abi = bindings.abiVersion();
    if (abi != kPulsePadAbiVersion) {
      throw StateError(
        'PulsePad ABI version mismatch: native=$abi expected=$kPulsePadAbiVersion',
      );
    }

    final nativeSnapBytes = bindings.snapshotSize();
    final dartSnapBytes = ffi.sizeOf<PulsePadEngineSnapshotC>();
    if (nativeSnapBytes != dartSnapBytes) {
      throw StateError(
        'PulsePadEngineSnapshotC layout mismatch: native=$nativeSnapBytes dart=$dartSnapBytes',
      );
    }

    final nativeSlotBytes = bindings.slotSize();
    final dartSlotBytes = ffi.sizeOf<PulsePadSlotSnapshotC>();
    if (nativeSlotBytes != dartSlotBytes) {
      throw StateError(
        'PulsePadSlotSnapshotC layout mismatch: native=$nativeSlotBytes dart=$dartSlotBytes',
      );
    }

    final handle = bindings.engineCreate();
    if (handle == ffi.nullptr) {
      throw StateError('pulsepad_engine_create returned nullptr');
    }

    return PulsePadNativeService._(
      dllPath,
      bindings,
      handle,
      calloc<PulsePadEngineSnapshotC>(),
    );
  }

  static String _resolveDllPath(String? overridePath) {
    if (overridePath != null && overridePath.isNotEmpty) {
      return overridePath;
    }
    final exeDir = File(Platform.resolvedExecutable).parent.path;
    final bundled = '$exeDir\\pulsepad_engine.dll';
    if (kReleaseMode) {
      // Release builds strictly load the side-by-side DLL next to pulsepad_studio.exe
      // to eliminate CWD/PATH DLL-planting risks.
      return bundled;
    }
    final envPath = Platform.environment['PULSEPAD_ENGINE_DLL'];
    if (envPath != null && envPath.isNotEmpty && File(envPath).existsSync()) {
      return envPath;
    }
    final candidates = <String>[
      bundled,
      '${Directory.current.path}\\native\\target\\release\\pulsepad_engine.dll',
      '${Directory.current.path}\\native\\target\\debug\\pulsepad_engine.dll',
      'pulsepad_engine.dll',
    ];
    for (final path in candidates) {
      if (File(path).existsSync()) {
        return path;
      }
    }
    return bundled;
  }

  @override
  bool get isNativeLoaded => !_disposed && _handle != ffi.nullptr;

  @override
  int get nativeAbiVersion => _bindings.abiVersion();

  @override
  int get nativeSnapshotSize => _bindings.snapshotSize();

  @override
  int get nativeSlotSize => _bindings.slotSize();

  @override
  String get lastError => _lastError;

  String readLastError() {
    if (_disposed) return '';
    return using((arena) {
      const cap = 4096;
      final buf = arena<ffi.Uint8>(cap);
      final len = _bindings.lastError(buf, cap);
      if (len == 0) return '';
      return utf8.decode(buf.asTypedList(len), allowMalformed: true);
    });
  }

  @override
  EngineSnapshot pollSnapshot() {
    if (_disposed || _handle == ffi.nullptr) return EngineSnapshot.empty;
    final rc = _bindings.pollSnapshot(
      _handle,
      _scratchSnapshot,
      ffi.sizeOf<PulsePadEngineSnapshotC>(),
    );
    if (rc != 0) return EngineSnapshot.empty;

    final raw = _scratchSnapshot.ref;
    final slots = List<ControllerSlotSnapshot>.generate(kPulsePadMaxSlots, (i) {
      final s = raw.slots[i];
      if (s.active == 0) {
        return _inactiveSlotTemplates[i];
      }
      final lane = s.virtualOutputConnected;
      return ControllerSlotSnapshot(
        slotIndex: i,
        active: true,
        generationId: s.generationId,
        model: ControllerModel.fromCode(s.model),
        transport: ControllerTransport.fromCode(s.transport),
        fullExtendedMode: s.completeness != 0,
        deviceName: _readFixedUtf8(s.deviceNameUtf8, 64),
        btMac: [for (var k = 0; k < 6; k++) s.btMac[k]],
        batteryPct: s.batteryPct,
        chargingState: s.chargingState,
        jackFlags: s.jackFlags,
        competingHandle: s.competingHandle != 0,
        competingProcess: _readFixedUtf8(s.competingProcUtf8, 32),
        audioStreamingLive: s.audioStreamingLive != 0,
        activeAudioDest: s.activeAudioDest,
        buttons: s.buttons,
        lx: s.axes[0],
        ly: s.axes[1],
        rx: s.axes[2],
        ry: s.axes[3],
        l2: s.axes[4],
        r2: s.axes[5],
        gyroDps: [s.gyroDps[0], s.gyroDps[1], s.gyroDps[2]],
        accelG: [s.accelG[0], s.accelG[1], s.accelG[2]],
        touches: [
          TouchPoint(
            active: s.touches[0].active != 0,
            trackingId: s.touches[0].trackingId,
            x: s.touches[0].x,
            y: s.touches[0].y,
          ),
          TouchPoint(
            active: s.touches[1].active != 0,
            trackingId: s.touches[1].trackingId,
            x: s.touches[1].x,
            y: s.touches[1].y,
          ),
        ],
        p50WriteUs: s.p50WriteUs,
        p95WriteUs: s.p95WriteUs,
        droppedTx: s.droppedTx,
        droppedRxCrc: s.droppedRxCrc,
        rxHz: s.rxHz,
        asrcPpm: s.asrcPpm,
        hapticRmsL: s.hapticRmsLr[0],
        hapticRmsR: s.hapticRmsLr[1],
        fftBands: [for (var b = 0; b < 16; b++) s.fftBands[b]],
        virtualOutputMode: VirtualControllerMode.fromCode(s.virtualOutputMode),
        virtualOutputConnected: lane != 0,
        virtualLaneNumber: lane,
        hidhideCloaked: s.hidhideCloaked != 0,
        gameRumbleL: s.gameRumbleL,
        gameRumbleR: s.gameRumbleR,
        audioErrorCode: AudioErrorCode.fromCode(s.audioErrorCode),
        activeProfileId: _readFixedUtf8(s.activeProfileIdUtf8, 32),
        activeProfileName: _readFixedUtf8(s.activeProfileNameUtf8, 32),
      );
    }, growable: false);

    return EngineSnapshot(
      abiVersion: raw.abiVersion,
      osBuild: raw.osBuild,
      processLoopbackSupported: raw.processLoopbackSupported != 0,
      emergencyStopActive: raw.emergencyStopActive != 0,
      dsuRunning: raw.dsuRunning != 0,
      cuebusRunning: raw.cuebusRunning != 0,
      dsuSubscribers: raw.dsuSubscribers,
      activeControllerCount: raw.activeControllerCount,
      lastBtStatus: _readFixedUtf8(raw.lastBtStatusUtf8, 128),
      slots: slots,
      vigemInstalled: raw.vigemInstalled != 0,
      hidhideInstalled: raw.hidhideInstalled != 0,
      hidhideActive: raw.hidhideActive != 0,
      hidhideSelfWhitelisted: raw.hidhideSelfWhitelisted != 0,
      autoSwitchEnabled: raw.autoSwitchEnabled != 0,
      hidhideBusy: raw.hidhideBusy != 0,
      hidhideRecoveryPending: raw.hidhideRecoveryPending != 0,
      profilesCorruptRecovered: raw.profilesCorruptRecovered != 0,
      structuralSeq: raw.structuralSeq,
      audioTopologySeq: raw.audioTopologySeq,
      btAudioActiveCount: raw.btAudioActiveCount,
      xinputBusUsedCount: raw.xinputBusUsedCount,
      foregroundExe: _readFixedUtf8(raw.foregroundExeUtf8, 64),
    );
  }

  @override
  void setEmergencyStop(bool active) {
    if (_disposed || _handle == ffi.nullptr) return;
    _bindings.emergencyStop(_handle, active ? 1 : 0);
  }

  @override
  bool dispatchCommand(Map<String, dynamic> payload) {
    if (_disposed || _handle == ffi.nullptr) return false;
    final bytes = utf8.encode(jsonEncode(payload));
    if (bytes.isEmpty || bytes.length > 262144) return false;
    return using((arena) {
      final buf = arena<ffi.Uint8>(bytes.length);
      buf.asTypedList(bytes.length).setAll(0, bytes);
      final rc = _bindings.dispatchJsonCmd(_handle, buf, bytes.length);
      if (rc != 0) {
        _lastError = readLastError();
        return false;
      }
      return true;
    });
  }

  Future<String?> _invokeControl(Map<String, dynamic> req) async {
    if (_disposed || _handle == ffi.nullptr) return null;
    final res = await _controlWorker.invoke(jsonEncode(req));
    if (!res.ok) {
      _lastError = res.errorMessage;
      return null;
    }
    _lastError = '';
    return res.jsonText;
  }

  Future<String?> _invokeProbe(Map<String, dynamic> req) async {
    if (_disposed || _handle == ffi.nullptr) return null;
    final res = await _probeWorker.invoke(jsonEncode(req));
    if (!res.ok) {
      // Do not overwrite an active control error, and never let background probes clear control errors.
      if (_lastError.isEmpty) {
        _lastError = res.errorMessage;
      }
      return null;
    }
    return res.jsonText;
  }

  @override
  Future<List<BtCandidate>> queryBtCandidates({
    bool activeInquiry = false,
  }) {
    if (activeInquiry) {
      return _inflightBtActive ??= _runBtQuery(true).whenComplete(() {
        _inflightBtActive = null;
      });
    }
    return _inflightBtCache ??= _runBtQuery(false).whenComplete(() {
      _inflightBtCache = null;
    });
  }

  Map<String, dynamic>? _decodeJsonMap(String? text) {
    if (text == null || text.isEmpty) return null;
    try {
      final decoded = jsonDecode(text);
      return decoded is Map<String, dynamic> ? decoded : null;
    } catch (e) {
      _lastError = 'Invalid native JSON map: $e';
      return null;
    }
  }

  List<dynamic>? _decodeJsonList(String? text) {
    if (text == null || text.isEmpty) return null;
    try {
      final decoded = jsonDecode(text);
      return decoded is List<dynamic> ? decoded : null;
    } catch (e) {
      _lastError = 'Invalid native JSON list: $e';
      return null;
    }
  }

  Future<List<BtCandidate>> _runBtQuery(bool activeInquiry) async {
    final text = await _invokeProbe({
      'op': 'query_bt_candidates',
      'active_inquiry': activeInquiry,
    });
    final decoded = _decodeJsonList(text);
    if (decoded == null) return const [];
    return decoded
        .whereType<Map<String, dynamic>>()
        .map(BtCandidate.fromJson)
        .toList();
  }

  @override
  Future<AudioTopology> queryAudioTopology() {
    return _inflightAudioTopo ??= _runAudioTopo().whenComplete(() {
      _inflightAudioTopo = null;
    });
  }

  Future<AudioTopology> _runAudioTopo() async {
    final text = await _invokeProbe({'op': 'query_audio_topology'});
    final map = _decodeJsonMap(text);
    return map == null ? AudioTopology.empty : AudioTopology.fromJson(map);
  }

  @override
  Future<DriverEnvModel> queryDriverEnv() async {
    final text = await _invokeControl({'op': 'query_driver_env'});
    final map = _decodeJsonMap(text);
    return map == null ? const DriverEnvModel() : DriverEnvModel.fromJson(map);
  }

  @override
  Future<HidHideStatusModel?> hidhideWhitelistSelf() async {
    final text = await _invokeControl({'op': 'hidhide_whitelist_self'});
    final map = _decodeJsonMap(text);
    return map == null ? null : HidHideStatusModel.fromJson(map);
  }

  @override
  Future<HidHideStatusModel?> hidhideSetActive(bool active) async {
    final text = await _invokeControl({
      'op': 'hidhide_set_active',
      'active': active,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : HidHideStatusModel.fromJson(map);
  }

  @override
  Future<HidHideStatusModel?> hidhideSetCloak({
    required int slot,
    required int generation,
    required bool cloaked,
  }) async {
    final text = await _invokeControl({
      'op': 'hidhide_set_cloak',
      'slot': slot,
      'generation': generation,
      'cloaked': cloaked,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : HidHideStatusModel.fromJson(map);
  }

  @override
  Future<ProfileStoreModel> getProfiles() async {
    final text = await _invokeControl({'op': 'profiles_get'});
    final map = _decodeJsonMap(text);
    return map == null
        ? ProfileStoreModel.fallback()
        : ProfileStoreModel.fromJson(map);
  }

  @override
  Future<ProfileStoreModel?> upsertProfile(
    ControllerProfileModel profile, {
    bool flushNow = true,
  }) async {
    final text = await _invokeControl({
      'op': 'profile_upsert',
      'profile': profile.toRustJson(),
      'flush_now': flushNow,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ProfileStoreModel.fromJson(map);
  }

  @override
  Future<ProfileStoreModel?> setActiveProfile(String profileId) async {
    final text = await _invokeControl({
      'op': 'profile_set_active',
      'profile_id': profileId,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ProfileStoreModel.fromJson(map);
  }

  @override
  Future<ProfileStoreModel?> assignSlotProfile({
    required int slot,
    required int generation,
    required String profileId,
  }) async {
    final text = await _invokeControl({
      'op': 'profile_assign_slot',
      'slot': slot,
      'generation': generation,
      'profile_id': profileId,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ProfileStoreModel.fromJson(map);
  }

  @override
  Future<ProfileStoreModel?> deleteProfile(String profileId) async {
    final text = await _invokeControl({
      'op': 'profile_delete',
      'profile_id': profileId,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ProfileStoreModel.fromJson(map);
  }

  @override
  Future<bool> flushProfiles() async {
    final text = await _invokeControl({'op': 'profiles_flush'});
    return text != null;
  }

  @override
  Future<ComponentInventoryModel> queryComponents() async {
    final text = await _invokeControl({'op': 'components_query'});
    final map = _decodeJsonMap(text);
    return map == null
        ? ComponentInventoryModel.empty
        : ComponentInventoryModel.fromJson(map);
  }

  @override
  Future<ComponentTaskStatusModel?> checkComponentUpdates() async {
    final text = await _invokeControl({'op': 'components_check_updates'});
    final map = _decodeJsonMap(text);
    return map == null ? null : ComponentTaskStatusModel.fromJson(map);
  }

  @override
  Future<ComponentTaskStatusModel> queryComponentTaskStatus() async {
    final text = await _invokeControl({'op': 'components_task_status'});
    final map = _decodeJsonMap(text);
    return map == null
        ? ComponentTaskStatusModel.idle
        : ComponentTaskStatusModel.fromJson(map);
  }

  @override
  Future<ComponentTaskStatusModel?> installOrUpdateComponent(
    ComponentId component,
  ) async {
    final text = await _invokeControl({
      'op': 'components_install_or_update',
      'component': component.wireName,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ComponentTaskStatusModel.fromJson(map);
  }

  @override
  Future<ComponentTaskStatusModel?> uninstallComponent(
    ComponentId component,
  ) async {
    final text = await _invokeControl({
      'op': 'components_uninstall',
      'component': component.wireName,
    });
    final map = _decodeJsonMap(text);
    return map == null ? null : ComponentTaskStatusModel.fromJson(map);
  }

  @override
  Future<ComponentTaskStatusModel?> cancelComponentTask() async {
    final text = await _invokeControl({'op': 'components_cancel_task'});
    final map = _decodeJsonMap(text);
    return map == null ? null : ComponentTaskStatusModel.fromJson(map);
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _controlWorker.dispose();
    _probeWorker.dispose();
    if (_handle != ffi.nullptr) {
      _bindings.engineDestroy(_handle);
      _handle = ffi.nullptr;
    }
    calloc.free(_scratchSnapshot);
  }

  static String _readFixedUtf8(ffi.Array<ffi.Uint8> arr, int maxLen) {
    final bytes = <int>[];
    for (var i = 0; i < maxLen; i++) {
      final b = arr[i];
      if (b == 0) break;
      bytes.add(b);
    }
    if (bytes.isEmpty) return '';
    return utf8.decode(bytes, allowMalformed: true);
  }
}
