import 'dart:async';
import 'dart:ui' show AppExitType;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show ServicesBinding;
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';

/// Selected interactive zone on the Controller Hero canvas.
enum ControllerHeroRegion {
  buttons('Buttons & Remap'),
  sticks('Thumbsticks'),
  triggers('Triggers'),
  touchGyro('Touchpad & Gyro'),
  lighting('Lighting');

  const ControllerHeroRegion(this.label);
  final String label;
}

/// Power-scaled leaf-only telemetry stream.
///
/// Polling cadence adapts cleanly to OS lifecycle + Diagnostics drawer state:
/// - `hidden` / `paused` / `detached` -> **0 Hz** (`Timer` cancelled completely).
/// - `inactive` -> **2 Hz** (`500 ms`), or **15 Hz** (`66 ms`) while Diagnostics is open.
/// - `resumed` -> **30 Hz** (`33 ms`).
///
/// Only notifies listeners when the snapshot value actually changes (zero idle GPU churn).
class TelemetryNotifier extends ChangeNotifier {
  TelemetryNotifier(this._backend, {required this.onStructuralChange});

  final PulsePadBackend _backend;
  final void Function(EngineSnapshot snap) onStructuralChange;

  EngineSnapshot _snapshot = EngineSnapshot.empty;
  EngineSnapshot _lastNotifiedSnapshot = EngineSnapshot.empty;
  Timer? _timer;
  bool _running = false;
  bool _disposed = false;
  AppLifecycleState _lifecycle = AppLifecycleState.resumed;
  bool _diagnosticsOpen = false;
  bool _spectrumVisible = false;
  Duration? _activePeriod;

  int _lastStructuralSeq = -1;
  int _lastAudioTopologySeq = -1;
  int _lastActiveMask = -1;
  bool _lastEStop = false;
  String _lastBtMsg = '';
  String _lastFgExe = '';
  String _lastProfileSig = '';
  int _lastCloakMask = -1;
  int _lastVgSig = -1;
  int _lastDriverEnvSig = -1;

  EngineSnapshot get snapshot => _snapshot;
  bool get isPaused => _activePeriod == null;
  Duration? get currentPollPeriod => _activePeriod;

  void start() {
    _running = true;
    pollNow();
    _reconfigureTimer();
  }

  void setLifecycleState(AppLifecycleState state) {
    if (_lifecycle == state) return;
    _lifecycle = state;
    _reconfigureTimer();
    if (state == AppLifecycleState.resumed && !_disposed) {
      pollNow();
    }
  }

  void setDiagnosticsOpen(bool open) {
    if (_diagnosticsOpen == open) return;
    _diagnosticsOpen = open;
    _reconfigureTimer();
  }

  void setSpectrumVisible(bool visible) {
    _spectrumVisible = visible;
  }

  /// Legacy helper for direct pause/resume tests.
  void setPaused(bool paused) {
    setLifecycleState(
      paused ? AppLifecycleState.hidden : AppLifecycleState.resumed,
    );
  }

  Duration? _desiredPeriod() {
    if (!_running || _disposed) return null;
    return switch (_lifecycle) {
      AppLifecycleState.hidden ||
      AppLifecycleState.paused ||
      AppLifecycleState.detached => null,
      AppLifecycleState.inactive =>
        _diagnosticsOpen
            ? const Duration(milliseconds: 66)
            : const Duration(milliseconds: 500),
      AppLifecycleState.resumed => const Duration(milliseconds: 33),
    };
  }

  void _reconfigureTimer() {
    final desired = _desiredPeriod();
    if (desired == _activePeriod) return;
    _timer?.cancel();
    _timer = null;
    _activePeriod = desired;
    if (desired != null && !_disposed) {
      _timer = Timer.periodic(desired, (_) {
        if (!_disposed) {
          pollNow();
        }
      });
    }
  }

  void pollNow() {
    if (_disposed) return;
    final next = _backend.pollSnapshot();
    final changed = _diagnosticsOpen
        ? next != _lastNotifiedSnapshot
        : _hasPaintedDelta(
            _lastNotifiedSnapshot,
            next,
            includeSpectrum: _spectrumVisible,
          );
    _snapshot = next;
    if (changed) {
      _lastNotifiedSnapshot = next;
      notifyListeners();
    }

    var mask = 0;
    final profBuf = StringBuffer();
    var cloakMask = 0;
    var vgSig = 0;
    var errSig = 0;
    for (final s in next.slots) {
      if (s.active) {
        final bit = 1 << s.slotIndex;
        mask |= bit;
        profBuf.write(
          '${s.slotIndex}:${s.generationId}:${s.activeProfileId}:${s.virtualOutputMode.code}:${s.effectiveLaneNumber}:${s.audioErrorCode.code};',
        );
        if (s.hidhideCloaked) cloakMask |= bit;
        vgSig = (vgSig * 31) ^ ((s.slotIndex << 4) | s.effectiveLaneNumber);
        errSig = (errSig * 31) ^ s.audioErrorCode.code;
      }
    }
    final driverEnvSig =
        (next.vigemInstalled ? 1 : 0) |
        (next.hidhideInstalled ? 2 : 0) |
        (next.hidhideBusy ? 4 : 0) |
        (next.hidhideActive ? 8 : 0) |
        (next.hidhideSelfWhitelisted ? 16 : 0) |
        (next.btAudioActiveCount << 5) |
        (next.xinputBusUsedCount << 9);
    final profSig = '$profBuf#$errSig';
    final seqChanged =
        next.structuralSeq != 0 && next.structuralSeq != _lastStructuralSeq;
    final topoSeqChanged =
        next.audioTopologySeq != 0 &&
        next.audioTopologySeq != _lastAudioTopologySeq;
    if (seqChanged ||
        topoSeqChanged ||
        mask != _lastActiveMask ||
        next.emergencyStopActive != _lastEStop ||
        next.lastBtStatus != _lastBtMsg ||
        next.foregroundExe != _lastFgExe ||
        profSig != _lastProfileSig ||
        cloakMask != _lastCloakMask ||
        vgSig != _lastVgSig ||
        driverEnvSig != _lastDriverEnvSig) {
      _lastStructuralSeq = next.structuralSeq;
      _lastAudioTopologySeq = next.audioTopologySeq;
      _lastActiveMask = mask;
      _lastEStop = next.emergencyStopActive;
      _lastBtMsg = next.lastBtStatus;
      _lastFgExe = next.foregroundExe;
      _lastProfileSig = profSig;
      _lastCloakMask = cloakMask;
      _lastVgSig = vgSig;
      _lastDriverEnvSig = driverEnvSig;
      onStructuralChange(next);
    }
  }

