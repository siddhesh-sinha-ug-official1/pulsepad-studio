import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show rootBundle;
import 'package:flutter_test/flutter_test.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/main.dart' show sanitizeCrashLogText;
import 'package:pulsepad_studio/ui/pulsepad_studio_app.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

class _FakeStudioBackend implements PulsePadBackend {
  _FakeStudioBackend({
    this.eightPadMode = false,
    this.hidhideBusy = false,
    this.appUpdateAvailable = false,
  });

  final bool eightPadMode;
  final bool hidhideBusy;
  final bool appUpdateAvailable;
  final List<Map<String, dynamic>> commands = [];
  final List<ComponentId> installedComponents = [];
  final List<ComponentId> uninstalledComponents = [];
  int checkUpdatesCalls = 0;
  bool emergencyStop = false;
  bool cloaked = false;
  int structuralSeq = 1;
  ProfileStoreModel store = ProfileStoreModel.fallback();
  final Map<int, String> slotProfiles = {};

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

  ControllerSlotSnapshot _slot({
    required int index,
    required ControllerModel model,
    required ControllerTransport transport,
    required VirtualControllerMode vmode,
    required int lane,
    int battery = 85,
    bool streaming = false,
    AudioErrorCode audioErr = AudioErrorCode.ok,
  }) {
    final pid = slotProfiles[index] ?? store.activeProfileId;
    final pName =
        store.profiles.where((p) => p.id == pid).firstOrNull?.name ??
        store.activeProfile.name;
    return ControllerSlotSnapshot(
      slotIndex: index,
      active: true,
      generationId: 10 + index,
      model: model,
      transport: transport,
      fullExtendedMode: true,
      deviceName: model.label,
      btMac: [0x02, 0x00, 0x00, 0x00, 0x00, index + 1],
      batteryPct: battery,
      chargingState: 0,
      jackFlags: 0,
      competingHandle: index == 0,
      competingProcess: index == 0 ? 'VeryLongCompetingGameClient1234' : '',
      audioStreamingLive: streaming,
      activeAudioDest: streaming ? 1 : 0,
      buttons: index == 0 ? ControllerButtons.cross : 0,
      lx: index == 0 ? 160 : 128,
      ly: index == 0 ? 120 : 128,
      rx: 128,
      ry: 128,
      l2: index == 0 ? 80 : 0,
      r2: index == 0 ? 200 : 0,
      gyroDps: const [1.2, -0.5, 0.3],
      accelG: const [0.0, 1.0, 0.0],
      touches: const [
        TouchPoint(active: true, trackingId: 1, x: 960, y: 540),
        TouchPoint(active: false, trackingId: 0, x: 0, y: 0),
      ],
      p50WriteUs: model.isXbox ? 0 : 860,
      p95WriteUs: model.isXbox ? 0 : 1240,
      droppedTx: 0,
      droppedRxCrc: 0,
      rxHz: model.isXbox ? 125 : 270,
      asrcPpm: 2.5,
      hapticRmsL: 0.4,
      hapticRmsR: 0.35,
      fftBands: List<double>.filled(16, streaming ? 0.35 : 0.08),
      virtualOutputMode: vmode,
      virtualOutputConnected: lane > 0,
      virtualLaneNumber: lane,
      hidhideCloaked: index == 0 && cloaked,
      audioErrorCode: audioErr,
      activeProfileId: pid,
      activeProfileName: pName,
    );
  }

