import 'dart:io';
import 'dart:ui' show PlatformDispatcher;

import 'package:flutter/material.dart';
import 'package:pulsepad_studio/data/ffi/pulsepad_abi.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/pulsepad_studio_app.dart';

void main(List<String> args) {
  WidgetsFlutterBinding.ensureInitialized();
  _installLocalErrorGuards();
  final PulsePadBackend backend = _openBackendWithFallback();
  final initialNav = args.contains('--open-components') ? 3 : 0;
  runApp(PulsePadStudioApp(backend: backend, initialNavIndex: initialNav));
}

void _installLocalErrorGuards() {
  FlutterError.onError = (FlutterErrorDetails details) {
    _appendSanitizedCrashNote('flutter-error', details.exceptionAsString());
    FlutterError.presentError(details);
  };
  PlatformDispatcher.instance.onError = (Object error, StackTrace stack) {
    _appendSanitizedCrashNote('dart-async', error.toString());
    return true;
  };
}

final RegExp _winUsersPathRe = RegExp(
  r'(?:[A-Za-z]:|\\Device\\HarddiskVolume\d+)(?:[/\\]{1,2})Users(?:[/\\]{1,2})[^/\\\s"<>|)]+',
  caseSensitive: false,
);
final RegExp _colonMacRe = RegExp(
  r'(?<![0-9A-Fa-f])[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}(?![0-9A-Fa-f])',
);
final RegExp _compactMacRe = RegExp(
  r'\b(MAC:|DEV_)[0-9A-Fa-f]{12}\b',
  caseSensitive: false,
);

/// Sanitize local crash diagnostics so Windows user profile paths (all slash/case forms,
/// JSON escapes, and kernel NT volume paths) and Bluetooth MACs never leak into `last_crash.log`.
String sanitizeCrashLogText(String raw, {String? userProfileOverride}) {
  var clean = raw.replaceAll('\r', ' ').replaceAll('\n', ' ');
  final userProfile = userProfileOverride ?? Platform.environment['USERPROFILE'];
  if (userProfile != null && userProfile.isNotEmpty) {
    final variants = <String>{
      userProfile.replaceAll(r'\', r'\\'),
      userProfile,
      userProfile.replaceAll(r'\', '/'),
    };
    for (final v in variants) {
      clean = clean.replaceAll(
        RegExp(RegExp.escape(v), caseSensitive: false),
        '%USERPROFILE%',
      );
    }
  }
  clean = clean.replaceAll(_winUsersPathRe, '%USERPROFILE%');
  clean = clean.replaceAll(_colonMacRe, 'XX:XX:XX:XX:XX:XX');
  clean = clean.replaceAllMapped(_compactMacRe, (m) {
    final prefix = (m.group(1) ?? 'MAC:').toUpperCase();
    return '${prefix}XXXXXXXXXXXX';
  });
  if (clean.length > 512) {
    clean = '${clean.substring(0, 512)}...';
  }
  return clean;
}

void _appendSanitizedCrashNote(String source, String raw) {
  try {
    final localApp = Platform.environment['LOCALAPPDATA'];
    if (localApp == null || localApp.isEmpty) return;
    final dir = Directory('$localApp\\PulsePadStudio');
    if (!dir.existsSync()) {
      dir.createSync(recursive: true);
    }
    final file = File('${dir.path}\\last_crash.log');
    final clean = sanitizeCrashLogText(raw);
    final ts = DateTime.now().toUtc().toIso8601String();
    final mode = file.existsSync() && file.lengthSync() > 32768
        ? FileMode.write
        : FileMode.append;
    file.writeAsStringSync('[$ts] [$source] $clean\n', mode: mode);
  } catch (_) {
    // Best-effort offline diagnostics; never throw from an error handler.
  }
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