  static bool _hasPaintedDelta(
    EngineSnapshot a,
    EngineSnapshot b, {
    required bool includeSpectrum,
  }) {
    if (a.structuralSeq != b.structuralSeq ||
        a.emergencyStopActive != b.emergencyStopActive ||
        a.activeControllerCount != b.activeControllerCount ||
        a.btAudioActiveCount != b.btAudioActiveCount ||
        a.xinputBusUsedCount != b.xinputBusUsedCount ||
        a.hidhideInstalled != b.hidhideInstalled ||
        a.hidhideBusy != b.hidhideBusy ||
        a.hidhideActive != b.hidhideActive ||
        a.slots.length != b.slots.length) {
      return true;
    }
    for (var i = 0; i < a.slots.length; i++) {
      final sa = a.slots[i];
      final sb = b.slots[i];
      if (sa.active != sb.active ||
          sa.generationId != sb.generationId ||
          sa.model != sb.model ||
          sa.batteryPct != sb.batteryPct ||
          sa.chargingState != sb.chargingState ||
          sa.jackFlags != sb.jackFlags ||
          sa.hidhideCloaked != sb.hidhideCloaked ||
          sa.virtualOutputMode != sb.virtualOutputMode ||
          sa.virtualLaneNumber != sb.virtualLaneNumber ||
          sa.audioErrorCode != sb.audioErrorCode ||
          sa.buttons != sb.buttons ||
          (sa.lx - sb.lx).abs() > 2 ||
          (sa.ly - sb.ly).abs() > 2 ||
          (sa.rx - sb.rx).abs() > 2 ||
          (sa.ry - sb.ry).abs() > 2 ||
          (sa.l2 - sb.l2).abs() > 1 ||
          (sa.l2 == 0) != (sb.l2 == 0) ||
          (sa.r2 - sb.r2).abs() > 1 ||
          (sa.r2 == 0) != (sb.r2 == 0) ||
          sa.hwMuteLatched != sb.hwMuteLatched ||
          sa.audioStreamingLive != sb.audioStreamingLive ||
          sa.touches.length != sb.touches.length) {
        return true;
      }
      for (var t = 0; t < sa.touches.length; t++) {
        if (sa.touches[t] != sb.touches[t]) return true;
      }
      if (includeSpectrum &&
          sa.audioStreamingLive &&
          sa.fftBands.length == sb.fftBands.length) {
        for (var f = 0; f < sa.fftBands.length; f++) {
          if ((sa.fftBands[f] - sb.fftBands[f]).abs() > 0.015) return true;
        }
      }
    }
    return false;
  }

  @override
  void dispose() {
    _disposed = true;
    _running = false;
    _activePeriod = null;
    _timer?.cancel();
    _timer = null;
    super.dispose();
  }
}

/// Event-driven studio state controller owning Profiles, Virtual Output, HidHide,
/// Audio Routing, Lighting, Adaptive Triggers, Bluetooth, Diagnostics Drawer, and System Tools.
///
/// Single source of truth: all editable hardware parameters live directly on
/// `currentProfile` (zero stale duplicate mirror fields).
class StudioViewModel extends ChangeNotifier {
  StudioViewModel(
    this.backend, {
    bool startPolling = true,
    int initialNavIndex = 0,
    Future<void> Function()? exitApp,
  }) : selectedNavIndex = initialNavIndex.clamp(0, 3),
       _exitApp =
           exitApp ??
           (() async {
             await ServicesBinding.instance.exitApplication(
               AppExitType.cancelable,
             );
           }) {
    telemetry = TelemetryNotifier(
      backend,
      onStructuralChange: _handleStructuralSnapshot,
    );
    telemetry.setSpectrumVisible(selectedNavIndex == 1);
    if (startPolling) {
      telemetry.start();
    } else {
      telemetry.pollNow();
    }
    unawaited(refreshAllEnvironment());
  }

  final PulsePadBackend backend;
  final Future<void> Function() _exitApp;
  late final TelemetryNotifier telemetry;

  int selectedSlotIndex = 0;
  /// 4 primary left-rail views: 0=Controls, 1=Audio&Haptics, 2=Lighting, 3=Devices & System.
  int selectedNavIndex;
  ControllerHeroRegion selectedHeroRegion = ControllerHeroRegion.buttons;

  /// Top-bar toggleable live Diagnostics Drawer (`0` widgets mounted when closed!).
  bool diagnosticsOpen = false;

  ProfileStoreModel profileStore = ProfileStoreModel.fallback();
  DriverEnvModel driverEnv = const DriverEnvModel();
  ComponentInventoryModel componentInventory = ComponentInventoryModel.empty;
  ComponentTaskStatusModel componentTask = ComponentTaskStatusModel.idle;
  bool rebootRecommendedBanner = false;
  AudioTopology audioTopology = AudioTopology.empty;
  List<BtCandidate> btCandidates = const [];
  bool btScanning = false;
  bool dsuEnabled = false;
  bool cuebusEnabled = false;

  /// Ephemeral per-slot Win11 Process Loopback PIDs & test rumble state (zero cross-pad bleed!).
  final Map<int, int> _sessionTargetPidBySlot = <int, int>{};
  final Map<int, (int, int)> _testRumbleBySlot = <int, (int, int)>{};
  final Map<int, Timer> _motorPulseTimersBySlot = <int, Timer>{};
  final Map<int, int> _lastGenBySlot = <int, int>{};
  /// Optimistic per-slot profile IDs + in-flight fork futures keyed by `(slotIndex, generationId)`
  /// so rapid slider drags trigger strictly ONE fork and rapid unplug+replug never cross-await.
  final Map<int, (int generation, String profileId)> _slotProfileOverride =
      <int, (int, String)>{};
  final Map<(int, int), Future<ControllerProfileModel?>> _pendingForkBySlot =
      <(int, int), Future<ControllerProfileModel?>>{};

  int sessionTargetPidForSlot(int slotIndex) =>
      _sessionTargetPidBySlot[slotIndex] ?? 0;

  (int, int) testRumbleForSlot(int slotIndex) =>
      _testRumbleBySlot[slotIndex] ?? (0, 0);

  int get sessionTargetPid => sessionTargetPidForSlot(selectedSlotIndex);
  int get testRumbleLeft => testRumbleForSlot(selectedSlotIndex).$1;
  int get testRumbleRight => testRumbleForSlot(selectedSlotIndex).$2;