  @override
  EngineSnapshot pollSnapshot() {
    final slots = eightPadMode
        ? <ControllerSlotSnapshot>[
            _slot(
              index: 0,
              model: ControllerModel.dualSense,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.xbox360,
              lane: 1,
              streaming: true,
            ),
            _slot(
              index: 1,
              model: ControllerModel.dualShock4V2,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.xbox360,
              lane: 2,
              streaming: true,
            ),
            _slot(
              index: 2,
              model: ControllerModel.xboxSeries,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.nativeOnly,
              lane: 3,
              battery: 100,
            ),
            _slot(
              index: 3,
              model: ControllerModel.xboxOne,
              transport: ControllerTransport.usb,
              vmode: VirtualControllerMode.nativeOnly,
              lane: 4,
              battery: 95,
            ),
            _slot(
              index: 4,
              model: ControllerModel.dualSense,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.xbox360,
              lane: 0,
              streaming: true,
              audioErr: AudioErrorCode.xinputBusFull,
            ),
            _slot(
              index: 5,
              model: ControllerModel.dualShock4V2,
              transport: ControllerTransport.usb,
              vmode: VirtualControllerMode.dualShock4,
              lane: 1,
            ),
            _slot(
              index: 6,
              model: ControllerModel.dualSenseEdge,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.dualShock4,
              lane: 2,
              streaming: true,
            ),
            _slot(
              index: 7,
              model: ControllerModel.dualShock4V1,
              transport: ControllerTransport.usb,
              vmode: VirtualControllerMode.nativeOnly,
              lane: 0,
            ),
          ]
        : <ControllerSlotSnapshot>[
            _slot(
              index: 0,
              model: ControllerModel.dualSense,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.xbox360,
              lane: 1,
              streaming: true,
            ),
            _slot(
              index: 1,
              model: ControllerModel.dualShock4V2,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.xbox360,
              lane: 2,
              battery: 60,
            ),
            _slot(
              index: 2,
              model: ControllerModel.xboxSeries,
              transport: ControllerTransport.bluetooth,
              vmode: VirtualControllerMode.nativeOnly,
              lane: 3,
              battery: 100,
            ),
          ];

    return EngineSnapshot(
      abiVersion: 4,
      osBuild: 26300,
      processLoopbackSupported: true,
      emergencyStopActive: emergencyStop,
      dsuRunning: false,
      cuebusRunning: false,
      dsuSubscribers: 0,
      activeControllerCount: slots.length,
      lastBtStatus: 'DualSense Wireless Controller connected.',
      vigemInstalled: true,
      hidhideInstalled: true,
      hidhideBusy: hidhideBusy,
      hidhideActive: cloaked,
      hidhideSelfWhitelisted: true,
      autoSwitchEnabled: store.autoSwitchEnabled,
      structuralSeq: structuralSeq,
      foregroundExe: 'cod.exe',
      btAudioActiveCount: eightPadMode ? 4 : 1,
      xinputBusUsedCount: eightPadMode ? 4 : 3,
      slots: slots,
    );
  }

  @override
  void setEmergencyStop(bool active) {
    emergencyStop = active;
    structuralSeq++;
  }

  @override
  bool dispatchCommand(Map<String, dynamic> payload) {
    commands.add(payload);
    return true;
  }

