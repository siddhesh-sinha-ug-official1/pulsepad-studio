import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:pulsepad_studio/data/ffi/pulsepad_abi.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';

void main() {
  group('PulsePad Native FFI ABI v4 Contract (8-Slot Resource Bus)', () {
    test('Dart FFI struct sizes match ABI v4 C/Rust specification exactly', () {
      expect(kPulsePadAbiVersion, 4);
      expect(kPulsePadMaxSlots, 8);
      expect(ffi.sizeOf<PulsePadTouchC>(), 8);
      expect(ffi.sizeOf<PulsePadSlotSnapshotC>(), 352);
      expect(ffi.sizeOf<PulsePadEngineSnapshotC>(), 3048);
    });

    test(
      'Live pulsepad_engine.dll passes ABI v4, 8-slot snapshot, persistent worker RPCs, and non-blocking E-STOP',
      () async {
        final releaseFile = File(
          '${Directory.current.path}\\native\\target\\release\\pulsepad_engine.dll',
        );
        final debugFile = File(
          '${Directory.current.path}\\native\\target\\debug\\pulsepad_engine.dll',
        );
        String? dllPath;
        if (releaseFile.existsSync() && debugFile.existsSync()) {
          dllPath =
              releaseFile.lastModifiedSync().isAfter(
                debugFile.lastModifiedSync(),
              )
              ? releaseFile.path
              : debugFile.path;
        } else if (releaseFile.existsSync()) {
          dllPath = releaseFile.path;
        } else if (debugFile.existsSync()) {
          dllPath = debugFile.path;
        }

        expect(
          dllPath,
          isNotNull,
          reason:
              'Expected compiled pulsepad_engine.dll in native/target/{release,debug}',
        );

        final svc = PulsePadNativeService.open(overrideDllPath: dllPath);
        try {
          expect(svc.isNativeLoaded, isTrue);
          expect(svc.nativeAbiVersion, kPulsePadAbiVersion);
          expect(svc.nativeSlotSize, 352);
          expect(svc.nativeSnapshotSize, 3048);

          final snap = svc.pollSnapshot();
          expect(snap.abiVersion, 4);
          expect(snap.slots.length, kPulsePadMaxSlots);

          // Concurrent Lane 2 topology scan + Lane 0 E-STOP must complete immediately!
          final topoFuture = svc.queryAudioTopology();
          final sw = Stopwatch()..start();
          svc.setEmergencyStop(true);
          sw.stop();
          final estopSnap = svc.pollSnapshot();
          expect(estopSnap.emergencyStopActive, isTrue);
          expect(
            sw.elapsedMilliseconds,
            lessThan(25),
            reason: 'Lane 0 E-STOP must never block on Lane 2 probe',
          );
          svc.setEmergencyStop(false);

          final topo = await topoFuture;
          expect(topo.osBuild, greaterThan(0));

          // Lane 1 persistent worker RPCs: Profiles, Driver Environment, Flush
          final store = await svc.getProfiles();
          expect(store.profiles.length, greaterThanOrEqualTo(4));
          expect(
            store.profiles.any((p) => p.id == 'competitive-fps'),
            isTrue,
          );

          final env = await svc.queryDriverEnv();
          expect(env.osBuild, greaterThan(0));

          // Offline Component Package Manager RPCs (zero network calls, < 5 ms, all 4 entries)
          final inv = await svc.queryComponents();
          expect(inv.appVersion, '2.3.0');
          expect(inv.entries.length, 4);
          expect(inv.entryById(ComponentId.pulsepadStudio), isNotNull);
          expect(inv.entryById(ComponentId.vigembus), isNotNull);
          expect(inv.entryById(ComponentId.hidhide), isNotNull);
          final vc = inv.entryById(ComponentId.vcredistX64);
          expect(vc, isNotNull);
          expect(vc!.canUninstall, isFalse);

          final taskStatus = await svc.queryComponentTaskStatus();
          expect(taskStatus.state, ComponentTaskState.idle);

          // Fail-closed: uninstalling shared VC++ x64 runtime must be rejected cleanly
          final vcUninst = await svc.uninstallComponent(ComponentId.vcredistX64);
          expect(vcUninst, isNull);
          expect(svc.lastError, contains('disabled'));

          final flushed = await svc.flushProfiles();
          expect(flushed, isTrue);
        } finally {
          svc.dispose();
          expect(svc.isNativeLoaded, isFalse);
          expect(svc.readLastError(), '');
        }
      },
    );
  });
}