  String? bannerMessage;
  bool _shownHidHideRecoveryNotice = false;
  bool _shownCorruptProfileNotice = false;
  bool _shownLastUpdateErrNotice = false;
  int _lastAudioTopologySeqSeen = 0;
  Timer? _topoRefreshTimer;
  Timer? _componentTaskTimer;
  bool _componentPollInFlight = false;
  bool _componentExitTriggered = false;
  int _profileEditSeq = 0;
  int _driverEnvSeq = 0;
  bool _disposed = false;

  EngineSnapshot get snapshot => telemetry.snapshot;

  List<ControllerSlotSnapshot> get activeSlots =>
      snapshot.slots.where((s) => s.active).toList(growable: false);

  ControllerSlotSnapshot? get selectedSlot {
    if (snapshot.slots.isEmpty) return null;
    if (selectedSlotIndex >= 0 &&
        selectedSlotIndex < snapshot.slots.length &&
        snapshot.slots[selectedSlotIndex].active) {
      return snapshot.slots[selectedSlotIndex];
    }
    for (final s in snapshot.slots) {
      if (s.active) return s;
    }
    return null;
  }

  CapabilityMatrix get selectedCapabilities {
    final slot = selectedSlot;
    if (slot == null) {
      // Offline preview defaults to DualSense BT capabilities so editing works before pad wakes.
      return CapabilityMatrix.forDevice(
        ControllerModel.dualSense,
        ControllerTransport.bluetooth,
      );
    }
    return slot.capabilities;
  }

  String _effectiveProfileIdForSlot(ControllerSlotSnapshot slot) {
    final ov = _slotProfileOverride[slot.slotIndex];
    if (ov != null && ov.$1 == slot.generationId) {
      return ov.$2;
    }
    // Consult the live snapshot for this (slotIndex, generationId) so closures that
    // captured a pre-fork ControllerSlotSnapshot never write back to the old shared profile.
    if (slot.slotIndex >= 0 && slot.slotIndex < snapshot.slots.length) {
      final live = snapshot.slots[slot.slotIndex];
      if (live.active &&
          live.generationId == slot.generationId &&
          live.activeProfileId.isNotEmpty) {
        return live.activeProfileId;
      }
    }
    return slot.activeProfileId.isNotEmpty
        ? slot.activeProfileId
        : profileStore.activeProfileId;
  }

  ControllerProfileModel profileForSlot(ControllerSlotSnapshot? slot) {
    if (slot != null) {
      final pid = _effectiveProfileIdForSlot(slot);
      final matched = profileStore.profiles
          .where((p) => p.id == pid)
          .firstOrNull;
      if (matched != null) return matched;
    }
    return profileStore.activeProfile;
  }

  /// Count how many currently connected active controllers share `profileId`.
  int activePadCountUsingProfile(String profileId) {
    var count = 0;
    for (final s in activeSlots) {
      if (_effectiveProfileIdForSlot(s) == profileId) count++;
    }
    return count;
  }

  bool isProfileSharedByOtherActivePads(ControllerSlotSnapshot? slot) {
    if (slot == null) return false;
    return activePadCountUsingProfile(_effectiveProfileIdForSlot(slot)) > 1;
  }

  /// True if `slot` cannot claim an XInput lane (`X1..X4`) because all 4 Windows XInput lanes are
  /// full — even when a concurrent audio error code (e.g. `btRadioBudgetFull`) occupies the shared
  /// slot `audioErrorCode` byte.
  bool isSlotXInputBusFull(ControllerSlotSnapshot? slot) {
    if (slot == null) return false;
    if (slot.audioErrorCode == AudioErrorCode.xinputBusFull) return true;
    final profile = profileForSlot(slot);
    return !slot.model.isXbox &&
        profile.virtualMode == VirtualControllerMode.xbox360 &&
        !slot.virtualOutputConnected &&
        snapshot.xinputBusUsedCount >= 4 &&
        driverEnv.vigemInstalled;
  }

  ControllerProfileModel get currentProfile => profileForSlot(selectedSlot);

  // Convenience getters directly backed by `currentProfile` (zero duplicate shadow state!)
  AudioRouteSettings get audioSettings => currentProfile.audio;
  HapticsDspSettings get hapticsSettings => currentProfile.hapticsDsp;
  TriggerSettings get triggerLeft => currentProfile.triggerLeft;
  TriggerSettings get triggerRight => currentProfile.triggerRight;
  LedSettings get ledSettings => currentProfile.leds;

  void _handleStructuralSnapshot(EngineSnapshot snap) {
    if (_disposed) return;
    final currentActive =
        selectedSlotIndex >= 0 &&
        selectedSlotIndex < snap.slots.length &&
        snap.slots[selectedSlotIndex].active;
    if (!currentActive) {
      final first = snap.slots.indexWhere((s) => s.active);
      if (first >= 0) {
        selectedSlotIndex = first;
      }
    }
    dsuEnabled = snap.dsuRunning;
    cuebusEnabled = snap.cuebusRunning;

    // Reconcile optimistic per-slot profile overrides AND purge per-slot ephemeral PID/rumble
    // state whenever a controller unplugs or a new controller generation reuses the slot.
    for (final s in snap.slots) {
      final prevGen = _lastGenBySlot[s.slotIndex];
      if (!s.active) {
        if (prevGen != null) {
          _lastGenBySlot.remove(s.slotIndex);
          _sessionTargetPidBySlot.remove(s.slotIndex);
          _testRumbleBySlot.remove(s.slotIndex);
          _cancelMotorPulseTimerForSlot(s.slotIndex);
        }
      } else {
        if (prevGen != null && prevGen != s.generationId) {
          _sessionTargetPidBySlot.remove(s.slotIndex);
          _testRumbleBySlot.remove(s.slotIndex);
          _cancelMotorPulseTimerForSlot(s.slotIndex);
        }
        _lastGenBySlot[s.slotIndex] = s.generationId;
      }
    }
    _slotProfileOverride.removeWhere((slotIdx, ov) {
      if (slotIdx < 0 || slotIdx >= snap.slots.length) return true;
      final s = snap.slots[slotIdx];
      return !s.active || s.generationId != ov.$1 || s.activeProfileId == ov.$2;
    });

    // Live-sync driver availability from ABI v4 snapshot so UI never stalls on stale boot state!
    if (snap.abiVersion >= 4) {
      driverEnv = DriverEnvModel(
        osBuild: snap.osBuild > 0 ? snap.osBuild : driverEnv.osBuild,
        processLoopbackSupported:
            snap.processLoopbackSupported || driverEnv.processLoopbackSupported,
        vigemInstalled: snap.vigemInstalled,
        duocontrollerInstalled: false,
        hidhide: driverEnv.hidhide.copyWith(
          installed: snap.hidhideInstalled,
          busy: snap.hidhideBusy,
          active: snap.hidhideActive,
          selfWhitelisted: snap.hidhideSelfWhitelisted,
        ),
      );
    }

    // Trailing-edge debounce WASAPI audio topology refresh on IMMNotificationClient hotplug bursts
    // so rapid OnDeviceAdded -> OnDeviceStateChanged(ACTIVE) sequences are never dropped!
    if (snap.audioTopologySeq != 0 &&
        snap.audioTopologySeq != _lastAudioTopologySeqSeen) {
      final prev = _lastAudioTopologySeqSeen;
      _lastAudioTopologySeqSeen = snap.audioTopologySeq;
      if (prev != 0) {
        _topoRefreshTimer?.cancel();
        _topoRefreshTimer = Timer(const Duration(milliseconds: 350), () {
          _topoRefreshTimer = null;
          if (!_disposed) {
            unawaited(refreshAudioTopology());
          }
        });
      }
    }

    if (snap.hidhideRecoveryPending && !_shownHidHideRecoveryNotice) {
      _shownHidHideRecoveryNotice = true;
      bannerMessage =
          'Recovered uncleaned HidHide cloaks from an interrupted previous session.';
    } else if (snap.profilesCorruptRecovered && !_shownCorruptProfileNotice) {
      _shownCorruptProfileNotice = true;
      bannerMessage =
          'Saved profile file was unreadable and backed up safely; defaults restored.';
    }

    notifyListeners();
  }

