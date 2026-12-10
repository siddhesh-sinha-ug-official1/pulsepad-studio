import 'package:flutter/material.dart';
import 'package:pulsepad_studio/data/ffi/pulsepad_abi.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/pulsepad_studio_app.dart';

void main(List<String> args) {
  WidgetsFlutterBinding.ensureInitialized();
  final PulsePadBackend backend = _openBackendWithFallback();
  final initialNav = args.contains('--open-components') ? 3 : 0;
  runApp(PulsePadStudioApp(backend: backend, initialNavIndex: initialNav));
}

PulsePadBackend _openBackendWithFallback() {
  try {
    return PulsePadNativeService.open();
  } catch (e) {
    debugPrint('PulsePad native DLL unavailable ($e); running offline fallback.');
    return _OfflineFallbackBackend(e.toString());
  }
}

class _OfflineFallbackBackend implements PulsePadBackend {
  _OfflineFallbackBackend(this._reason);

  final String _reason;
  ProfileStoreModel _store = ProfileStoreModel.fallback();
  bool _eStop = false;

  @override
  bool get isNativeLoaded => false;

  @override
  int get nativeAbiVersion => kPulsePadAbiVersion;

  @override
  int get nativeSnapshotSize => 0;

  @override
  int get nativeSlotSize => 0;

  @override
  String get lastError => _reason;

  @override
  EngineSnapshot pollSnapshot() => EngineSnapshot(
    abiVersion: kPulsePadAbiVersion,
    osBuild: 0,
    processLoopbackSupported: false,
    emergencyStopActive: _eStop,
    dsuRunning: false,
    cuebusRunning: false,
    dsuSubscribers: 0,
    activeControllerCount: 0,
    lastBtStatus: 'Native engine unavailable: $_reason',
    slots: const [],
  );

  @override
  void setEmergencyStop(bool active) => _eStop = active;

  @override
  bool dispatchCommand(Map<String, dynamic> payload) => false;

  @override
  Future<List<BtCandidate>> queryBtCandidates({bool activeInquiry = false}) async =>
      const [];

  @override
  Future<AudioTopology> queryAudioTopology() async => AudioTopology.empty;

  @override
  Future<DriverEnvModel> queryDriverEnv() async => const DriverEnvModel();

  @override
  Future<HidHideStatusModel?> hidhideWhitelistSelf() async => null;

  @override
  Future<HidHideStatusModel?> hidhideSetActive(bool active) async => null;

  @override
  Future<HidHideStatusModel?> hidhideSetCloak({
    required int slot,
    required int generation,
    required bool cloaked,
  }) async => null;

  @override
  Future<ProfileStoreModel> getProfiles() async => _store;

  @override
  Future<ProfileStoreModel?> upsertProfile(
    ControllerProfileModel profile, {
    bool flushNow = true,
  }) async {
    final next = [
      for (final p in _store.profiles)
        if (p.id == profile.id) profile else p,
      if (!_store.profiles.any((p) => p.id == profile.id)) profile,
    ];
    _store = _store.copyWith(profiles: next);
    return _store;
  }

  @override
  Future<ProfileStoreModel?> setActiveProfile(String profileId) async {
    _store = _store.copyWith(activeProfileId: profileId);
    return _store;
  }

  @override
  Future<ProfileStoreModel?> assignSlotProfile({
    required int slot,
    required int generation,
    required String profileId,
  }) async {
    _store = _store.copyWith(activeProfileId: profileId);
    return _store;
  }

  @override
  Future<ProfileStoreModel?> deleteProfile(String profileId) async {
    _store = _store.copyWith(
      profiles: _store.profiles.where((p) => p.id != profileId).toList(),
    );
    return _store;
  }

  @override
  Future<bool> flushProfiles() async => true;

  @override
  Future<ComponentInventoryModel> queryComponents() async =>
      ComponentInventoryModel.empty;

  @override
  Future<ComponentTaskStatusModel?> checkComponentUpdates() async => null;

  @override
  Future<ComponentTaskStatusModel> queryComponentTaskStatus() async =>
      ComponentTaskStatusModel.idle;

  @override
  Future<ComponentTaskStatusModel?> installOrUpdateComponent(
    ComponentId component,
  ) async => null;

  @override
  Future<ComponentTaskStatusModel?> uninstallComponent(
    ComponentId component,
  ) async => null;

  @override
  Future<ComponentTaskStatusModel?> cancelComponentTask() async => null;

  @override
  void dispose() {}
}
