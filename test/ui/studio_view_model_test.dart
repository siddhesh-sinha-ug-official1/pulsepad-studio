import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';

class _RecordingBackend implements PulsePadBackend {
  final List<(ControllerProfileModel, bool)> upserts = [];
  final List<String> activeProfileCalls = [];
  final List<(int, int, String)> slotProfileAssignments = [];
  final List<Map<String, dynamic>> dispatched = [];
  int flushCalls = 0;
  int driverEnvQueries = 0;
  int componentQueries = 0;
  int checkUpdatesCalls = 0;
  final List<ComponentId> installedComponents = [];
  final List<ComponentId> uninstalledComponents = [];
  int cancelComponentCalls = 0;
  ComponentInventoryModel componentInventory = ComponentInventoryModel.empty;
  ComponentTaskStatusModel nextTaskStatus = ComponentTaskStatusModel.idle;
  final List<ComponentTaskStatusModel> polledTaskStatuses = [];
  bool failAssignSlot = false;
  ProfileStoreModel store = ProfileStoreModel.fallback();
  EngineSnapshot nextSnap = EngineSnapshot.empty;

  @override
  bool get isNativeLoaded => true;
  @override
  int get nativeAbiVersion => 4;
  @override
  int get nativeSnapshotSize => 3048;
  @override
  int get nativeSlotSize => 352;
  @override
  String get lastError => '';

  @override
  EngineSnapshot pollSnapshot() => nextSnap;
  @override
  void setEmergencyStop(bool active) {}
  @override
  bool dispatchCommand(Map<String, dynamic> payload) {
    dispatched.add(payload);
    return true;
  }

  @override
  Future<List<BtCandidate>> queryBtCandidates({
    bool activeInquiry = false,
  }) async => const [];
  @override
  Future<AudioTopology> queryAudioTopology() async => AudioTopology.empty;
  @override
  Future<DriverEnvModel> queryDriverEnv() async {
    driverEnvQueries++;
    return const DriverEnvModel();
  }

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
  Future<ProfileStoreModel> getProfiles() async => store;

  @override
  Future<ProfileStoreModel?> upsertProfile(
    ControllerProfileModel profile, {
    bool flushNow = true,
  }) async {
    upserts.add((profile, flushNow));
    final next = [
      for (final p in store.profiles)
        if (p.id == profile.id) profile else p,
      if (!store.profiles.any((p) => p.id == profile.id)) profile,
    ];
    store = store.copyWith(profiles: next);
    return store;
  }

  @override
  Future<ProfileStoreModel?> setActiveProfile(String profileId) async {
    activeProfileCalls.add(profileId);
    store = store.copyWith(activeProfileId: profileId);
    return store;
  }

  @override
  Future<ProfileStoreModel?> assignSlotProfile({
    required int slot,
    required int generation,
    required String profileId,
  }) async {
    if (failAssignSlot) return null;
    slotProfileAssignments.add((slot, generation, profileId));
    // Reflect the slot's updated profile ID inside `nextSnap` just like Rust does.
    final updatedSlots = [
      for (final s in nextSnap.slots)
        if (s.slotIndex == slot && s.generationId == generation)
          ControllerSlotSnapshot(
            slotIndex: s.slotIndex,
            active: s.active,
            generationId: s.generationId,
            model: s.model,
            transport: s.transport,
            fullExtendedMode: s.fullExtendedMode,
            deviceName: s.deviceName,
            btMac: s.btMac,
            batteryPct: s.batteryPct,
            chargingState: s.chargingState,
            jackFlags: s.jackFlags,
            competingHandle: s.competingHandle,
            competingProcess: s.competingProcess,
            audioStreamingLive: s.audioStreamingLive,
            activeAudioDest: s.activeAudioDest,
            buttons: s.buttons,
            lx: s.lx,
            ly: s.ly,
            rx: s.rx,
            ry: s.ry,
            l2: s.l2,
            r2: s.r2,
            gyroDps: s.gyroDps,
            accelG: s.accelG,
            touches: s.touches,
            p50WriteUs: s.p50WriteUs,
            p95WriteUs: s.p95WriteUs,
            droppedTx: s.droppedTx,
            droppedRxCrc: s.droppedRxCrc,
            rxHz: s.rxHz,
            asrcPpm: s.asrcPpm,
            hapticRmsL: s.hapticRmsL,
            hapticRmsR: s.hapticRmsR,
            fftBands: s.fftBands,
            virtualOutputMode: s.virtualOutputMode,
            virtualOutputConnected: s.virtualOutputConnected,
            virtualLaneNumber: s.virtualLaneNumber,
            hidhideCloaked: s.hidhideCloaked,
            gameRumbleL: s.gameRumbleL,
            gameRumbleR: s.gameRumbleR,
            audioErrorCode: s.audioErrorCode,
            activeProfileId: profileId,
            activeProfileName: store.profiles
                    .where((p) => p.id == profileId)
                    .firstOrNull
                    ?.name ??
                profileId,
          )
        else
          s,
    ];
    nextSnap = EngineSnapshot(
      abiVersion: nextSnap.abiVersion,
      osBuild: nextSnap.osBuild,
      processLoopbackSupported: nextSnap.processLoopbackSupported,
      emergencyStopActive: nextSnap.emergencyStopActive,
      dsuRunning: nextSnap.dsuRunning,
      cuebusRunning: nextSnap.cuebusRunning,
      dsuSubscribers: nextSnap.dsuSubscribers,
      activeControllerCount: nextSnap.activeControllerCount,
      lastBtStatus: nextSnap.lastBtStatus,
      structuralSeq: nextSnap.structuralSeq + 1,
      slots: updatedSlots,
    );
    return store;
  }