  /// Fast dedicated driver probe (never blocked by slow Bluetooth inquiry!).
  Future<void> refreshDriverEnv() async {
    final seq = ++_driverEnvSeq;
    try {
      final env = await backend.queryDriverEnv();
      if (_disposed) return;
      if (seq == _driverEnvSeq) {
        driverEnv = env;
      }
      telemetry.pollNow();
      notifyListeners();
    } catch (_) {
      // Keep current status gracefully in offline/test mode
    }
  }

  Future<void> refreshAllEnvironment() async {
    final editSeqBefore = _profileEditSeq;
    final envSeqBefore = _driverEnvSeq;
    Future<T?> guard<T>(Future<T> f) async {
      try {
        return await f;
      } catch (_) {
        return null;
      }
    }

    final results = await Future.wait<Object?>([
      guard(backend.getProfiles()),
      guard(backend.queryDriverEnv()),
      guard(backend.queryAudioTopology()),
      guard(backend.queryBtCandidates(activeInquiry: false)),
      guard(backend.queryComponents()),
    ]);
    if (_disposed) return;

    final profiles = results[0] as ProfileStoreModel?;
    final env = results[1] as DriverEnvModel?;
    final topo = results[2] as AudioTopology?;
    final bt = results[3] as List<BtCandidate>?;
    final comp = results[4] as ComponentInventoryModel?;

    if (profiles != null && _profileEditSeq == editSeqBefore) {
      profileStore = profiles;
    }
    if (env != null && _driverEnvSeq == envSeqBefore) {
      driverEnv = env;
    }
    if (topo != null) {
      _applyAudioTopology(topo);
    }
    if (bt != null) {
      btCandidates = bt;
    }
    if (comp != null) {
      componentInventory = comp;
      if (!_shownLastUpdateErrNotice &&
          comp.lastUpdateError != null &&
          comp.lastUpdateError!.isNotEmpty) {
        _shownLastUpdateErrNotice = true;
        bannerMessage = 'Previous update notice: ${comp.lastUpdateError}';
      }
    }
    notifyListeners();
  }

  /// Offline refresh of local component/driver inventory (0 network requests).
  Future<void> refreshComponents() async {
    try {
      final inv = await backend.queryComponents();
      if (_disposed) return;
      componentInventory = inv;
      notifyListeners();
    } catch (_) {
      // Preserve current view gracefully in offline/test mode
    }
  }

  /// User-triggered on-demand update check (zero background/automatic network traffic).
  Future<void> checkComponentUpdates() async {
    if (componentTask.isRunning) return;
    final status = await backend.checkComponentUpdates();
    if (_disposed) return;
    if (status == null) {
      bannerMessage = backend.lastError.isNotEmpty
          ? backend.lastError
          : 'Could not start update check.';
      notifyListeners();
      return;
    }
    _applyComponentTaskStatus(status);
  }

  /// User-confirmed install or in-place update for a managed component.
  Future<void> installOrUpdateComponent(ComponentId component) async {
    if (componentTask.isRunning) return;
    final status = await backend.installOrUpdateComponent(component);
    if (_disposed) return;
    if (status == null) {
      bannerMessage = backend.lastError.isNotEmpty
          ? backend.lastError
          : 'Could not start ${component.defaultTitle} installation.';
      notifyListeners();
      return;
    }
    _applyComponentTaskStatus(status);
  }

  /// User-confirmed safe uninstall for PulsePad Studio, ViGEmBus, or HidHide.
  Future<void> uninstallComponent(ComponentId component) async {
    if (componentTask.isRunning) return;
    final status = await backend.uninstallComponent(component);
    if (_disposed) return;
    if (status == null) {
      bannerMessage = backend.lastError.isNotEmpty
          ? backend.lastError
          : 'Could not start ${component.defaultTitle} uninstall.';
      notifyListeners();
      return;
    }
    _applyComponentTaskStatus(status);
  }

  Future<void> cancelComponentTask() async {
    final status = await backend.cancelComponentTask();
    if (_disposed || status == null) return;
    _applyComponentTaskStatus(status);
  }

  void dismissRebootBanner() {
    rebootRecommendedBanner = false;
    notifyListeners();
  }

  void _applyComponentTaskStatus(ComponentTaskStatusModel status) {
    componentTask = status;
    if (status.isRunning) {
      _componentTaskTimer ??= Timer.periodic(
        const Duration(milliseconds: 250),
        (_) => unawaited(_pollComponentTask()),
      );
      notifyListeners();
      return;
    }

    _componentTaskTimer?.cancel();
    _componentTaskTimer = null;

    if (status.rebootRecommended) {
      rebootRecommendedBanner = true;
    }
    if (status.state == ComponentTaskState.failed &&
        status.error != null &&
        status.error!.isNotEmpty) {
      bannerMessage = status.error;
    } else if (status.message.isNotEmpty && status.isTerminal) {
      bannerMessage = status.message;
    }

    notifyListeners();
    unawaited(refreshComponents());
    unawaited(refreshDriverEnv());

    if (status.requiresAppExit && !_componentExitTriggered) {
      _componentExitTriggered = true;
      unawaited(_performCleanHandoffExit());
    }
  }