  @override
  Future<List<BtCandidate>> queryBtCandidates({
    bool activeInquiry = false,
  }) async => const [
    BtCandidate(
      mac: [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
      macText: '02:00:00:00:00:01',
      name: 'DualSense Wireless Controller',
      connected: true,
      remembered: true,
      authenticated: true,
    ),
  ];

  @override
  Future<AudioTopology> queryAudioTopology() async => const AudioTopology(
    osBuild: 26300,
    processLoopbackSupported: true,
    endpoints: [
      AudioEndpointInfo(
        id: 'ep-default',
        name: 'Speakers (Realtek Audio)',
        isDefault: true,
        isAmbientSilentSink: false,
        isSonyControllerUsb: false,
      ),
      AudioEndpointInfo(
        id: 'ep-steam',
        name: 'Steam Streaming Speakers',
        isDefault: false,
        isAmbientSilentSink: true,
        isSonyControllerUsb: false,
        sinkTag: 'Steam Sink',
      ),
    ],
    sessions: [
      AudioAppSession(pid: 4242, exeName: 'Spotify.exe', isActive: true),
    ],
  );

  @override
  Future<DriverEnvModel> queryDriverEnv() async => DriverEnvModel(
    osBuild: 26300,
    processLoopbackSupported: true,
    vigemInstalled: true,
    hidhide: HidHideStatusModel(
      installed: true,
      busy: hidhideBusy,
      active: cloaked,
      selfWhitelisted: true,
    ),
  );

  @override
  Future<HidHideStatusModel?> hidhideWhitelistSelf() async =>
      const HidHideStatusModel(installed: true, selfWhitelisted: true);

  @override
  Future<HidHideStatusModel?> hidhideSetActive(bool active) async {
    cloaked = active;
    structuralSeq++;
    return HidHideStatusModel(
      installed: true,
      active: active,
      selfWhitelisted: true,
    );
  }

  @override
  Future<HidHideStatusModel?> hidhideSetCloak({
    required int slot,
    required int generation,
    required bool cloaked,
  }) async {
    this.cloaked = cloaked;
    structuralSeq++;
    return HidHideStatusModel(
      installed: true,
      active: cloaked,
      selfWhitelisted: true,
    );
  }

  @override
  Future<ProfileStoreModel> getProfiles() async => store;

  @override
  Future<ProfileStoreModel?> upsertProfile(
    ControllerProfileModel profile, {
    bool flushNow = true,
  }) async {
    final next = [
      for (final p in store.profiles)
        if (p.id == profile.id) profile else p,
      if (!store.profiles.any((p) => p.id == profile.id)) profile,
    ];
    store = store.copyWith(profiles: next);
    structuralSeq++;
    return store;
  }

  @override
  Future<ProfileStoreModel?> setActiveProfile(String profileId) async {
    store = store.copyWith(activeProfileId: profileId);
    structuralSeq++;
    return store;
  }

  @override
  Future<ProfileStoreModel?> assignSlotProfile({
    required int slot,
    required int generation,
    required String profileId,
  }) async {
    slotProfiles[slot] = profileId;
    structuralSeq++;
    return store;
  }

  @override
  Future<ProfileStoreModel?> deleteProfile(String profileId) async {
    store = store.copyWith(
      profiles: store.profiles.where((p) => p.id != profileId).toList(),
    );
    structuralSeq++;
    return store;
  }

  @override
  Future<bool> flushProfiles() async => true;

  @override
  Future<ComponentInventoryModel> queryComponents() async =>
      ComponentInventoryModel(
        appVersion: '2.3.1',
        installMode: ComponentInstallMode.installed,
        installDir: r'C:\Users\User\AppData\Local\Programs\PulsePad Studio',
        entries: [
          ComponentEntryModel(
            id: ComponentId.pulsepadStudio,
            displayName: 'PulsePad Studio',
            publisher: 'Siddhesh Sinha',
            installed: true,
            installMode: ComponentInstallMode.installed,
            installedVersion: '2.3.1',
            latestVersion: appUpdateAvailable ? '2.4.0' : '2.3.1',
            updateStatus: appUpdateAvailable
                ? ComponentUpdateStatus.updateAvailable
                : ComponentUpdateStatus.upToDate,
            healthSummary:
                'Installed (Per-User Windows Installer). In-place self-updates and uninstall supported.',
            requiresAdmin: false,
            rebootMayBeRequired: false,
            canInstallOrUpdate: true,
            canUninstall: true,
            releaseUrl:
                'https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases',
          ),
          const ComponentEntryModel(
            id: ComponentId.vigembus,
            displayName: 'ViGEmBus Virtual Controller Driver',
            publisher: 'Nefarius Software Solutions e.U.',
            installed: true,
            installMode: ComponentInstallMode.systemDriver,
            installedVersion: '1.22.0',
            latestVersion: '1.22.0',
            updateStatus: ComponentUpdateStatus.upToDate,
            healthSummary:
                'Active. WHQL-signed virtual Xbox 360 & DualShock 4 driver ready.',
            requiresAdmin: true,
            rebootMayBeRequired: false,
            canInstallOrUpdate: true,
            canUninstall: true,
            releaseUrl: 'https://github.com/nefarius/ViGEmBus/releases',
          ),
          const ComponentEntryModel(
            id: ComponentId.hidhide,
            displayName: 'HidHide Double-Input Shield',
            publisher: 'Nefarius Software Solutions e.U.',
            installed: true,
            installMode: ComponentInstallMode.systemDriver,
            installedVersion: '1.5.230',
            latestVersion: '1.5.230',
            updateStatus: ComponentUpdateStatus.upToDate,
            healthSummary: 'Installed, allow-listed, and ready.',
            requiresAdmin: true,
            rebootMayBeRequired: true,
            canInstallOrUpdate: true,
            canUninstall: true,
            releaseUrl: 'https://github.com/nefarius/HidHide/releases',
          ),
          const ComponentEntryModel(
            id: ComponentId.vcredistX64,
            displayName: 'Microsoft Visual C++ x64 Runtime',
            publisher: 'Microsoft Corporation',
            installed: true,
            installMode: ComponentInstallMode.systemRuntime,
            installedVersion: '14.52.37029',
            latestVersion: '14.x Latest (Microsoft)',
            updateStatus: ComponentUpdateStatus.upToDate,
            healthSummary:
                'Installed (shared Windows C++ x64 runtime). Repair/update available; uninstall disabled.',
            requiresAdmin: true,
            rebootMayBeRequired: false,
            canInstallOrUpdate: true,
            canUninstall: false,
            releaseUrl: 'https://aka.ms/vs/17/release/vc_redist.x64.exe',
          ),
        ],
      );

  @override
  Future<ComponentTaskStatusModel?> checkComponentUpdates() async {
    checkUpdatesCalls++;
    return const ComponentTaskStatusModel(
      state: ComponentTaskState.succeeded,
      phase: ComponentTaskPhase.complete,
      action: 'check_updates',
      message: 'All component versions checked against official releases.',
    );
  }

  @override
  Future<ComponentTaskStatusModel> queryComponentTaskStatus() async =>
      ComponentTaskStatusModel.idle;

  @override
  Future<ComponentTaskStatusModel?> installOrUpdateComponent(
    ComponentId component,
  ) async {
    installedComponents.add(component);
    return ComponentTaskStatusModel(
      state: ComponentTaskState.succeeded,
      phase: ComponentTaskPhase.complete,
      component: component,
      action: 'install_or_update',
      message: '${component.defaultTitle} updated.',
    );
  }

  @override
  Future<ComponentTaskStatusModel?> uninstallComponent(
    ComponentId component,
  ) async {
    uninstalledComponents.add(component);
    return ComponentTaskStatusModel(
      state: ComponentTaskState.succeeded,
      phase: ComponentTaskPhase.complete,
      component: component,
      action: 'uninstall',
      message: '${component.defaultTitle} uninstalled.',
    );
  }

  @override
  Future<ComponentTaskStatusModel?> cancelComponentTask() async =>
      ComponentTaskStatusModel.idle;

  @override
  void dispose() {}
}

void main() {
  for (final size in const [
    Size(960, 640),
    Size(1280, 720),
    Size(1360, 840),
    Size(1920, 1080),
  ]) {
    testWidgets(
      'All 4 all-pads-visible views + Diagnostics render cleanly with 8 pads at ${size.width.toInt()}x${size.height.toInt()}',
      (tester) async {
        tester.view.physicalSize = size;
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        final backend = _FakeStudioBackend(eightPadMode: true);
        await tester.pumpWidget(
          PulsePadStudioApp(backend: backend, startPolling: false),
        );
        await tester.pumpAndSettle();

        // Diagnostics drawer must mount ZERO visualizer widgets when closed!
        expect(find.text('Live Diagnostics'), findsNothing);
        expect(find.text('Stick Circularity Test'), findsNothing);

        // Top Bar live Resource-Bus indicators (no cramped top dock strip!)
        expect(find.text('PulsePad Studio'), findsOneWidget);
        expect(find.text('Pads 8/8'), findsOneWidget);
        expect(find.text('XInput 4/4'), findsOneWidget);
        expect(find.text('BT Audio 4'), findsOneWidget);
        expect(find.text('BT Audio 2/2'), findsNothing);
        expect(find.text('P3 • Xbox Series • BT'), findsNothing);

        // View 0: Scrollable Controller 1..N Controls Studio
        expect(find.text('P1'), findsOneWidget);
        expect(
          find.text('DualSense Wireless Controller • Bluetooth'),
          findsWidgets,
        );
        expect(find.text('Game Output Mode'), findsWidgets);

        final controlsScroll = find.descendant(
          of: find.byType(ListView).first,
          matching: find.byType(Scrollable),
        );

        await tester.ensureVisible(find.text('Thumbsticks').first);
        await tester.tap(find.text('Thumbsticks').first);
        await tester.pumpAndSettle();
        expect(find.text('Thumbstick Response & Deadzones'), findsOneWidget);

        await tester.ensureVisible(find.text('Triggers').first);
        await tester.tap(find.text('Triggers').first);
        await tester.pumpAndSettle();
        expect(find.text('Hair-Trigger Actuation (L2 / R2)'), findsOneWidget);
        expect(find.text('DualSense Adaptive Triggers'), findsOneWidget);

        await tester.ensureVisible(find.text('Touch & Gyro').first);
        await tester.tap(find.text('Touch & Gyro').first);
        await tester.pumpAndSettle();
        expect(find.text('6-Axis Gyro Motion Aim'), findsOneWidget);

        // Scroll straight down through Controller 1 -> 2 -> 3 without any switcher!
        await tester.scrollUntilVisible(
          find.text('${ControllerModel.xboxSeries.label} • Bluetooth'),
          360,
          scrollable: controlsScroll,
        );
        expect(find.text('Native Xbox XInput Mode'), findsWidgets);

        // View 1: Scrollable Controller 1..N Audio & Haptics Hub (uncapped BT Audio 4!)
        await tester.tap(find.text('Audio & Haptics'));
        await tester.pumpAndSettle();
        expect(
          find.text('Multi-Controller Audio & Haptics Hub'),
          findsOneWidget,
        );
        expect(find.text('BT Audio 4 Active'), findsOneWidget);
        expect(
          find.text('P1 • DualSense Wireless Controller'),
          findsOneWidget,
        );

        // View 2: Scrollable Controller 1..N Lighting Studio (including DualSense Flash & effects!)
        await tester.tap(find.text('Lighting'));
        await tester.pumpAndSettle();
        expect(find.text('Controller Lighting (8 Connected)'), findsOneWidget);
        expect(find.text('Auto-Assign Colors'), findsOneWidget);
        expect(
          find.text('P1 • DualSense Wireless Controller'),
          findsOneWidget,
        );
        expect(find.text('Flash / Blink'), findsWidgets);
        expect(find.text('Rainbow Cycle'), findsWidgets);
        expect(find.text('Allow Game Lightbar Passthrough'), findsWidgets);
        final lightingScroll = find.descendant(
          of: find.byType(ListView).first,
          matching: find.byType(Scrollable),
        );
        await tester.scrollUntilVisible(
          find.text('P3 • ${ControllerModel.xboxSeries.label}'),
          300,
          scrollable: lightingScroll,
        );
        expect(find.text('Hardware Unsupported'), findsWidgets);

        // View 3: Devices & System (Connected Controllers 8/8 Matrix + Drivers)
        await tester.tap(find.text('Devices & System'));
        await tester.pumpAndSettle();
        expect(
          find.text('Connected Controllers (8/8) & Output Buses'),
          findsOneWidget,
        );
        final devicesScroll = find.descendant(
          of: find.byType(ListView).first,
          matching: find.byType(Scrollable),
        );
        await tester.scrollUntilVisible(
          find.text('Wireless Bluetooth Controllers'),
          220,
          scrollable: devicesScroll,
        );
        expect(find.text('Wireless Bluetooth Controllers'), findsOneWidget);
        await tester.scrollUntilVisible(
          find.text('Components, Drivers & Updates'),
          220,
          scrollable: devicesScroll,
        );
        expect(find.text('Components, Drivers & Updates'), findsOneWidget);

        // Toggle Top-Bar Diagnostics Drawer ON & verify All-Pads Matrix + Visualizers
        await tester.tap(find.text('Diagnostics'));
        await tester.pumpAndSettle();
        expect(find.text('Live Diagnostics'), findsOneWidget);
        expect(find.text('All-Pads Health Matrix (8/8)'), findsOneWidget);
        final diagScroll = find.descendant(
          of: find.byType(ListView).last,
          matching: find.byType(Scrollable),
        );
        await tester.scrollUntilVisible(
          find.text('Stick Circularity Test'),
          180,
          scrollable: diagScroll,
        );
        expect(find.text('Stick Circularity Test'), findsOneWidget);
        await tester.scrollUntilVisible(
          find.text('2-Finger Touchpad Canvas'),
          180,
          scrollable: diagScroll,
        );
        expect(find.text('2-Finger Touchpad Canvas'), findsOneWidget);
        await tester.scrollUntilVisible(
          find.text('6-Axis IMU Horizon'),
          180,
          scrollable: diagScroll,
        );
        expect(find.text('6-Axis IMU Horizon'), findsOneWidget);

        // Close Diagnostics Drawer
        await tester.tap(find.byTooltip('Close Diagnostics'));
        await tester.pumpAndSettle();
        expect(find.text('Live Diagnostics'), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'Scrollable P1..P3 cards, Xbox gating, HidHide Busy badge, E-STOP, and Profile Rules work cleanly',
    (tester) async {
      tester.view.physicalSize = const Size(1360, 840);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final backend = _FakeStudioBackend(hidhideBusy: true);
      backend.store = backend.store.copyWith(
        profiles: [
          backend.store.profiles.first.copyWith(
            linkedExecutables: [for (var i = 1; i <= 12; i++) 'game$i.exe'],
          ),
          ...backend.store.profiles.skip(1),
        ],
      );

      await tester.pumpWidget(
        PulsePadStudioApp(backend: backend, startPolling: false),
      );
      await tester.pumpAndSettle();

      // P1 card shows HidHide Busy status cleanly with no clipping
      expect(find.text('HidHide Busy'), findsWidgets);

      // Scroll directly down Controls feed to P3 physical Xbox Series card
      final controlsScroll = find.descendant(
        of: find.byType(ListView).first,
        matching: find.byType(Scrollable),
      );
      await tester.scrollUntilVisible(
        find.text('${ControllerModel.xboxSeries.label} • Bluetooth'),
        360,
        scrollable: controlsScroll,
      );
      expect(find.text('P3'), findsOneWidget);
      expect(
        find.text('${ControllerModel.xboxSeries.label} • Bluetooth'),
        findsOneWidget,
      );
      // Scroll a bit further so P3's entire card (hero + zone selector + inspector) is on-screen
      await tester.drag(controlsScroll, const Offset(0, -420));
      await tester.pumpAndSettle();
      expect(find.text('Native Xbox XInput Mode'), findsOneWidget);

      // Interact with P3 Xbox card's zone tabs directly
      await tester.ensureVisible(find.text('Thumbsticks').last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Thumbsticks').last);
      await tester.pumpAndSettle();
      expect(find.text('Native Xbox Thumbsticks'), findsOneWidget);

      await tester.ensureVisible(find.text('Triggers').last);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Triggers').last);
      await tester.pumpAndSettle();
      expect(find.text('Native Xbox Triggers (LT / RT)'), findsOneWidget);

      // Lighting tab scrolls cleanly from P1 -> P2 -> P3 with honest Xbox capability card inline
      await tester.tap(find.text('Lighting'));
      await tester.pumpAndSettle();
      final lightingScroll = find.descendant(
        of: find.byType(ListView).first,
        matching: find.byType(Scrollable),
      );
      await tester.scrollUntilVisible(
        find.text('Hardware Unsupported'),
        300,
        scrollable: lightingScroll,
      );
      expect(find.text('Hardware Unsupported'), findsOneWidget);

      // Devices & System shows distinct HidHide 'Busy (In Use)' badge when handle is contended!
      await tester.tap(find.text('Devices & System'));
      await tester.pumpAndSettle();
      final devicesScroll = find.descendant(
        of: find.byType(ListView).first,
        matching: find.byType(Scrollable),
      );
      await tester.scrollUntilVisible(
        find.text('Busy (In Use)'),
        220,
        scrollable: devicesScroll,
      );
      expect(find.text('Busy (In Use)'), findsOneWidget);
      expect(find.text('Retry HidHide Handle'), findsOneWidget);

      // Toggle E-STOP
      await tester.tap(find.text('E-STOP'));
      await tester.pumpAndSettle();
      expect(backend.emergencyStop, isTrue);
      expect(find.text('STOPPED (RESUME)'), findsOneWidget);

      await tester.tap(find.text('STOPPED (RESUME)'));
      await tester.pumpAndSettle();
      expect(backend.emergencyStop, isFalse);

      // Open Profile Rules Dialog with 12 linked executables (must NOT overflow!)
      await tester.tap(find.text('Auto-Switch'));
      await tester.pumpAndSettle();
      expect(find.text('Profiles & Auto-Switch Game Rules'), findsOneWidget);
      expect(find.text('game1.exe'), findsOneWidget);
      expect(find.text('LocalAppData'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('Bundled custom app icon asset is valid PNG and renders in top bar', (
    tester,
  ) async {
    final byteData = await rootBundle.load('assets/icon/pulsepad_icon.png');
    final bytes = byteData.buffer.asUint8List();
    expect(bytes.length, greaterThan(1024));
    expect(bytes.sublist(0, 4), equals([0x89, 0x50, 0x4E, 0x47]));

    tester.view.physicalSize = const Size(1280, 720);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final backend = _FakeStudioBackend();
    await tester.pumpWidget(
      PulsePadStudioApp(backend: backend, startPolling: false),
    );
    await tester.pumpAndSettle();

    final imageFinder = find.byType(Image);
    expect(imageFinder, findsOneWidget);
    final imageWidget = tester.widget<Image>(imageFinder);
    expect(imageWidget.image, isA<ResizeImage>());
    final resized = imageWidget.image as ResizeImage;
    expect(resized.width, equals(64));
    expect(resized.height, equals(64));
    expect(resized.imageProvider, isA<AssetImage>());
    expect(
      (resized.imageProvider as AssetImage).assetName,
      equals('assets/icon/pulsepad_icon.png'),
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'Component Manager renders all 4 components, top-bar Update pill, confirmation dialog, and --open-components',
    (tester) async {
      tester.view.physicalSize = const Size(1280, 820);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final backend = _FakeStudioBackend(appUpdateAvailable: true);
      await tester.pumpWidget(
        PulsePadStudioApp(
          backend: backend,
          startPolling: false,
          initialNavIndex: 0,
        ),
      );
      await tester.pumpAndSettle();

      // Top-bar Update pill appears and routes straight to Devices & System
      expect(find.text('Update v2.4.0'), findsOneWidget);
      await tester.tap(find.text('Update v2.4.0'));
      await tester.pumpAndSettle();

      // Scroll down to Components, Drivers & Updates card
      await tester.scrollUntilVisible(
        find.text('Components, Drivers & Updates'),
        250,
        scrollable: find.byType(Scrollable).last,
      );
      await tester.pumpAndSettle();
      expect(find.text('Components, Drivers & Updates'), findsOneWidget);
      expect(find.text('Check for Updates'), findsOneWidget);

      await tester.scrollUntilVisible(
        find.text('Microsoft Visual C++ x64 Runtime'),
        250,
        scrollable: find.byType(Scrollable).last,
      );
      await tester.pumpAndSettle();
      expect(find.text('ViGEmBus Virtual Controller Driver'), findsOneWidget);
      expect(find.text('HidHide Double-Input Shield'), findsOneWidget);
      expect(find.text('Microsoft Visual C++ x64 Runtime'), findsOneWidget);

      // Clicking Update to v2.4.0 opens the License + SHA-256 confirmation dialog before invoking backend
      await tester.scrollUntilVisible(
        find.text('Update to v2.4.0'),
        -200,
        scrollable: find.byType(Scrollable).last,
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Update to v2.4.0'));
      await tester.pumpAndSettle();
      expect(find.text('Update PulsePad Studio?'), findsOneWidget);
      expect(find.textContaining('All Rights Reserved'), findsOneWidget);
      expect(backend.installedComponents, isEmpty);

      await tester.tap(find.text('Continue to Update'));
      await tester.pumpAndSettle();
      expect(backend.installedComponents, [ComponentId.pulsepadStudio]);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'StudioSlider clamps non-finite and out-of-range values without crashing',
    (tester) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Column(
              children: [
                StudioSlider(
                  label: 'NaN Gain',
                  value: double.nan,
                  min: 0,
                  max: 100,
                  valueText: '0%',
                  onChanged: (_) {},
                ),
                StudioSlider(
                  label: 'Inf Gain',
                  value: double.infinity,
                  min: 10,
                  max: 100,
                  valueText: '10%',
                  onChanged: (_) {},
                ),
                StudioSlider(
                  label: 'Over Range',
                  value: 250,
                  min: 0,
                  max: 100,
                  valueText: '100%',
                  onChanged: (_) {},
                ),
              ],
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final sliders = tester.widgetList<Slider>(find.byType(Slider)).toList();
      expect(sliders.length, equals(3));
      expect(sliders[0].value, equals(0.0));
      expect(sliders[1].value, equals(10.0));
      expect(sliders[2].value, equals(100.0));
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'sanitizeCrashLogText redacts Windows/NT user paths and Bluetooth MACs across slash and case forms',
    () {
      const raw =
          r'Error at C:\Users\Alex\AppData\Local\PulsePadStudio '
          'uri=file:///c:/users/alex/file.txt '
          r'json="C:\\Users\\Alex\\dir" '
          r'nt=\Device\HarddiskVolume3\Users\Alex\pulsepad.exe '
          'bt=02:00:00:11:22:33 key=MAC:020000112233 id=DEV_020000112233';
      final clean = sanitizeCrashLogText(
        raw,
        userProfileOverride: r'C:\Users\Alex',
      );
      expect(clean.toLowerCase(), isNot(contains('alex')));
      expect(clean, isNot(contains('02:00:00:11:22:33')));
      expect(clean.toLowerCase(), isNot(contains('020000112233')));
      expect(clean, contains('%USERPROFILE%'));
      expect(clean, contains('XX:XX:XX:XX:XX:XX'));
      expect(clean, contains('MAC:XXXXXXXXXXXX'));
      expect(clean, contains('DEV_XXXXXXXXXXXX'));
    },
  );
}
