import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/interactive_controller_hero.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// All-Pads Connected Controllers & Bus Matrix, Wireless Bluetooth Manager,
/// ViGEmBus / HidHide (Installed / Busy / Ready) Health, and Local Companion Servers View.
class DevicesSystemView extends StatelessWidget {
  const DevicesSystemView({super.key, required this.vm});

  final StudioViewModel vm;

  @override
  Widget build(BuildContext context) {
    final env = vm.driverEnv;
    final snap = vm.snapshot;
    final activeSlots = vm.activeSlots;
    final hh = env.hidhide;

    return ListView(
      padding: const EdgeInsets.all(20),
      children: [
        // 1. All-Pads Connected Controllers & OS Output Buses Matrix (P1..P8)
        StudioCard(
          title: 'Connected Controllers (${activeSlots.length}/8) & Output Buses',
          subtitle:
              'XInput lanes used: ${snap.xinputBusUsedCount}/4 • Virtual PS4 lanes open: DS1-DS8 • Active BT audio streams: ${snap.btAudioActiveCount}',
          trailing: OutlinedButton.icon(
            onPressed: vm.rescanControllers,
            icon: const Icon(Icons.refresh_rounded, size: 15),
            label: const Text('Rescan'),
          ),
          child: activeSlots.isEmpty
              ? const Text(
                  'No controllers connected yet. Plug in a USB controller or wake a paired Bluetooth pad.',
                  style: TextStyle(color: StudioColors.textSecondary),
                )
              : Column(
                  children: [
                    for (var i = 0; i < activeSlots.length; i++) ...[
                      _connectedPadRow(context, activeSlots[i], hh),
                      if (i < activeSlots.length - 1) const SizedBox(height: 8),
                    ],
                  ],
                ),
        ),
        const SizedBox(height: 16),

        // 2. 1-Click Bluetooth Controller Manager
        StudioCard(
          title: 'Wireless Bluetooth Controllers',
          subtitle:
              'Connect, repair stuck Windows Bluetooth links, or power off paired DualSense, DualShock 4, and Xbox controllers.',
          trailing: Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              OutlinedButton.icon(
                onPressed: vm.btScanning
                    ? null
                    : () => vm.scanBluetooth(activeInquiry: false),
                icon: const Icon(Icons.refresh_rounded, size: 16),
                label: const Text('Refresh'),
              ),
              FilledButton.icon(
                onPressed: vm.btScanning
                    ? null
                    : () => vm.scanBluetooth(activeInquiry: true),
                icon: vm.btScanning
                    ? const SizedBox(
                        width: 14,
                        height: 14,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.bluetooth_searching_rounded, size: 16),
                label: Text(vm.btScanning ? 'Scanning...' : 'Scan Pairing Mode'),
              ),
            ],
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (snap.lastBtStatus.isNotEmpty) ...[
                Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 9,
                  ),
                  decoration: BoxDecoration(
                    color: StudioColors.surfaceInput,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: StudioColors.borderSubtle),
                  ),
                  child: Row(
                    children: [
                      const Icon(
                        Icons.bluetooth_rounded,
                        size: 16,
                        color: StudioColors.cyan,
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          snap.lastBtStatus,
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: 12),
              ],
              if (vm.btCandidates.isEmpty)
                const Text(
                  'No wireless gamepads found yet. Put your controller in pairing mode (PlayStation: hold PS + Create/Share; Xbox: hold Pair button) and click "Scan Pairing Mode".',
                  style: TextStyle(color: StudioColors.textSecondary),
                )
              else
                for (final c in vm.btCandidates) ...[
                  Container(
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: StudioColors.surfaceInput,
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: StudioColors.borderSubtle),
                    ),
                    child: Wrap(
                      spacing: 12,
                      runSpacing: 8,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      alignment: WrapAlignment.spaceBetween,
                      children: [
                        Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Icon(
                              Icons.sports_esports_rounded,
                              color: c.connected
                                  ? StudioColors.emerald
                                  : StudioColors.textSecondary,
                            ),
                            const SizedBox(width: 10),
                            Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  c.name,
                                  style: Theme.of(context).textTheme.titleSmall,
                                ),
                                Text(
                                  '${c.macText} • ${c.connected ? 'Connected' : c.remembered ? 'Paired (Sleeping)' : 'In Pairing Mode'}',
                                  style: Theme.of(context).textTheme.labelSmall,
                                ),
                              ],
                            ),
                          ],
                        ),
                        Wrap(
                          spacing: 8,
                          children: [
                            FilledButton(
                              onPressed: () =>
                                  vm.connectBluetooth(c.mac, forceRebond: false),
                              child: const Text('Connect'),
                            ),
                            OutlinedButton(
                              onPressed: () =>
                                  vm.connectBluetooth(c.mac, forceRebond: true),
                              child: const Text('Fix / Re-Pair'),
                            ),
                            if (c.connected)
                              OutlinedButton(
                                onPressed: () => vm.powerOffBluetooth(c.mac),
                                child: const Text('Power Off'),
                              ),
                          ],
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(height: 8),
                ],
            ],
          ),
        ),
        const SizedBox(height: 16),

        // 3. Game Compatibility & Anti-Cheat Safe Drivers (ViGEmBus + HidHide)
        StudioCard(
          title: 'PC Game Compatibility Drivers',
          subtitle:
              'WHQL Microsoft-signed drivers for wireless Xbox 360 / PS4 play with strictly 1:1 controls and zero macros.',
          trailing: IconButton(
            tooltip: 'Re-check ViGEmBus & HidHide driver status immediately',
            icon: const Icon(Icons.refresh_rounded, size: 19),
            onPressed: () => vm.refreshDriverEnv(),
          ),
          child: Column(
            children: [
              _driverRow(
                context,
                name: 'ViGEmBus Virtual Controller Driver',
                description: env.vigemInstalled
                    ? 'Active. Exposes wireless DualSense & DualShock 4 as Xbox 360 (X1-X4) or wired PlayStation 4 (DS1-DS8) pads with full rumble feedback.'
                    : 'Not detected. Install the official WHQL-signed ViGEmBus driver to enable virtual Xbox 360 / PS4 controller emulation.',
                badgeColor: env.vigemInstalled
                    ? StudioColors.emerald
                    : StudioColors.amber,
                icon: env.vigemInstalled
                    ? Icons.verified_rounded
                    : Icons.warning_amber_rounded,
                statusText: env.vigemInstalled ? 'Ready' : 'Not Installed',
              ),
              const SizedBox(height: 10),
              _driverRow(
                context,
                name: 'HidHide Double-Input Shield',
                description: !hh.installed
                    ? 'Optional WHQL filter driver that hides physical Sony controllers from games when virtual emulation is active, preventing double inputs.'
                    : hh.busy
                    ? 'Installed, but another app (such as HidHide Configuration Client or DS4Windows) currently holds its exclusive Windows control handle. Close that app and click Refresh.'
                    : !hh.selfWhitelisted
                    ? 'Installed - click Allow PulsePad so games only see your clean virtual controller while PulsePad retains direct access.'
                    : hh.active
                    ? 'Active and crash-protected. Cloaked pads are automatically restored on clean exit or restart.'
                    : 'Allow-listed and ready. Use the Hide toggle on any controller card above or in Controls to shield physical controllers.',
                badgeColor: !hh.installed || hh.busy || !hh.selfWhitelisted
                    ? StudioColors.amber
                    : StudioColors.emerald,
                icon: !hh.installed
                    ? Icons.warning_amber_rounded
                    : hh.busy
                    ? Icons.lock_clock_rounded
                    : Icons.verified_rounded,
                statusText: !hh.installed
                    ? 'Not Installed'
                    : hh.busy
                    ? 'Busy (In Use)'
                    : !hh.selfWhitelisted
                    ? 'Needs Allow-List'
                    : hh.active
                    ? 'Active & Shielding'
                    : 'Ready',
                action: !hh.installed
                    ? null
                    : hh.busy
                    ? OutlinedButton.icon(
                        onPressed: () => vm.refreshDriverEnv(),
                        icon: const Icon(Icons.refresh_rounded, size: 15),
                        label: const Text('Retry HidHide Handle'),
                      )
                    : !hh.selfWhitelisted
                    ? FilledButton(
                        onPressed: () => vm.whitelistSelfInHidHide(),
                        child: const Text('Allow PulsePad'),
                      )
                    : OutlinedButton(
                        onPressed: () => vm.setHidHideActive(!hh.active),
                        child: Text(
                          hh.active ? 'Pause Global Shield' : 'Enable Shield',
                        ),
                      ),
              ),
            ],
          ),
        ),
        const SizedBox(height: 16),

        // 4. Optional Companion Motion & Studio Integrations (Collapsed by default)
        AdvancedDisclosureCard(
          title: 'Companion Motion & Studio Servers',
          subtitle:
              'Optional loopback-only (127.0.0.1) servers for emulators (Cemu / Dolphin / Ryujinx) and CueBus.',
          child: Column(
            children: [
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('Cemuhook DSU Motion Server (127.0.0.1:26760)'),
                subtitle: Text(
                  vm.dsuEnabled
                      ? 'Running locally (${snap.dsuSubscribers} connected app${snap.dsuSubscribers == 1 ? '' : 's'}) • Allocates 4 DSU lanes strictly to IMU-capable Sony pads'
                      : 'Streams calibrated 6-axis gyro & touchpad locally to emulators',
                ),
                value: vm.dsuEnabled,
                onChanged: (v) => vm.setDsuServer(v),
              ),
              const Divider(height: 16),
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                title: const Text('CueBus Loopback Receiver (127.0.0.1:17421)'),
                subtitle: const Text(
                  'Receives live beat/drop haptic & lightbar cues from local music tools',
                ),
                value: vm.cuebusEnabled,
                onChanged: (v) => vm.setCueBus(v),
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _connectedPadRow(
    BuildContext context,
    ControllerSlotSnapshot s,
    HidHideStatusModel hh,
  ) {
    final profile = vm.profileForSlot(s);
    final xinputFull = vm.isSlotXInputBusFull(s);
    final busBadge = xinputFull ? 'XInput Full' : s.outputBusBadge;
    final busColor = xinputFull
        ? StudioColors.amber
        : (s.model.isXbox || s.virtualOutputConnected) &&
                busBadge.startsWith('X')
        ? StudioColors.emerald
        : s.virtualOutputConnected && busBadge.startsWith('DS')
        ? StudioColors.cyan
        : StudioColors.textSecondary;
    final canCloak = s.capabilities.supportsVirtualXbox360.isSupported &&
        hh.installed &&
        !hh.busy;
    final hasBtMac = s.transport == ControllerTransport.bluetooth &&
        s.btMac.any((b) => b != 0);

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (_) => vm.selectSlot(s.slotIndex),
      child: Container(
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: StudioColors.surfaceInput,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(
            color: s.slotIndex == vm.selectedSlotIndex
                ? StudioColors.cyan.withValues(alpha: 0.55)
                : StudioColors.borderSubtle,
          ),
        ),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final showPreview = constraints.maxWidth >= 520;
            final detailsAndActions = Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Row(
                  children: [
                    StatusBadge(label: s.padLabel, color: StudioColors.cyan),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            '${s.model.label} (${s.transport.label})',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Theme.of(context).textTheme.titleSmall,
                          ),
                          Text(
                            'Profile: ${profile.name}${s.batteryPct > 0 ? ' • Battery ${s.batteryPct}%' : ''}',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Theme.of(context).textTheme.labelSmall,
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 8,
                  runSpacing: 6,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    StatusBadge(label: busBadge, color: busColor),
                    if (canCloak)
                      OutlinedButton.icon(
                        onPressed: () => vm.toggleSlotHidHideCloak(
                          !s.hidhideCloaked,
                          targetSlot: s,
                        ),
                        icon: Icon(
                          s.hidhideCloaked
                              ? Icons.visibility_off_rounded
                              : Icons.visibility_rounded,
                          size: 15,
                        ),
                        label: Text(s.hidhideCloaked ? 'Unhide' : 'Hide'),
                      ),
                    if (hasBtMac)
                      OutlinedButton(
                        onPressed: () => vm.powerOffBluetooth(s.btMac),
                        child: const Text('Power Off'),
                      ),
                  ],
                ),
              ],
            );

            if (!showPreview) return detailsAndActions;

            return Row(
              crossAxisAlignment: CrossAxisAlignment.center,
              children: [
                SizedBox(
                  width: 136,
                  height: 84,
                  child: InteractiveControllerHero(
                    telemetry: vm.telemetry,
                    slotIndex: s.slotIndex,
                    ledSettings: profile.leds,
                    selectedRegion: ControllerHeroRegion.buttons,
                    compact: true,
                  ),
                ),
                const SizedBox(width: 14),
                Expanded(child: detailsAndActions),
              ],
            );
          },
        ),
      ),
    );
  }

  Widget _driverRow(
    BuildContext context, {
    required String name,
    required String description,
    required Color badgeColor,
    required IconData icon,
    required String statusText,
    Widget? action,
  }) {
    return Container(
      padding: const EdgeInsets.all(13),
      decoration: BoxDecoration(
        color: StudioColors.surfaceInput,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: StudioColors.borderSubtle),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Icon(icon, color: badgeColor),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(name, style: Theme.of(context).textTheme.titleSmall),
                    const SizedBox(height: 2),
                    Text(
                      description,
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 10),
              StatusBadge(label: statusText, color: badgeColor),
            ],
          ),
          if (action != null) ...[
            const SizedBox(height: 10),
            Align(alignment: Alignment.centerRight, child: action),
          ],
        ],
      ),
    );
  }
}