  Future<void> _pollComponentTask() async {
    if (_disposed || _componentPollInFlight) return;
    _componentPollInFlight = true;
    try {
      final next = await backend.queryComponentTaskStatus();
      if (_disposed) return;
      _applyComponentTaskStatus(next);
    } catch (_) {
      // Keep polling safely until cancelled or disposed
    } finally {
      _componentPollInFlight = false;
    }
  }

  Future<void> _performCleanHandoffExit() async {
    await flushProfilesForExit();
    if (!_disposed) {
      await _exitApp();
    }
  }

  void selectNav(int index) {
    final clamped = index.clamp(0, 3);
    if (selectedNavIndex == clamped) return;
    selectedNavIndex = clamped;
    telemetry.setSpectrumVisible(clamped == 1);
    notifyListeners();
  }

  void toggleDiagnostics([bool? open]) {
    final next = open ?? !diagnosticsOpen;
    if (diagnosticsOpen == next) return;
    diagnosticsOpen = next;
    telemetry.setDiagnosticsOpen(next);
    notifyListeners();
  }

  void selectSlot(int slotIndex) {
    if (selectedSlotIndex == slotIndex) return;
    selectedSlotIndex = slotIndex;
    notifyListeners();
  }

  void selectHeroRegion(ControllerHeroRegion region) {
    selectedHeroRegion = region;
    if (region == ControllerHeroRegion.lighting) {
      selectedNavIndex = 2;
    } else {
      selectedNavIndex = 0;
    }
    telemetry.setSpectrumVisible(false);
    notifyListeners();
  }

  void setEmergencyStop(bool active) {
    backend.setEmergencyStop(active);
    if (active) {
      _cancelAllMotorPulseTimers();
      _testRumbleBySlot.clear();
      bannerMessage =
          'Emergency Stop active - rumble, triggers, and audio silenced.';
    } else {
      bannerMessage = 'Emergency Stop released.';
    }
    telemetry.pollNow();
    notifyListeners();
  }

  void rescanControllers() {
    backend.dispatchCommand({'cmd': 'rescan'});
    unawaited(refreshAllEnvironment());
  }

  // ---- Profiles & Auto-Switching (Unified Single Pipeline) ----

  Future<void> applyProfile(String profileId) async {
    final seq = ++_profileEditSeq;
    profileStore = profileStore.copyWith(activeProfileId: profileId);
    _slotProfileOverride.clear();
    notifyListeners();
    final updated = await backend.setActiveProfile(profileId);
    if (_disposed) return;
    if (updated != null) {
      if (seq == _profileEditSeq) {
        profileStore = updated;
      }
    } else if (backend.lastError.isNotEmpty) {
      bannerMessage = 'Could not switch profile: ${backend.lastError}';
    }
    telemetry.pollNow();
    notifyListeners();
  }

  /// Unified profile mutation path (`profile_upsert`).
  /// - Slider drags pass `flushNow: false` (immediate RAM + hardware update, 150 ms debounced disk write).
  /// - Discrete toggles, dropdowns, `onChangeEnd`, and creates pass `flushNow: true` (durable disk write).
  /// Returns `true` if the native backend accepted and persisted/applied the edit.
  Future<bool> saveProfileEdits(
    ControllerProfileModel updated, {
    bool flushNow = true,
  }) async {
    final seq = ++_profileEditSeq;
    final nextList = [
      for (final p in profileStore.profiles)
        if (p.id == updated.id) updated else p,
      if (!profileStore.profiles.any((p) => p.id == updated.id)) updated,
    ];
    profileStore = profileStore.copyWith(profiles: nextList);
    notifyListeners();

    final persisted = await backend.upsertProfile(updated, flushNow: flushNow);
    if (_disposed) return false;
    if (persisted != null) {
      if (seq == _profileEditSeq) {
        profileStore = persisted;
        notifyListeners();
      }
      return true;
    }
    if (flushNow && backend.lastError.isNotEmpty) {
      bannerMessage = 'Could not save profile changes: ${backend.lastError}';
      notifyListeners();
    }
    return false;
  }

  Future<void> createCustomProfile(
    String name,
    ControllerProfileModel base,
  ) async {
    final rawSlug = name
        .toLowerCase()
        .replaceAll(RegExp(r'[^a-z0-9]+'), '-')
        .replaceAll(RegExp(r'^-|-$'), '');
    final baseSlug = rawSlug.isEmpty ? 'custom' : rawSlug;
    // Cap slug to 26 ASCII chars so '<slug>-<4 digits>' always fits Rust MAX_PROFILE_ID_LEN (31 B).
    final cappedSlug = baseSlug.length > 26
        ? baseSlug.substring(0, 26).replaceAll(RegExp(r'-$'), '')
        : baseSlug;
    final id =
        '${cappedSlug.isEmpty ? 'custom' : cappedSlug}-${DateTime.now().millisecondsSinceEpoch % 10000}';
    final created = base.copyWith(
      id: id,
      name: name.trim(),
      builtIn: false,
      linkedExecutables: const [],
    );
    final ok = await saveProfileEdits(created, flushNow: true);
    if (!ok || _disposed) return;
    final slot = selectedSlot;
    if (slot != null) {
      // Assign strictly to the focused controller so other connected pads keep their own profiles!
      await assignProfileToSlot(slot, id);
    } else {
      await applyProfile(id);
    }
  }

  Future<void> deleteCustomProfile(String profileId) async {
    final seq = ++_profileEditSeq;
    _slotProfileOverride.removeWhere((_, ov) => ov.$2 == profileId);
    final updated = await backend.deleteProfile(profileId);
    if (_disposed) return;
    if (updated != null) {
      if (seq == _profileEditSeq) {
        profileStore = updated;
      }
    } else if (backend.lastError.isNotEmpty) {
      bannerMessage = 'Could not delete profile: ${backend.lastError}';
    }
    telemetry.pollNow();
    notifyListeners();
  }

  void setAutoSwitch(bool enabled) {
    _profileEditSeq++;
    profileStore = profileStore.copyWith(autoSwitchEnabled: enabled);
    backend.dispatchCommand({'cmd': 'set_auto_switch', 'enabled': enabled});
    notifyListeners();
  }

  Future<void> flushProfilesForExit() async {
    try {
      await backend.flushProfiles().timeout(
        const Duration(milliseconds: 1200),
      );
    } catch (_) {
      // Native Win32 OnDestroy / WM_ENDSESSION performs a secondary synchronous flush.
    }
  }

