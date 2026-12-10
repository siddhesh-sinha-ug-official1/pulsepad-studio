import 'dart:ui' show AppExitResponse;

import 'package:flutter/material.dart';
import 'package:pulsepad_studio/data/services/pulsepad_native_service.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/views/audio_haptics_view.dart';
import 'package:pulsepad_studio/ui/views/controls_studio_view.dart';
import 'package:pulsepad_studio/ui/views/devices_system_view.dart';
import 'package:pulsepad_studio/ui/views/diagnostics_drawer.dart';
import 'package:pulsepad_studio/ui/views/lighting_view.dart';
import 'package:pulsepad_studio/ui/widgets/profile_rules_dialog.dart';

/// Root PulsePad Studio Desktop Shell (Obsidian Peripheral Studio architecture).
///
/// Key invariants:
/// - Clean single-row top bar + left navigation rail; every primary tab renders ALL connected
///   controllers (`P1..PN`, up to 8) directly as a vertical scrollable feed of controller cards
///   (no cramped switcher dropdown or second horizontal tab bar).
/// - `AppLifecycleListener` scales polling to 0 Hz when minimized/hidden, 2 Hz when inactive
///   (15 Hz if Diagnostics is open), and flushes debounced profiles on exit (`<= 1200 ms`).
/// - Top-bar `Diagnostics` toggle mounts `0` visualizer widgets when closed (`0%` overhead).
class PulsePadStudioApp extends StatefulWidget {
  const PulsePadStudioApp({
    super.key,
    required this.backend,
    this.startPolling = true,
    this.initialNavIndex = 0,
    this.exitApp,
  });

  final PulsePadBackend backend;
  final bool startPolling;
  final int initialNavIndex;
  final Future<void> Function()? exitApp;

  @override
  State<PulsePadStudioApp> createState() => _PulsePadStudioAppState();
}

class _PulsePadStudioAppState extends State<PulsePadStudioApp> {
  late final StudioViewModel _vm;
  late final AppLifecycleListener _lifecycleListener;

  @override
  void initState() {
    super.initState();
    _vm = StudioViewModel(
      widget.backend,
      startPolling: widget.startPolling,
      initialNavIndex: widget.initialNavIndex,
      exitApp: widget.exitApp,
    );
    _lifecycleListener = AppLifecycleListener(
      onStateChange: _vm.telemetry.setLifecycleState,
      onExitRequested: () async {
        await _vm.flushProfilesForExit();
        return AppExitResponse.exit;
      },
    );
  }

  @override
  void dispose() {
    _lifecycleListener.dispose();
    _vm.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'PulsePad Studio',
      debugShowCheckedModeBanner: false,
      theme: buildPulsePadTheme(),
      home: _StudioShell(vm: _vm),
    );
  }
}

class _StudioShell extends StatelessWidget {
  const _StudioShell({required this.vm});

  final StudioViewModel vm;

