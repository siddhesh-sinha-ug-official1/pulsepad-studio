import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/component_models.dart';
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

        // 3. Offline-by-Default Component Package Manager & Verified Self-Updater
        _buildComponentsCard(context, env, hh),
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

  Widget _buildComponentsCard(
    BuildContext context,
    DriverEnvModel env,
    HidHideStatusModel hh,
  ) {
    final inv = vm.componentInventory;
    final task = vm.componentTask;
    final busy = task.isRunning;
    final entries = inv.entries.isNotEmpty
        ? inv.entries
        : _fallbackEntries(env, hh, inv);

    final checkedLabel = inv.lastCheckedUnixS == null
        ? 'Not checked yet (offline)'
        : _formatCheckedTime(inv.lastCheckedUnixS!);

    return StudioCard(
      title: 'Components, Drivers & Updates',
      subtitle:
          'Offline by default (zero background traffic) • ${inv.installMode.label} v${inv.appVersion} • Last checked: $checkedLabel',
      trailing: Wrap(
        spacing: 8,
        runSpacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          IconButton(
            tooltip: 'Re-scan local component & driver status (offline)',
            icon: const Icon(Icons.refresh_rounded, size: 19),
            onPressed: busy
                ? null
                : () {
                    vm.refreshDriverEnv();
                    vm.refreshComponents();
                  },
          ),
          FilledButton.icon(
            onPressed: busy ? null : vm.checkComponentUpdates,
            icon: busy && task.action == 'check_updates'
                ? const SizedBox(
                    width: 14,
                    height: 14,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.system_update_alt_rounded, size: 16),
            label: Text(
              busy && task.action == 'check_updates'
                  ? 'Checking...'
                  : 'Check for Updates',
            ),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (task.isRunning ||
              (task.error != null && task.error!.isNotEmpty)) ...[
            _buildTaskBanner(context, task),
            const SizedBox(height: 12),
          ],
          for (var i = 0; i < entries.length; i++) ...[
            _buildComponentRow(context, entries[i], env, hh, busy),
            if (i < entries.length - 1) const SizedBox(height: 10),
          ],
        ],
      ),
    );
  }

  List<ComponentEntryModel> _fallbackEntries(
    DriverEnvModel env,
    HidHideStatusModel hh,
    ComponentInventoryModel inv,
  ) {
    return [
      ComponentEntryModel(
        id: ComponentId.pulsepadStudio,
        displayName: 'PulsePad Studio',
        publisher: 'Siddhesh Sinha',
        installed: true,
        installMode: inv.installMode,
        installedVersion: inv.appVersion,
        updateStatus: ComponentUpdateStatus.unknown,
        healthSummary:
            'Running locally in ${inv.installMode.label} mode. Click Check for Updates to check official releases.',
        requiresAdmin: false,
        rebootMayBeRequired: false,
        canInstallOrUpdate: true,
        canUninstall: inv.installMode == ComponentInstallMode.installed,
        releaseUrl:
            'https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio/releases',
      ),
      ComponentEntryModel(
        id: ComponentId.vigembus,
        displayName: 'ViGEmBus Virtual Controller Driver',
        publisher: 'Nefarius Software Solutions e.U.',
        installed: env.vigemInstalled,
        installMode: env.vigemInstalled
            ? ComponentInstallMode.systemDriver
            : ComponentInstallMode.notInstalled,
        updateStatus: env.vigemInstalled
            ? ComponentUpdateStatus.unknown
            : ComponentUpdateStatus.notInstalled,
        healthSummary: env.vigemInstalled
            ? 'Active. Exposes wireless DualSense & DualShock 4 as Xbox 360 (X1-X4) or wired PlayStation 4 (DS1-DS8) pads with full rumble feedback.'
            : 'Not detected. Install the official WHQL-signed ViGEmBus driver to enable virtual Xbox 360 / PS4 controller emulation.',
        requiresAdmin: true,
        rebootMayBeRequired: false,
        canInstallOrUpdate: true,
        canUninstall: false,
        releaseUrl: 'https://github.com/nefarius/ViGEmBus/releases',
      ),
      ComponentEntryModel(
        id: ComponentId.hidhide,
        displayName: 'HidHide Double-Input Shield',
        publisher: 'Nefarius Software Solutions e.U.',
        installed: hh.installed,
        installMode: hh.installed
            ? ComponentInstallMode.systemDriver
            : ComponentInstallMode.notInstalled,
        updateStatus: hh.installed
            ? ComponentUpdateStatus.unknown
            : ComponentUpdateStatus.notInstalled,
        healthSummary: !hh.installed
            ? 'Optional WHQL filter driver that hides physical Sony controllers from games when virtual emulation is active, preventing double inputs.'
            : hh.busy
            ? 'Installed, but another app (such as HidHide Configuration Client or DS4Windows) currently holds its exclusive Windows control handle. Close that app and click Refresh.'
            : !hh.selfWhitelisted
            ? 'Installed - click Allow PulsePad so games only see your clean virtual controller while PulsePad retains direct access.'
            : hh.active
            ? 'Active and crash-protected. Cloaked pads are automatically restored on clean exit or restart.'
            : 'Allow-listed and ready. Use the Hide toggle on any controller card above or in Controls to shield physical controllers.',
        requiresAdmin: true,
        rebootMayBeRequired: true,
        canInstallOrUpdate: true,
        canUninstall: false,
        releaseUrl: 'https://github.com/nefarius/HidHide/releases',
      ),
      const ComponentEntryModel(
        id: ComponentId.vcredistX64,
        displayName: 'Microsoft Visual C++ x64 Runtime',
        publisher: 'Microsoft Corporation',
        installed: true,
        installMode: ComponentInstallMode.systemRuntime,
        latestVersion: '14.x Latest (Microsoft)',
        updateStatus: ComponentUpdateStatus.upToDate,
        healthSummary:
            'Shared Windows C++ x64 runtime. Repair/update available; uninstall is disabled for system safety.',
        requiresAdmin: true,
        rebootMayBeRequired: false,
        canInstallOrUpdate: true,
        canUninstall: false,
        releaseUrl: 'https://aka.ms/vs/17/release/vc_redist.x64.exe',
      ),
    ];
  }

  Widget _buildTaskBanner(BuildContext context, ComponentTaskStatusModel task) {
    final isErr =
        task.state == ComponentTaskState.failed &&
        task.error != null &&
        task.error!.isNotEmpty;
    final accent = isErr ? StudioColors.crimson : StudioColors.cyan;
    final progress = task.progressFraction;
    final bytesLabel =
        task.phase == ComponentTaskPhase.downloading && task.bytesDone > 0
        ? task.bytesTotal > 0
              ? '${(task.bytesDone / (1024 * 1024)).toStringAsFixed(1)} / ${(task.bytesTotal / (1024 * 1024)).toStringAsFixed(1)} MB'
              : '${(task.bytesDone / (1024 * 1024)).toStringAsFixed(1)} MB'
        : null;

    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: accent.withValues(alpha: 0.08),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: accent.withValues(alpha: 0.35)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Icon(
                isErr ? Icons.error_outline_rounded : Icons.sync_rounded,
                size: 17,
                color: accent,
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  isErr ? task.error! : task.message,
                  style: Theme.of(context).textTheme.bodySmall?.copyWith(
                    color: StudioColors.textPrimary,
                  ),
                ),
              ),
              if (bytesLabel != null) ...[
                const SizedBox(width: 8),
                Text(
                  bytesLabel,
                  style: Theme.of(context).textTheme.labelSmall?.copyWith(
                    color: StudioColors.cyan,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ],
              if (task.isRunning) ...[
                const SizedBox(width: 10),
                Tooltip(
                  message: task.cancellable
                      ? 'Cancel active check or download'
                      : 'Cannot cancel while waiting for elevated installer or applying update',
                  child: OutlinedButton(
                    onPressed: task.cancellable ? vm.cancelComponentTask : null,
                    child: const Text('Cancel'),
                  ),
                ),
              ],
            ],
          ),
          if (task.isRunning) ...[
            const SizedBox(height: 8),
            ClipRRect(
              borderRadius: BorderRadius.circular(4),
              child: LinearProgressIndicator(
                value: progress,
                minHeight: 5,
                backgroundColor: StudioColors.surfaceInput,
                color: StudioColors.cyan,
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildComponentRow(
    BuildContext context,
    ComponentEntryModel entry,
    DriverEnvModel env,
    HidHideStatusModel hh,
    bool busy,
  ) {
    final isHidHide = entry.id == ComponentId.hidhide;
    final isVigem = entry.id == ComponentId.vigembus;
    final isApp = entry.id == ComponentId.pulsepadStudio;
    final isVc = entry.id == ComponentId.vcredistX64;

    // Preserve exact live operational health text & badges for HidHide and ViGEmBus
    String statusText;
    Color badgeColor;
    IconData icon;
    String description = entry.healthSummary;

    if (isHidHide) {
      if (!hh.installed && !entry.installed) {
        statusText = 'Not Installed';
        badgeColor = StudioColors.amber;
        icon = Icons.warning_amber_rounded;
      } else if (hh.busy) {
        statusText = 'Busy (In Use)';
        badgeColor = StudioColors.amber;
        icon = Icons.lock_clock_rounded;
        description =
            'Installed, but another app (such as HidHide Configuration Client or DS4Windows) currently holds its exclusive Windows control handle. Close that app and click Refresh.';
      } else if (hh.installed && !hh.selfWhitelisted) {
        statusText = 'Needs Allow-List';
        badgeColor = StudioColors.amber;
        icon = Icons.verified_rounded;
        description =
            'Installed - click Allow PulsePad so games only see your clean virtual controller while PulsePad retains direct access.';
      } else if (entry.updateStatus == ComponentUpdateStatus.updateAvailable) {
        statusText = 'Update Available';
        badgeColor = StudioColors.cyan;
        icon = Icons.system_update_alt_rounded;
      } else if (hh.active) {
        statusText = 'Active & Shielding';
        badgeColor = StudioColors.emerald;
        icon = Icons.verified_rounded;
      } else {
        statusText = 'Ready';
        badgeColor = StudioColors.emerald;
        icon = Icons.verified_rounded;
      }
    } else if (isVigem) {
      if (!env.vigemInstalled && !entry.installed) {
        statusText = 'Not Installed';
        badgeColor = StudioColors.amber;
        icon = Icons.warning_amber_rounded;
      } else if (entry.updateStatus == ComponentUpdateStatus.updateAvailable) {
        statusText = 'Update Available';
        badgeColor = StudioColors.cyan;
        icon = Icons.system_update_alt_rounded;
      } else if (env.vigemInstalled) {
        statusText = entry.updateStatus == ComponentUpdateStatus.upToDate
            ? 'Up to Date'
            : 'Ready';
        badgeColor = StudioColors.emerald;
        icon = Icons.verified_rounded;
      } else {
        statusText = 'Reboot Needed';
        badgeColor = StudioColors.amber;
        icon = Icons.restart_alt_rounded;
      }
    } else {
      switch (entry.updateStatus) {
        case ComponentUpdateStatus.updateAvailable:
          statusText = 'Update Available';
          badgeColor = StudioColors.cyan;
          icon = Icons.system_update_alt_rounded;
        case ComponentUpdateStatus.upToDate:
          statusText = 'Up to Date';
          badgeColor = StudioColors.emerald;
          icon = Icons.verified_rounded;
        case ComponentUpdateStatus.notInstalled:
          statusText = 'Not Installed';
          badgeColor = StudioColors.amber;
          icon = Icons.warning_amber_rounded;
        case ComponentUpdateStatus.checkFailed:
          statusText = 'Check Failed';
          badgeColor = StudioColors.amber;
          icon = Icons.cloud_off_rounded;
        case ComponentUpdateStatus.unknown:
          statusText = entry.installed ? entry.installMode.label : 'Not Checked';
          badgeColor = entry.installed
              ? StudioColors.emerald
              : StudioColors.textSecondary;
          icon = entry.installed
              ? Icons.verified_rounded
              : Icons.info_outline_rounded;
      }
    }

    final versionMeta = <String>[
      if (entry.installedVersion != null) 'Installed v${entry.installedVersion}',
      if (entry.latestVersion != null && !isVc) 'Latest v${entry.latestVersion}',
      if (entry.publisher.isNotEmpty) entry.publisher,
    ].join(' • ');

    final actions = <Widget>[];

    // Preserve live HidHide operational controls directly on the HidHide card
    if (isHidHide && hh.installed) {
      if (hh.busy) {
        actions.add(
          OutlinedButton.icon(
            onPressed: busy ? null : () => vm.refreshDriverEnv(),
            icon: const Icon(Icons.refresh_rounded, size: 15),
            label: const Text('Retry HidHide Handle'),
          ),
        );
      } else if (!hh.selfWhitelisted) {
        actions.add(
          FilledButton(
            onPressed: busy ? null : () => vm.whitelistSelfInHidHide(),
            child: const Text('Allow PulsePad'),
          ),
        );
      } else {
        actions.add(
          OutlinedButton(
            onPressed: busy ? null : () => vm.setHidHideActive(!hh.active),
            child: Text(hh.active ? 'Pause Global Shield' : 'Enable Shield'),
          ),
        );
      }
    }

    // Install / Update primary button
    if (isApp) {
      if (entry.updateStatus == ComponentUpdateStatus.updateAvailable) {
        actions.add(
          FilledButton.icon(
            onPressed: busy
                ? null
                : () => _confirmAndRunComponentAction(
                    context,
                    entry: entry,
                    uninstall: false,
                  ),
            icon: const Icon(Icons.download_rounded, size: 15),
            label: Text(
              entry.latestVersion != null
                  ? 'Update to v${entry.latestVersion}'
                  : 'Update App',
            ),
          ),
        );
      }
    } else if (isVc) {
      actions.add(
        OutlinedButton.icon(
          onPressed: busy
              ? null
              : () => _confirmAndRunComponentAction(
                  context,
                  entry: entry,
                  uninstall: false,
                ),
          icon: const Icon(Icons.build_circle_outlined, size: 15),
          label: Text(entry.installed ? 'Repair / Update' : 'Install'),
        ),
      );
    } else if (!entry.installed) {
      actions.add(
        FilledButton.icon(
          onPressed: busy
              ? null
              : () => _confirmAndRunComponentAction(
                  context,
                  entry: entry,
                  uninstall: false,
                ),
          icon: const Icon(Icons.download_rounded, size: 15),
          label: const Text('Install'),
        ),
      );
    } else if (entry.updateStatus == ComponentUpdateStatus.updateAvailable) {
      actions.add(
        FilledButton.icon(
          onPressed: busy
              ? null
              : () => _confirmAndRunComponentAction(
                  context,
                  entry: entry,
                  uninstall: false,
                ),
          icon: const Icon(Icons.system_update_alt_rounded, size: 15),
          label: Text(
            entry.latestVersion != null
                ? 'Update to v${entry.latestVersion}'
                : 'Update',
          ),
        ),
      );
    }

    // Uninstall button (enabled for Installed PulsePad, ViGEmBus with MSI GUID, HidHide with MSI GUID)
    if (entry.canUninstall) {
      actions.add(
        OutlinedButton.icon(
          style: OutlinedButton.styleFrom(
            foregroundColor: StudioColors.crimson,
            side: BorderSide(
              color: StudioColors.crimson.withValues(alpha: 0.45),
            ),
          ),
          onPressed: busy
              ? null
              : () => _confirmAndRunComponentAction(
                  context,
                  entry: entry,
                  uninstall: true,
                ),
          icon: const Icon(Icons.delete_outline_rounded, size: 15),
          label: Text(isApp ? 'Uninstall App' : 'Uninstall'),
        ),
      );
    }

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
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: Icon(icon, color: badgeColor),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      entry.displayName,
                      style: Theme.of(context).textTheme.titleSmall,
                    ),
                    if (versionMeta.isNotEmpty) ...[
                      const SizedBox(height: 2),
                      Text(
                        versionMeta,
                        style: Theme.of(context).textTheme.labelSmall?.copyWith(
                          color: StudioColors.textSecondary,
                        ),
                      ),
                    ],
                    const SizedBox(height: 4),
                    Text(
                      description,
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                    if (entry.checkError != null &&
                        entry.checkError!.isNotEmpty) ...[
                      const SizedBox(height: 4),
                      Text(
                        'Last check error: ${entry.checkError}',
                        style: Theme.of(context).textTheme.labelSmall?.copyWith(
                          color: StudioColors.amber,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
              const SizedBox(width: 10),
              StatusBadge(label: statusText, color: badgeColor),
            ],
          ),
          if (actions.isNotEmpty) ...[
            const SizedBox(height: 10),
            Align(
              alignment: Alignment.centerRight,
              child: Wrap(
                spacing: 8,
                runSpacing: 8,
                alignment: WrapAlignment.end,
                children: actions,
              ),
            ),
          ],
        ],
      ),
    );
  }

  Future<void> _confirmAndRunComponentAction(
    BuildContext context, {
    required ComponentEntryModel entry,
    required bool uninstall,
  }) async {
    final verb = uninstall
        ? 'Uninstall'
        : entry.id == ComponentId.vcredistX64 && entry.installed
        ? 'Repair / Update'
        : entry.installed
        ? 'Update'
        : 'Install';

    final bullets = <String>[];
    if (entry.id == ComponentId.pulsepadStudio && !uninstall) {
      bullets.addAll([
        'Downloads the official release over HTTPS and verifies its SHA-256 checksum against SHA256SUMS.txt before applying.',
        'Flushes saved profiles and uncloaks active HidHide session devices cleanly, then closes and relaunches PulsePad Studio automatically.',
        'Your profiles in %LOCALAPPDATA%\\PulsePadStudio\\profiles.json are preserved.',
        'License notice: PulsePad Studio is dual-licensed under GNU AGPL-3.0 (or a separate Commercial License — see LICENSE and NOTICE).',
      ]);
    } else if (entry.id == ComponentId.pulsepadStudio && uninstall) {
      bullets.addAll([
        'Flushes profiles, uncloaks any HidHide session devices, closes PulsePad Studio, and opens the Windows uninstaller.',
        'Your saved profiles (%LOCALAPPDATA%\\PulsePadStudio\\profiles.json) and any system drivers (ViGEmBus / HidHide) are kept unless you remove them separately.',
      ]);
    } else if (entry.id == ComponentId.hidhide && uninstall) {
      bullets.addAll([
        'Requires Windows Administrator approval (UAC) and a Windows reboot afterward.',
        'Safety gate: PulsePad will uncloak its session devices first and will REFUSE to uninstall if HidHide is Busy or if any third-party cloaked devices remain.',
      ]);
    } else if (entry.id == ComponentId.hidhide && !uninstall) {
      bullets.addAll([
        'Downloads official WHQL HidHide over HTTPS and verifies its Authenticode certificate (Nefarius Software Solutions e.U.) before running.',
        'Requires Windows Administrator approval (UAC) and a Windows reboot to activate the HID filter driver.',
        'Strictly 1:1 controls — HidHide only shields physical Sony controllers to prevent double inputs.',
      ]);
    } else if (entry.id == ComponentId.vigembus && uninstall) {
      bullets.addAll([
        'Requires Windows Administrator approval (UAC).',
        'Active virtual Xbox 360 / DualShock 4 controllers will be unplugged cleanly before removal. Native Passthrough remains available without ViGEmBus.',
      ]);
    } else if (entry.id == ComponentId.vigembus && !uninstall) {
      bullets.addAll([
        'Downloads official WHQL ViGEmBus over HTTPS and verifies its Authenticode certificate (Nefarius Software Solutions e.U.) before running.',
        'Requires Windows Administrator approval (UAC). Active virtual pads will pause briefly during setup.',
        'Strictly 1:1 controls — zero macros, zero rapid-fire, zero anti-recoil.',
      ]);
    } else {
      bullets.addAll([
        'Downloads the official Microsoft Visual C++ x64 Runtime over HTTPS and verifies its Authenticode certificate (Microsoft Corporation).',
        'Requires Windows Administrator approval (UAC). Runs non-destructively with /norestart.',
      ]);
    }

    final confirmed = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text('$verb ${entry.displayName}?'),
        content: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 480),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final b in bullets) ...[
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Padding(
                      padding: EdgeInsets.only(top: 5),
                      child: Icon(
                        Icons.circle,
                        size: 6,
                        color: StudioColors.cyan,
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        b,
                        style: Theme.of(ctx).textTheme.bodySmall?.copyWith(
                          color: StudioColors.textPrimary,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 8),
              ],
            ],
          ),
        ),
        actions: [
          OutlinedButton(
            onPressed: () => Navigator.of(ctx).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: uninstall
                ? FilledButton.styleFrom(
                    backgroundColor: StudioColors.crimson,
                    foregroundColor: Colors.white,
                  )
                : null,
            onPressed: () => Navigator.of(ctx).pop(true),
            child: Text('Continue to $verb'),
          ),
        ],
      ),
    );

    if (confirmed != true) return;
    if (uninstall) {
      await vm.uninstallComponent(entry.id);
    } else {
      await vm.installOrUpdateComponent(entry.id);
    }
  }

  String _formatCheckedTime(int unixSeconds) {
    final dt = DateTime.fromMillisecondsSinceEpoch(unixSeconds * 1000);
    final hh = dt.hour.toString().padLeft(2, '0');
    final mm = dt.minute.toString().padLeft(2, '0');
    return '$hh:$mm';
  }
}