  /// Assign a specific profile strictly to one physical controller slot (persisted per hardware device!).
  Future<bool> assignProfileToSlot(
    ControllerSlotSnapshot slot,
    String profileId,
  ) async {
    final editSeqBefore = _profileEditSeq;
    _slotProfileOverride[slot.slotIndex] = (slot.generationId, profileId);
    notifyListeners();
    final updated = await backend.assignSlotProfile(
      slot: slot.slotIndex,
      generation: slot.generationId,
      profileId: profileId,
    );
    if (_disposed) return false;
    final ok = updated != null;
    if (ok) {
      if (_profileEditSeq == editSeqBefore) {
        profileStore = updated;
      }
    } else {
      final cur = _slotProfileOverride[slot.slotIndex];
      if (cur != null && cur.$1 == slot.generationId && cur.$2 == profileId) {
        _slotProfileOverride.remove(slot.slotIndex);
      }
      if (backend.lastError.isNotEmpty) {
        bannerMessage =
            'Could not assign profile to ${slot.padLabel}: ${backend.lastError}';
      }
    }
    telemetry.pollNow();
    notifyListeners();
    return ok;
  }

  /// Clone a slot's currently shared profile into an independent per-pad copy and bind it to `slot`.
  /// Race-safe & fail-closed: keyed by `(slotIndex, generationId)`, establishes optimistic state
  /// synchronously BEFORE awaiting IPC, and cleanly rolls back phantom entries on RPC failure.
  Future<ControllerProfileModel?> cloneProfileForSlot(
    ControllerSlotSnapshot slot, {
    String? customName,
  }) {
    final forkKey = (slot.slotIndex, slot.generationId);
    final inflight = _pendingForkBySlot[forkKey];
    if (inflight != null) {
      return inflight;
    }
    final base = profileForSlot(slot);
    final label = customName ?? '${slot.model.shortLabel} (${slot.padLabel})';
    final rawSlug = label
        .toLowerCase()
        .replaceAll(RegExp(r'[^a-z0-9]+'), '-')
        .replaceAll(RegExp(r'^-|-$'), '');
    final baseSlug = rawSlug.isEmpty ? 'pad' : rawSlug;
    final cappedSlug = baseSlug.length > 22
        ? baseSlug.substring(0, 22).replaceAll(RegExp(r'-$'), '')
        : baseSlug;
    final id =
        '${cappedSlug.isEmpty ? 'pad' : cappedSlug}-${DateTime.now().microsecondsSinceEpoch % 1000000}';
    final created = base.copyWith(
      id: id,
      name: label,
      description:
          'Independent per-controller settings for ${slot.model.label} (${slot.padLabel}).',
      builtIn: false,
      linkedExecutables: const [],
    );

    // Synchronously install the cloned profile + slot override so concurrent frames reuse it.
    profileStore = profileStore.copyWith(
      profiles: [...profileStore.profiles, created],
    );
    _slotProfileOverride[slot.slotIndex] = (slot.generationId, id);
    notifyListeners();

    late final Future<ControllerProfileModel?> future;
    future = () async {
      try {
        final saved = await saveProfileEdits(created, flushNow: true);
        if (!saved || _disposed) {
          _rollbackFailedFork(slot, id);
          return null;
        }
        final assigned = await assignProfileToSlot(slot, id);
        if (!assigned || _disposed) {
          _rollbackFailedFork(slot, id);
          return null;
        }
        return profileStore.profiles.where((p) => p.id == id).firstOrNull ??
            created;
      } finally {
        if (identical(_pendingForkBySlot[forkKey], future)) {
          _pendingForkBySlot.remove(forkKey);
        }
      }
    }();
    _pendingForkBySlot[forkKey] = future;
    return future;
  }

  void _rollbackFailedFork(ControllerSlotSnapshot slot, String phantomId) {
    final cur = _slotProfileOverride[slot.slotIndex];
    if (cur != null && cur.$1 == slot.generationId && cur.$2 == phantomId) {
      _slotProfileOverride.remove(slot.slotIndex);
    }
    if (profileStore.profiles.any((p) => p.id == phantomId)) {
      profileStore = profileStore.copyWith(
        profiles: profileStore.profiles.where((p) => p.id != phantomId).toList(),
      );
    }
    if (!_disposed) {
      notifyListeners();
    }
  }

  bool _isSlotStillAlive(ControllerSlotSnapshot slot) {
    if (slot.slotIndex < 0 || slot.slotIndex >= snapshot.slots.length) {
      return false;
    }
    final live = snapshot.slots[slot.slotIndex];
    return live.active && live.generationId == slot.generationId;
  }

  /// Edit one specific controller's profile safely without bleeding changes onto other connected pads:
  /// if another active controller currently shares `slot`'s profile and `autoForkIfShared` is true,
  /// automatically forks a dedicated per-pad profile first. Fails closed (never mutates a shared
  /// profile) if fork fails or if the controller disconnects mid-fork!
  Future<void> editSlotProfile(
    ControllerSlotSnapshot slot,
    ControllerProfileModel Function(ControllerProfileModel current) transform, {
    bool flushNow = true,
    bool autoForkIfShared = true,
  }) async {
    final forkKey = (slot.slotIndex, slot.generationId);
    Future<ControllerProfileModel?>? waitFork;
    if (autoForkIfShared && isProfileSharedByOtherActivePads(slot)) {
      waitFork = cloneProfileForSlot(slot);
    } else {
      waitFork = _pendingForkBySlot[forkKey];
    }
    if (waitFork != null) {
      final forked = await waitFork;
      if (forked == null || _disposed) return;
    }
    if (_disposed || !_isSlotStillAlive(slot)) return;
    if (autoForkIfShared && isProfileSharedByOtherActivePads(slot)) return;
    final base = profileForSlot(slot);
    final next = transform(base);
    await saveProfileEdits(next, flushNow: flushNow);
  }