  static const _navItems = <(IconData, String)>[
    (Icons.sports_esports_rounded, 'Controls'),
    (Icons.graphic_eq_rounded, 'Audio & Haptics'),
    (Icons.light_mode_rounded, 'Lighting'),
    (Icons.bluetooth_rounded, 'Devices & System'),
  ];

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: vm,
      builder: (context, _) {
        final activeSlots = vm.activeSlots;
        final snap = vm.snapshot;

        return Scaffold(
          backgroundColor: StudioColors.canvas,
          body: Column(
            children: [
              _buildTopBar(context, activeSlots, snap),
              const Divider(height: 1, color: StudioColors.borderSubtle),
              if (vm.rebootRecommendedBanner) _buildRebootBanner(context),
              if (vm.bannerMessage != null) _buildBanner(context),
              Expanded(
                child: LayoutBuilder(
                  builder: (context, constraints) {
                    final dockDiagnostics = constraints.maxWidth >= 1200;
                    final mainView = switch (vm.selectedNavIndex) {
                      0 => ControlsStudioView(vm: vm),
                      1 => AudioHapticsView(vm: vm),
                      2 => LightingView(vm: vm),
                      _ => DevicesSystemView(vm: vm),
                    };

                    return Stack(
                      children: [
                        Row(
                          children: [
                            _buildLeftRail(context),
                            const VerticalDivider(
                              width: 1,
                              color: StudioColors.borderSubtle,
                            ),
                            Expanded(child: mainView),
                            if (vm.diagnosticsOpen && dockDiagnostics) ...[
                              const VerticalDivider(
                                width: 1,
                                color: StudioColors.borderSubtle,
                              ),
                              SizedBox(
                                width: 392,
                                child: DiagnosticsDrawer(vm: vm),
                              ),
                            ],
                          ],
                        ),
                        if (vm.diagnosticsOpen && !dockDiagnostics)
                          Positioned.fill(
                            child: Row(
                              children: [
                                Expanded(
                                  child: GestureDetector(
                                    onTap: () => vm.toggleDiagnostics(false),
                                    child: Container(
                                      color: Colors.black.withValues(
                                        alpha: 0.45,
                                      ),
                                    ),
                                  ),
                                ),
                                Container(
                                  width: 392,
                                  decoration: const BoxDecoration(
                                    color: StudioColors.chrome,
                                    border: Border(
                                      left: BorderSide(
                                        color: StudioColors.border,
                                      ),
                                    ),
                                  ),
                                  child: DiagnosticsDrawer(vm: vm),
                                ),
                              ],
                            ),
                          ),
                      ],
                    );
                  },
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _buildTopBar(
    BuildContext context,
    List<ControllerSlotSnapshot> activeSlots,
    EngineSnapshot snap,
  ) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact = constraints.maxWidth < 1100;
        final xinputUsed = snap.xinputBusUsedCount;
        final btUsed = snap.btAudioActiveCount;
        final padCount = activeSlots.length;
        // Surface amber ONLY when a live wireless audio link actually experiences congestion/drops.
        final btCongested = activeSlots.any(
          (s) =>
              s.transport == ControllerTransport.bluetooth &&
              s.audioStreamingLive &&
              (s.audioErrorCode == AudioErrorCode.hidWriteError ||
                  s.p95WriteUs > 12000 ||
                  s.droppedTx > 5),
        );

        return Container(
          height: 56,
          color: StudioColors.chrome,
          padding: const EdgeInsets.symmetric(horizontal: 14),
          child: Row(
            children: [
              // Brand Emblem
              ClipRRect(
                borderRadius: BorderRadius.circular(8),
                child: Image.asset(
                  'assets/icon/pulsepad_icon.png',
                  width: 32,
                  height: 32,
                  cacheWidth: 64,
                  cacheHeight: 64,
                  fit: BoxFit.cover,
                  filterQuality: FilterQuality.medium,
                  gaplessPlayback: true,
                  semanticLabel: 'PulsePad Studio',
                  errorBuilder: (_, _, _) => Container(
                    width: 32,
                    height: 32,
                    decoration: BoxDecoration(
                      gradient: const LinearGradient(
                        colors: [StudioColors.cyan, StudioColors.indigo],
                      ),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: const Icon(
                      Icons.gamepad_rounded,
                      size: 18,
                      color: Color(0xFF04131A),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              const Text(
                'PulsePad Studio',
                style: TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w700,
                  color: StudioColors.textPrimary,
                  letterSpacing: -0.2,
                ),
              ),
              SizedBox(width: compact ? 10 : 18),

              // Live Resource-Bus Capacity Indicators (no artificial 2-pad BT audio wall!)
              Expanded(
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  child: Row(
                    children: [
                      _capacityPill(
                        label: 'Pads $padCount/8',
                        color: padCount > 0
                            ? StudioColors.cyan
                            : StudioColors.textSecondary,
                        tooltip:
                            '$padCount of 8 simultaneous physical controller slots connected. Scroll down in any tab to see all controllers 1 to N.',
                      ),
                      const SizedBox(width: 8),
                      _capacityPill(
                        label: 'XInput $xinputUsed/4',
                        color: xinputUsed >= 4
                            ? StudioColors.amber
                            : xinputUsed > 0
                            ? StudioColors.emerald
                            : StudioColors.textSecondary,
                        tooltip:
                            'Windows XInput bus supports at most 4 controllers (X1-X4). Route additional pads to Virtual PS4 (DS1-DS8) or Native.',
                      ),
                      const SizedBox(width: 8),
                      _capacityPill(
                        label: btCongested
                            ? 'BT Audio $btUsed (Congested)'
                            : 'BT Audio $btUsed',
                        color: btCongested
                            ? StudioColors.amber
                            : btUsed > 0
                            ? StudioColors.emerald
                            : StudioColors.textSecondary,
                        tooltip: btCongested
                            ? 'High Bluetooth radio write latency or packet drops detected across $btUsed wireless streams. Check 2.4 GHz interference or move pads to USB.'
                            : '$btUsed active Bluetooth audio stream${btUsed == 1 ? '' : 's'} running cleanly (up to 8 pads supported, bounded only by physical Bluetooth radio throughput).',
                      ),
                    ],
                  ),
                ),
              ),
              const SizedBox(width: 10),

              // Optional Update Available Pill (only visible after user-triggered check finds newer release)
              if (vm.componentInventory.appUpdateAvailable) ...[
                Tooltip(
                  message:
                      'PulsePad Studio v${vm.componentInventory.appLatestVersion ?? ''} is available — click to review and update',
                  child: FilledButton.icon(
                    style: FilledButton.styleFrom(
                      backgroundColor: StudioColors.emerald.withValues(
                        alpha: 0.16,
                      ),
                      foregroundColor: StudioColors.emerald,
                      side: BorderSide(
                        color: StudioColors.emerald.withValues(alpha: 0.55),
                      ),
                      padding: EdgeInsets.symmetric(
                        horizontal: compact ? 8 : 10,
                        vertical: 8,
                      ),
                    ),
                    onPressed: () => vm.selectNav(3),
                    icon: const Icon(Icons.system_update_alt_rounded, size: 15),
                    label: Text(
                      'Update v${vm.componentInventory.appLatestVersion ?? ''}',
                      style: const TextStyle(
                        fontSize: 11.5,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
              ],

              // Profile Rules & Auto-Switch Button
              Tooltip(
                message:
                    'Create custom profiles & link games for automatic switching',
                child: OutlinedButton.icon(
                  style: OutlinedButton.styleFrom(
                    padding: EdgeInsets.symmetric(
                      horizontal: compact ? 9 : 11,
                      vertical: 9,
                    ),
                  ),
                  onPressed: () {
                    showDialog<void>(
                      context: context,
                      builder: (_) => ProfileRulesDialog(vm: vm),
                    );
                  },
                  icon: Icon(
                    Icons.auto_awesome_rounded,
                    size: 15,
                    color: vm.profileStore.autoSwitchEnabled
                        ? StudioColors.cyan
                        : StudioColors.textMuted,
                  ),
                  label: Text(
                    vm.profileStore.autoSwitchEnabled
                        ? 'Auto-Switch'
                        : 'Profiles',
                    style: const TextStyle(fontSize: 12),
                  ),
                ),
              ),
              const SizedBox(width: 8),

              // Top-Bar Toggleable Diagnostics Drawer Button (0% overhead when closed!)
              Tooltip(
                message:
                    'Toggle live stick circularity, touchpad, IMU & hardware diagnostics',
                child: OutlinedButton.icon(
                  style: OutlinedButton.styleFrom(
                    backgroundColor: vm.diagnosticsOpen
                        ? StudioColors.cyan.withValues(alpha: 0.16)
                        : Colors.transparent,
                    foregroundColor: vm.diagnosticsOpen
                        ? StudioColors.cyan
                        : StudioColors.textPrimary,
                    side: BorderSide(
                      color: vm.diagnosticsOpen
                          ? StudioColors.cyan.withValues(alpha: 0.65)
                          : StudioColors.border,
                    ),
                    padding: EdgeInsets.symmetric(
                      horizontal: compact ? 9 : 11,
                      vertical: 9,
                    ),
                  ),
                  onPressed: () => vm.toggleDiagnostics(),
                  icon: Icon(
                    Icons.monitor_heart_outlined,
                    size: 16,
                    color: vm.diagnosticsOpen
                        ? StudioColors.cyan
                        : StudioColors.textSecondary,
                  ),
                  label: const Text(
                    'Diagnostics',
                    style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600),
                  ),
                ),
              ),
              const SizedBox(width: 8),

              // Preemptive Atomic Emergency Stop Pill
              FilledButton.icon(
                style: FilledButton.styleFrom(
                  backgroundColor: snap.emergencyStopActive
                      ? StudioColors.crimson
                      : StudioColors.crimson.withValues(alpha: 0.16),
                  foregroundColor: snap.emergencyStopActive
                      ? Colors.white
                      : StudioColors.crimson,
                  side: BorderSide(
                    color: StudioColors.crimson.withValues(alpha: 0.6),
                  ),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 9,
                  ),
                ),
                onPressed: () => vm.setEmergencyStop(!snap.emergencyStopActive),
                icon: const Icon(Icons.power_settings_new_rounded, size: 16),
                label: Text(
                  snap.emergencyStopActive ? 'STOPPED (RESUME)' : 'E-STOP',
                  style: const TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }

  Widget _capacityPill({
    required String label,
    required Color color,
    required String tooltip,
  }) {
    return Tooltip(
      message: tooltip,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
        decoration: BoxDecoration(
          color: color.withValues(alpha: 0.10),
          borderRadius: BorderRadius.circular(999),
          border: Border.all(color: color.withValues(alpha: 0.35)),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 6,
              height: 6,
              decoration: BoxDecoration(color: color, shape: BoxShape.circle),
            ),
            const SizedBox(width: 6),
            Text(
              label,
              style: TextStyle(
                fontSize: 11.5,
                fontWeight: FontWeight.w600,
                color: color,
                fontFeatures: const [FontFeature.tabularFigures()],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildRebootBanner(BuildContext context) {
    return Container(
      color: StudioColors.amber.withValues(alpha: 0.14),
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
      child: Row(
        children: [
          const Icon(
            Icons.restart_alt_rounded,
            size: 16,
            color: StudioColors.amber,
          ),
          const SizedBox(width: 8),
          const Expanded(
            child: Text(
              'Windows reboot recommended to finish applying driver changes (e.g., HidHide filter driver).',
              style: TextStyle(
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: StudioColors.textPrimary,
              ),
            ),
          ),
          IconButton(
            tooltip: 'Dismiss reboot notice',
            visualDensity: VisualDensity.compact,
            padding: EdgeInsets.zero,
            constraints: const BoxConstraints(minWidth: 28, minHeight: 28),
            onPressed: vm.dismissRebootBanner,
            icon: const Icon(
              Icons.close_rounded,
              size: 16,
              color: StudioColors.textSecondary,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildBanner(BuildContext context) {
    return Container(
      color: StudioColors.elevated,
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 7),
      child: Row(
        children: [
          const Icon(
            Icons.info_outline_rounded,
            size: 15,
            color: StudioColors.cyan,
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              vm.bannerMessage!,
              style: const TextStyle(
                fontSize: 12,
                color: StudioColors.textPrimary,
              ),
            ),
          ),
          IconButton(
            tooltip: 'Dismiss notice',
            visualDensity: VisualDensity.compact,
            padding: EdgeInsets.zero,
            constraints: const BoxConstraints(minWidth: 28, minHeight: 28),
            onPressed: vm.clearBanner,
            icon: const Icon(
              Icons.close_rounded,
              size: 16,
              color: StudioColors.textSecondary,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildLeftRail(BuildContext context) {
    return Container(
      width: 184,
      color: StudioColors.chrome,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (var i = 0; i < _navItems.length; i++) ...[
            _navTile(
              icon: _navItems[i].$1,
              label: _navItems[i].$2,
              selected: vm.selectedNavIndex == i,
              onTap: () => vm.selectNav(i),
            ),
            const SizedBox(height: 6),
          ],
          const Spacer(),
          const Divider(height: 20, color: StudioColors.borderSubtle),
          OutlinedButton.icon(
            onPressed: vm.rescanControllers,
            icon: const Icon(Icons.refresh_rounded, size: 16),
            label: const Text('Rescan Pads'),
          ),
        ],
      ),
    );
  }

  Widget _navTile({
    required IconData icon,
    required String label,
    required bool selected,
    required VoidCallback onTap,
  }) {
    return InkWell(
      borderRadius: BorderRadius.circular(10),
      onTap: onTap,
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 140),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
        decoration: BoxDecoration(
          color: selected
              ? StudioColors.cyan.withValues(alpha: 0.14)
              : Colors.transparent,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(
            color: selected
                ? StudioColors.cyan.withValues(alpha: 0.45)
                : Colors.transparent,
          ),
        ),
        child: Row(
          children: [
            Icon(
              icon,
              size: 18,
              color: selected ? StudioColors.cyan : StudioColors.textSecondary,
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 13,
                  fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
                  color: selected
                      ? StudioColors.textPrimary
                      : StudioColors.textSecondary,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