  @override
  Future<ProfileStoreModel?> deleteProfile(String profileId) async => store;

  @override
  Future<bool> flushProfiles() async {
    flushCalls++;
    return true;
  }

  @override
  Future<ComponentInventoryModel> queryComponents() async {
    componentQueries++;
    return componentInventory;
  }

  @override
  Future<ComponentTaskStatusModel?> checkComponentUpdates() async {
    checkUpdatesCalls++;
    return nextTaskStatus;
  }

  @override
  Future<ComponentTaskStatusModel> queryComponentTaskStatus() async {
    if (polledTaskStatuses.isNotEmpty) {
      return polledTaskStatuses.removeAt(0);
    }
    return nextTaskStatus;
  }

  @override
  Future<ComponentTaskStatusModel?> installOrUpdateComponent(
    ComponentId component,
  ) async {
    installedComponents.add(component);
    return nextTaskStatus;
  }

  @override
  Future<ComponentTaskStatusModel?> uninstallComponent(
    ComponentId component,
  ) async {
    uninstalledComponents.add(component);
    return nextTaskStatus;
  }

  @override
  Future<ComponentTaskStatusModel?> cancelComponentTask() async {
    cancelComponentCalls++;
    return const ComponentTaskStatusModel(
      state: ComponentTaskState.cancelled,
      phase: ComponentTaskPhase.complete,
      message: 'Operation cancelled.',
    );
  }

  @override
  void dispose() {}
}

ControllerSlotSnapshot _makeSlot(
  int index, {
  int gen = 1,
  ControllerModel model = ControllerModel.dualSense,
  ControllerTransport transport = ControllerTransport.bluetooth,
  String profileId = 'default',
}) {
  return ControllerSlotSnapshot(
    slotIndex: index,
    active: true,
    generationId: gen,
    model: model,
    transport: transport,
    fullExtendedMode: true,
    deviceName: model.label,
    btMac: [0x02, 0x00, 0x00, 0x00, 0x00, index + 1],
    batteryPct: 80,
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
    accelG: const [0, 1, 0],
    touches: const [
      TouchPoint(active: false, trackingId: 0, x: 0, y: 0),
      TouchPoint(active: false, trackingId: 0, x: 0, y: 0),
    ],
    p50WriteUs: 800,
    p95WriteUs: 1100,
    droppedTx: 0,
    droppedRxCrc: 0,
    rxHz: 250,
    asrcPpm: 0,
    hapticRmsL: 0,
    hapticRmsR: 0,
    fftBands: List<double>.filled(16, 0.0),
    activeProfileId: profileId,
    activeProfileName: 'Default Studio',
  );
}