  /// Auto-assign distinct lightbar colors and 5-dot player masks across all connected Sony pads (P1..P8).
  Future<void> autoAssignPlayerColorsAndDots() async {
    const palette = <(int, int, int, int)>[
      (0, 184, 255, 0x04), // P1 Cyan, center dot
      (0, 230, 118, 0x0A), // P2 Emerald, 2 dots
      (245, 158, 11, 0x15), // P3 Amber, 3 dots
      (168, 85, 247, 0x1B), // P4 Violet, 4 dots
      (239, 68, 68, 0x1F), // P5 Crimson, 5 dots
      (59, 130, 246, 0x01), // P6 Indigo
      (20, 184, 166, 0x11), // P7 Teal
      (226, 232, 240, 0x0E), // P8 Arctic White
    ];
    final sonySlots = activeSlots
        .where((s) => s.capabilities.hasAnyLighting)
        .toList(growable: false);
    for (var i = 0; i < sonySlots.length; i++) {
      final s = sonySlots[i];
      final (r, g, b, mask) = palette[i % palette.length];
      await editSlotProfile(
        s,
        (p) => p.copyWith(
          leds: p.leds.copyWith(r: r, g: g, b: b, playerLedMask: mask),
        ),
        flushNow: true,
        autoForkIfShared: true,
      );
    }
    if (!_disposed && sonySlots.isNotEmpty) {
      bannerMessage =
          'Assigned unique player colors & indicator dots across ${sonySlots.length} controller${sonySlots.length == 1 ? '' : 's'}.';
      notifyListeners();
    }
  }

  // ---- Virtual Output (ViGEmBus) & HidHide Cloaking ----

  Future<void> setVirtualOutputMode(
    VirtualControllerMode mode, {
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot != null) {
      await editSlotProfile(
        slot,
        (p) => p.copyWith(virtualMode: mode),
        flushNow: true,
      );
    } else {
      await saveProfileEdits(
        currentProfile.copyWith(virtualMode: mode),
        flushNow: true,
      );
    }
  }

  Future<void> toggleSlotHidHideCloak(
    bool cloaked, {
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot == null) return;
    final status = await backend.hidhideSetCloak(
      slot: slot.slotIndex,
      generation: slot.generationId,
      cloaked: cloaked,
    );
    if (_disposed) return;
    if (status != null) {
      driverEnv = DriverEnvModel(
        osBuild: driverEnv.osBuild,
        processLoopbackSupported: driverEnv.processLoopbackSupported,
        vigemInstalled: driverEnv.vigemInstalled,
        duocontrollerInstalled: driverEnv.duocontrollerInstalled,
        hidhide: status,
      );
      bannerMessage = cloaked
          ? '${slot.padLabel} (${slot.model.shortLabel}) hidden from games - double-input prevented.'
          : '${slot.padLabel} (${slot.model.shortLabel}) visible to games again.';
    } else if (backend.lastError.isNotEmpty) {
      bannerMessage = 'HidHide cloak update failed: ${backend.lastError}';
    }
    telemetry.pollNow();
    notifyListeners();
  }

  Future<void> whitelistSelfInHidHide() async {
    final status = await backend.hidhideWhitelistSelf();
    if (_disposed) return;
    if (status != null) {
      driverEnv = DriverEnvModel(
        osBuild: driverEnv.osBuild,
        processLoopbackSupported: driverEnv.processLoopbackSupported,
        vigemInstalled: driverEnv.vigemInstalled,
        duocontrollerInstalled: driverEnv.duocontrollerInstalled,
        hidhide: status,
      );
      bannerMessage = 'PulsePad Studio added to HidHide allow-list.';
    } else if (backend.lastError.isNotEmpty) {
      bannerMessage = 'HidHide allow-list failed: ${backend.lastError}';
    }
    notifyListeners();
  }

  Future<void> setHidHideActive(bool active) async {
    final status = await backend.hidhideSetActive(active);
    if (_disposed) return;
    if (status != null) {
      driverEnv = DriverEnvModel(
        osBuild: driverEnv.osBuild,
        processLoopbackSupported: driverEnv.processLoopbackSupported,
        vigemInstalled: driverEnv.vigemInstalled,
        duocontrollerInstalled: driverEnv.duocontrollerInstalled,
        hidhide: status,
      );
      bannerMessage = active
          ? 'HidHide cloaking enabled.'
          : 'HidHide cloaking paused.';
    } else if (backend.lastError.isNotEmpty) {
      bannerMessage = 'HidHide toggle failed: ${backend.lastError}';
    }
    telemetry.pollNow();
    notifyListeners();
  }

  // ---- Persistent Audio, Haptics, Triggers & Lighting Helpers ----

  /// Field-level audio mutation applied against the latest post-fork profile so rapid multi-control
  /// edits during async auto-fork never clobber one another.
  Future<void> editAudioSettings(
    AudioRouteSettings Function(AudioRouteSettings current) transform, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot != null) {
      await editSlotProfile(
        slot,
        (p) => p.copyWith(audio: transform(p.audio)),
        flushNow: flushNow,
      );
    } else {
      await saveProfileEdits(
        currentProfile.copyWith(audio: transform(currentProfile.audio)),
        flushNow: flushNow,
      );
    }
  }

  Future<void> updateAudioSettings(
    AudioRouteSettings next, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) => editAudioSettings((_) => next, flushNow: flushNow, targetSlot: targetSlot);

  void setSessionTargetPidForSlot(ControllerSlotSnapshot slot, int targetPid) {
    _sessionTargetPidBySlot[slot.slotIndex] = targetPid;
    backend.dispatchCommand({
      'cmd': 'set_session_target_pid',
      'slot': slot.slotIndex,
      'generation': slot.generationId,
      'target_pid': targetPid,
    });
    notifyListeners();
  }

  void setSessionTargetPid(int targetPid) {
    final slot = selectedSlot;
    if (slot != null) {
      setSessionTargetPidForSlot(slot, targetPid);
    } else {
      _sessionTargetPidBySlot[selectedSlotIndex] = targetPid;
      notifyListeners();
    }
  }

  Future<void> editHapticsSettings(
    HapticsDspSettings Function(HapticsDspSettings current) transform, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot != null) {
      await editSlotProfile(
        slot,
        (p) => p.copyWith(hapticsDsp: transform(p.hapticsDsp)),
        flushNow: flushNow,
      );
    } else {
      await saveProfileEdits(
        currentProfile.copyWith(hapticsDsp: transform(currentProfile.hapticsDsp)),
        flushNow: flushNow,
      );
    }
  }

  Future<void> updateHapticsSettings(
    HapticsDspSettings next, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) => editHapticsSettings(
    (_) => next,
    flushNow: flushNow,
    targetSlot: targetSlot,
  );

  Future<void> updateTriggers({
    TriggerSettings? left,
    TriggerSettings? right,
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot != null) {
      await editSlotProfile(
        slot,
        (p) => p.copyWith(triggerLeft: left, triggerRight: right),
        flushNow: flushNow,
      );
    } else {
      await saveProfileEdits(
        currentProfile.copyWith(triggerLeft: left, triggerRight: right),
        flushNow: flushNow,
      );
    }
  }

  Future<void> editLeds(
    LedSettings Function(LedSettings current) transform, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) async {
    final slot = targetSlot ?? selectedSlot;
    if (slot != null) {
      await editSlotProfile(
        slot,
        (p) => p.copyWith(leds: transform(p.leds)),
        flushNow: flushNow,
      );
    } else {
      await saveProfileEdits(
        currentProfile.copyWith(leds: transform(currentProfile.leds)),
        flushNow: flushNow,
      );
    }
  }

  Future<void> updateLeds(
    LedSettings next, {
    bool flushNow = true,
    ControllerSlotSnapshot? targetSlot,
  }) => editLeds((_) => next, flushNow: flushNow, targetSlot: targetSlot);

  // ---- Ephemeral Diagnostics Test Bench Controls (Per-Slot Isolated!) ----

  void setTestRumbleForSlot(
    ControllerSlotSnapshot slot,
    int left,
    int right,
  ) {
    _cancelMotorPulseTimerForSlot(slot.slotIndex);
    final cl = left.clamp(0, 255);
    final cr = right.clamp(0, 255);
    _testRumbleBySlot[slot.slotIndex] = (cl, cr);
    backend.dispatchCommand({
      'cmd': 'set_rumble',
      'slot': slot.slotIndex,
      'generation': slot.generationId,
      'left': cl,
      'right': cr,
    });
    notifyListeners();
  }

  void setTestRumble(int left, int right) {
    final slot = selectedSlot;
    if (slot != null) {
      setTestRumbleForSlot(slot, left, right);
    } else {
      _cancelMotorPulseTimerForSlot(selectedSlotIndex);
      _testRumbleBySlot[selectedSlotIndex] = (
        left.clamp(0, 255),
        right.clamp(0, 255),
      );
      notifyListeners();
    }
  }

  /// Pulses both motors on a specific controller for exactly 2 seconds and auto-stops THAT EXACT
  /// `(slot, generation)` cleanly — even if the user switches selected pads mid-pulse!
  void pulseMotors2s({ControllerSlotSnapshot? targetSlot}) {
    final slot = targetSlot ?? selectedSlot;
    if (slot == null || snapshot.emergencyStopActive) return;
    final targetIndex = slot.slotIndex;
    final targetGen = slot.generationId;
    setTestRumbleForSlot(slot, 160, 120);
    _motorPulseTimersBySlot[targetIndex] = Timer(const Duration(seconds: 2), () {
      _motorPulseTimersBySlot.remove(targetIndex);
      if (!_disposed) {
        _testRumbleBySlot[targetIndex] = (0, 0);
        backend.dispatchCommand({
          'cmd': 'set_rumble',
          'slot': targetIndex,
          'generation': targetGen,
          'left': 0,
          'right': 0,
        });
        notifyListeners();
      }
    });
  }

  void _cancelMotorPulseTimerForSlot(int slotIndex) {
    _motorPulseTimersBySlot.remove(slotIndex)?.cancel();
  }

  void _cancelAllMotorPulseTimers() {
    for (final t in _motorPulseTimersBySlot.values) {
      t.cancel();
    }
    _motorPulseTimersBySlot.clear();
  }

  void playTestChirp({
    required bool hapticsAlso,
    ControllerSlotSnapshot? targetSlot,
  }) {
    final slot = targetSlot ?? selectedSlot;
    if (slot == null) return;
    backend.dispatchCommand({
      'cmd': 'play_test_chirp',
      'slot': slot.slotIndex,
      'generation': slot.generationId,
      'haptics_also': hapticsAlso,
    });
  }

  // ---- Bluetooth, Audio Topology, DSU & CueBus ----

  void _applyAudioTopology(AudioTopology topo) {
    audioTopology = topo;
    final validPids = topo.sessions.map((s) => s.pid).toSet();
    final staleEntries = _sessionTargetPidBySlot.entries
        .where((e) => e.value > 0 && !validPids.contains(e.value))
        .map((e) => e.key)
        .toList();
    for (final slotIdx in staleEntries) {
      _sessionTargetPidBySlot[slotIdx] = 0;
      if (slotIdx >= 0 &&
          slotIdx < snapshot.slots.length &&
          snapshot.slots[slotIdx].active) {
        final s = snapshot.slots[slotIdx];
        backend.dispatchCommand({
          'cmd': 'set_session_target_pid',
          'slot': s.slotIndex,
          'generation': s.generationId,
          'target_pid': 0,
        });
      }
    }
  }

  Future<void> refreshAudioTopology() async {
    final topo = await backend.queryAudioTopology();
    if (_disposed) return;
    _applyAudioTopology(topo);
    notifyListeners();
  }

  Future<void> scanBluetooth({bool activeInquiry = false}) async {
    btScanning = true;
    notifyListeners();
    try {
      final list = await backend.queryBtCandidates(
        activeInquiry: activeInquiry,
      );
      if (!_disposed) {
        btCandidates = list;
      }
    } finally {
      if (!_disposed) {
        btScanning = false;
        notifyListeners();
      }
    }
  }

  void connectBluetooth(List<int> mac, {bool forceRebond = false}) {
    backend.dispatchCommand({
      'cmd': 'bt_connect',
      'mac': mac,
      'force_rebond': forceRebond,
    });
    bannerMessage = forceRebond
        ? 'Repairing Bluetooth link...'
        : 'Connecting wireless controller...';
    notifyListeners();
  }

  void powerOffBluetooth(List<int> mac) {
    backend.dispatchCommand({'cmd': 'bt_power_off', 'mac': mac});
    bannerMessage = 'Sending wireless power-off signal...';
    notifyListeners();
  }

  void setDsuServer(bool enabled, {int port = 26760}) {
    dsuEnabled = enabled;
    backend.dispatchCommand({
      'cmd': 'set_dsu_server',
      'enabled': enabled,
      'port': port,
    });
    notifyListeners();
  }

  void setCueBus(bool enabled) {
    cuebusEnabled = enabled;
    backend.dispatchCommand({'cmd': 'set_cue_bus', 'enabled': enabled});
    notifyListeners();
  }

  void clearBanner() {
    bannerMessage = null;
    notifyListeners();
  }

  @override
  void dispose() {
    _topoRefreshTimer?.cancel();
    _topoRefreshTimer = null;
    _componentTaskTimer?.cancel();
    _componentTaskTimer = null;
    _cancelAllMotorPulseTimers();
    _disposed = true;
    telemetry.dispose();
    super.dispose();
  }
}