void main() {
  group('StudioViewModel & TelemetryNotifier Invariants (v2.2)', () {
    test('TelemetryNotifier scales cleanly across lifecycle and diagnostics states', () {
      final backend = _RecordingBackend();
      final vm = StudioViewModel(backend, startPolling: true);
      addTearDown(vm.dispose);

      expect(vm.telemetry.currentPollPeriod, const Duration(milliseconds: 33));

      vm.telemetry.setLifecycleState(AppLifecycleState.inactive);
      expect(vm.telemetry.currentPollPeriod, const Duration(milliseconds: 500));

      vm.toggleDiagnostics(true);
      expect(vm.telemetry.currentPollPeriod, const Duration(milliseconds: 66));

      vm.telemetry.setLifecycleState(AppLifecycleState.hidden);
      expect(vm.telemetry.currentPollPeriod, isNull);
      expect(vm.telemetry.isPaused, isTrue);

      vm.telemetry.setLifecycleState(AppLifecycleState.resumed);
      expect(vm.telemetry.currentPollPeriod, const Duration(milliseconds: 33));
    });

    test('Audio, Haptics, Triggers, and LEDs all persist via unified profile_upsert', () async {
      final backend = _RecordingBackend();
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      await vm.updateAudioSettings(
        vm.audioSettings.copyWith(route: 'ForceSpeaker', speakerVolumePct: 92),
        flushNow: true,
      );
      await vm.updateHapticsSettings(
        vm.hapticsSettings.copyWith(subBassGain: 1.5),
        flushNow: false,
      );
      await vm.updateTriggers(
        left: const TriggerWeapon(startZone: 2, endZone: 6, strength: 7),
        flushNow: true,
      );
      await vm.updateLeds(vm.ledSettings.copyWith(r: 255), flushNow: true);

      expect(backend.upserts.length, 4);
      expect(backend.upserts[0].$1.audio.route, 'ForceSpeaker');
      expect(backend.upserts[0].$2, isTrue);
      expect(backend.upserts[1].$1.hapticsDsp.subBassGain, 1.5);
      expect(backend.upserts[1].$2, isFalse);
      expect(
        backend.upserts[2].$1.triggerLeft,
        const TriggerWeapon(startZone: 2, endZone: 6, strength: 7),
      );
      expect(backend.upserts[3].$1.leds.r, 255);
    });

    test(
      'Per-pad auto-fork isolates P1 edits from P2 and deduplicates concurrent slider drags',
      () async {
        final backend = _RecordingBackend();
        final p1 = _makeSlot(0, gen: 10, model: ControllerModel.dualSense);
        final p2 = _makeSlot(
          1,
          gen: 20,
          model: ControllerModel.dualShock4V2,
          transport: ControllerTransport.usb,
        );
        backend.nextSnap = EngineSnapshot(
          abiVersion: 4,
          osBuild: 26300,
          processLoopbackSupported: true,
          emergencyStopActive: false,
          dsuRunning: false,
          cuebusRunning: false,
          dsuSubscribers: 0,
          activeControllerCount: 2,
          lastBtStatus: '',
          structuralSeq: 1,
          slots: [p1, p2],
        );
        final vm = StudioViewModel(backend, startPolling: false);
        addTearDown(vm.dispose);

        expect(vm.isProfileSharedByOtherActivePads(p1), isTrue);
        expect(vm.profileForSlot(p1).id, 'default');
        expect(vm.profileForSlot(p2).id, 'default');

        // Fire 5 concurrent slider drags on P1 without awaiting between frames!
        await Future.wait([
          for (var v = 50; v <= 90; v += 10)
            vm.updateAudioSettings(
              vm.profileForSlot(p1).audio.copyWith(speakerVolumePct: v),
              flushNow: v == 90,
              targetSlot: p1,
            ),
        ]);

        // Must spawn strictly ONE forked profile for P1 and leave P2 untouched on 'default'!
        expect(backend.slotProfileAssignments.length, 1);
        expect(backend.slotProfileAssignments.first.$1, 0);
        final p1ForkId = backend.slotProfileAssignments.first.$3;
        expect(p1ForkId, isNot('default'));
        expect(vm.profileForSlot(vm.activeSlots[0]).id, p1ForkId);
        expect(vm.profileForSlot(vm.activeSlots[0]).audio.speakerVolumePct, 90);
        expect(vm.profileForSlot(vm.activeSlots[1]).id, 'default');
        expect(
          vm.profileForSlot(vm.activeSlots[1]).audio.speakerVolumePct,
          isNot(90),
        );
      },
    );

    test('Per-slot test rumble & sessionTargetPid stay strictly isolated across slots', () {
      final backend = _RecordingBackend();
      final p1 = _makeSlot(0, gen: 11);
      final p2 = _makeSlot(1, gen: 22, model: ControllerModel.dualShock4V2);
      backend.nextSnap = EngineSnapshot(
        abiVersion: 4,
        osBuild: 26300,
        processLoopbackSupported: true,
        emergencyStopActive: false,
        dsuRunning: false,
        cuebusRunning: false,
        dsuSubscribers: 0,
        activeControllerCount: 2,
        lastBtStatus: '',
        structuralSeq: 1,
        slots: [p1, p2],
      );
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      vm.setSessionTargetPidForSlot(p1, 4242);
      vm.setSessionTargetPidForSlot(p2, 8888);
      expect(vm.sessionTargetPidForSlot(0), 4242);
      expect(vm.sessionTargetPidForSlot(1), 8888);

      vm.setTestRumbleForSlot(p1, 180, 90);
      vm.selectSlot(1);
      expect(vm.testRumbleForSlot(0), (180, 90));
      expect(vm.testRumbleForSlot(1), (0, 0));
      expect(backend.dispatched.last['slot'], 0);
      expect(backend.dispatched.last['generation'], 11);
    });

    test('Profile switching works cleanly at 0 controllers via setActiveProfile', () async {
      final backend = _RecordingBackend();
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      expect(vm.selectedSlot, isNull);
      await vm.applyProfile('competitive-fps');
      expect(backend.activeProfileCalls, ['competitive-fps']);
      expect(vm.currentProfile.id, 'competitive-fps');
    });

    test('Startup HidHide and corrupt profile recovery banners surface once', () {
      final backend = _RecordingBackend();
      backend.nextSnap = const EngineSnapshot(
        abiVersion: 4,
        osBuild: 26300,
        processLoopbackSupported: true,
        emergencyStopActive: false,
        dsuRunning: false,
        cuebusRunning: false,
        dsuSubscribers: 0,
        activeControllerCount: 0,
        lastBtStatus: '',
        hidhideRecoveryPending: true,
        structuralSeq: 2,
        slots: [],
      );
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      expect(vm.bannerMessage, contains('HidHide'));
      vm.clearBanner();
      backend.nextSnap = const EngineSnapshot(
        abiVersion: 4,
        osBuild: 26300,
        processLoopbackSupported: true,
        emergencyStopActive: false,
        dsuRunning: false,
        cuebusRunning: false,
        dsuSubscribers: 0,
        activeControllerCount: 0,
        lastBtStatus: '',
        hidhideRecoveryPending: true,
        structuralSeq: 3,
        slots: [],
      );
      vm.telemetry.pollNow();
      expect(vm.bannerMessage, isNull);
    });

    test('Long custom profile names clamp ID to <= 31 ASCII bytes and activate cleanly', () async {
      final backend = _RecordingBackend();
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      await vm.createCustomProfile(
        'Call of Duty Black Ops Cold War Competitive Ultra Edition',
        vm.currentProfile,
      );
      expect(backend.upserts.length, 1);
      final createdId = backend.upserts.first.$1.id;
      expect(createdId.length, lessThanOrEqualTo(31));
      expect(backend.activeProfileCalls, [createdId]);
      expect(vm.currentProfile.id, createdId);
    });

    test('refreshAudioTopology clears stale sessionTargetPid when app has exited', () async {
      final backend = _RecordingBackend();
      final vm = StudioViewModel(backend, startPolling: false);
      addTearDown(vm.dispose);

      vm.setSessionTargetPid(99999);
      expect(vm.sessionTargetPid, 99999);
      await vm.refreshAudioTopology();
      expect(vm.sessionTargetPid, 0);
    });

    test(
      'createCustomProfile with multiple pads assigns strictly to focused pad and failed auto-fork fails closed',
      () async {
        final backend = _RecordingBackend();
        final p1 = _makeSlot(0, gen: 10, model: ControllerModel.dualSense);
        final p2 = _makeSlot(1, gen: 20, model: ControllerModel.dualShock4V2);
        backend.nextSnap = EngineSnapshot(
          abiVersion: 4,
          osBuild: 26300,
          processLoopbackSupported: true,
          emergencyStopActive: false,
          dsuRunning: false,
          cuebusRunning: false,
          dsuSubscribers: 0,
          activeControllerCount: 2,
          lastBtStatus: '',
          structuralSeq: 1,
          slots: [p1, p2],
        );
        final vm = StudioViewModel(backend, startPolling: false);
        addTearDown(vm.dispose);

        // 1) Failed fork must roll back cleanly and NEVER mutate the shared 'default' profile!
        backend.failAssignSlot = true;
        final defaultVolBefore = vm.profileForSlot(p1).audio.speakerVolumePct;
        await vm.editAudioSettings(
          (a) => a.copyWith(speakerVolumePct: 15),
          flushNow: true,
          targetSlot: p1,
        );
        expect(vm.profileForSlot(p1).id, 'default');
        expect(vm.profileForSlot(p1).audio.speakerVolumePct, defaultVolBefore);
        expect(vm.profileForSlot(p2).audio.speakerVolumePct, defaultVolBefore);

        // 2) Creating a custom profile while P1 & P2 are connected must bind ONLY P1 (not global setActiveProfile!)
        backend.failAssignSlot = false;
        await vm.createCustomProfile('P1 Ranked', vm.profileForSlot(p1));
        expect(backend.activeProfileCalls, isEmpty);
        expect(backend.slotProfileAssignments.length, 1);
        expect(backend.slotProfileAssignments.first.$1, 0);
        expect(vm.profileForSlot(vm.activeSlots[1]).id, 'default');

        // 3) Unplugging/re-generating slot 0 purges ephemeral PID & test rumble state cleanly!
        vm.setSessionTargetPidForSlot(vm.activeSlots[0], 4242);
        vm.setTestRumbleForSlot(vm.activeSlots[0], 180, 90);
        backend.nextSnap = EngineSnapshot(
          abiVersion: 4,
          osBuild: 26300,
          processLoopbackSupported: true,
          emergencyStopActive: false,
          dsuRunning: false,
          cuebusRunning: false,
          dsuSubscribers: 0,
          activeControllerCount: 2,
          lastBtStatus: '',
          structuralSeq: 9,
          slots: [
            _makeSlot(0, gen: 99, model: ControllerModel.xboxSeries),
            p2,
          ],
        );
        vm.telemetry.pollNow();
        expect(vm.sessionTargetPidForSlot(0), 0);
        expect(vm.testRumbleForSlot(0), (0, 0));
      },
    );

    test(
      'Component manager polls active task, surfaces reboot banner, and flushes profiles before clean exit handoff',
      () async {
        final backend = _RecordingBackend();
        var exitCalls = 0;
        final vm = StudioViewModel(
          backend,
          startPolling: false,
          exitApp: () async {
            exitCalls++;
          },
        );
        addTearDown(vm.dispose);

        // 1) Driver install completes with rebootRecommended -> persistent reboot banner
        backend.nextTaskStatus = const ComponentTaskStatusModel(
          state: ComponentTaskState.running,
          phase: ComponentTaskPhase.downloading,
          component: ComponentId.hidhide,
          action: 'install_or_update',
          message: 'Downloading HidHide...',
          bytesDone: 1024,
          bytesTotal: 2048,
          cancellable: true,
        );
        backend.polledTaskStatuses.add(
          const ComponentTaskStatusModel(
            state: ComponentTaskState.succeeded,
            phase: ComponentTaskPhase.complete,
            component: ComponentId.hidhide,
            action: 'install_or_update',
            message: 'HidHide install completed. Reboot Windows.',
            rebootRecommended: true,
          ),
        );

        await vm.installOrUpdateComponent(ComponentId.hidhide);
        expect(vm.componentTask.isRunning, isTrue);
        expect(backend.installedComponents, [ComponentId.hidhide]);

        await Future<void>.delayed(const Duration(milliseconds: 350));
        expect(vm.componentTask.state, ComponentTaskState.succeeded);
        expect(vm.rebootRecommendedBanner, isTrue);
        expect(exitCalls, 0);

        vm.dismissRebootBanner();
        expect(vm.rebootRecommendedBanner, isFalse);

        // 2) Self-update handoff sets requiresAppExit -> flushes profiles + invokes injectable exitApp!
        final flushesBefore = backend.flushCalls;
        backend.nextTaskStatus = const ComponentTaskStatusModel(
          state: ComponentTaskState.succeeded,
          phase: ComponentTaskPhase.complete,
          component: ComponentId.pulsepadStudio,
          action: 'install_or_update',
          message: 'Update verified. Closing to install...',
          requiresAppExit: true,
        );
        await vm.installOrUpdateComponent(ComponentId.pulsepadStudio);
        await Future<void>.delayed(const Duration(milliseconds: 50));
        expect(backend.flushCalls, greaterThan(flushesBefore));
        expect(exitCalls, 1);
      },
    );
  });
}
