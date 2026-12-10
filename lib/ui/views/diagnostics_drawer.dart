import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/diagnostics_visualizers.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// Toggleable Live Hardware Diagnostics Panel (mounted ONLY while toggled ON -> 0% cost when closed!).
/// Includes a live `P1..P8` Multi-Controller Health Matrix, per-slot isolated motor bench, and
/// keyed `StickCircularityPlot` that automatically resets peak rings when switching pads.
class DiagnosticsDrawer extends StatelessWidget {
  const DiagnosticsDrawer({super.key, required this.vm});

  final StudioViewModel vm;

  ControllerSlotSnapshot? _liveSlot() {
    final snap = vm.telemetry.snapshot;
    if (vm.selectedSlotIndex >= 0 && vm.selectedSlotIndex < snap.slots.length) {
      final s = snap.slots[vm.selectedSlotIndex];
      if (s.active) return s;
    }
    return snap.slots.where((s) => s.active).firstOrNull;
  }

  @override
  Widget build(BuildContext context) {
    final slot = vm.selectedSlot;
    final caps = vm.selectedCapabilities;
    final rumble = slot != null
        ? vm.testRumbleForSlot(slot.slotIndex)
        : (vm.testRumbleLeft, vm.testRumbleRight);

    return Container(
      color: StudioColors.chrome,
      child: Column(
        children: [
          // Header
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 12, 8, 10),
            child: Row(
              children: [
                const Icon(
                  Icons.monitor_heart_outlined,
                  size: 18,
                  color: StudioColors.cyan,
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    'Live Diagnostics',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                ),
                IconButton(
                  tooltip: 'Close Diagnostics',
                  icon: const Icon(Icons.close_rounded, size: 18),
                  onPressed: () => vm.toggleDiagnostics(false),
                ),
              ],
            ),
          ),
          const Divider(height: 1, color: StudioColors.borderSubtle),
          Expanded(
            child: ListView(
              padding: const EdgeInsets.all(14),
              children: [
                // 0. Live Multi-Pad Health Matrix (P1..P8, tap any row to inspect)
                ExcludeSemantics(
                  child: RepaintBoundary(
                    child: ListenableBuilder(
                      listenable: vm.telemetry,
                      builder: (context, _) {
                        final liveSlots = vm.telemetry.snapshot.slots
                            .where((s) => s.active)
                            .toList(growable: false);
                        if (liveSlots.length <= 1) {
                          return const SizedBox.shrink();
                        }
                        return Padding(
                          padding: const EdgeInsets.only(bottom: 12),
                          child: StudioCard(
                            title: 'All-Pads Health Matrix (${liveSlots.length}/8)',
                            padding: const EdgeInsets.all(10),
                            child: Column(
                              children: [
                                for (final s in liveSlots)
                                  InkWell(
                                    borderRadius: BorderRadius.circular(7),
                                    onTap: () => vm.selectSlot(s.slotIndex),
                                    child: Container(
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: 8,
                                        vertical: 6,
                                      ),
                                      margin: const EdgeInsets.only(bottom: 4),
                                      decoration: BoxDecoration(
                                        color: s.slotIndex == vm.selectedSlotIndex
                                            ? StudioColors.cyan.withValues(
                                                alpha: 0.12,
                                              )
                                            : StudioColors.surfaceInput,
                                        borderRadius: BorderRadius.circular(7),
                                        border: Border.all(
                                          color:
                                              s.slotIndex == vm.selectedSlotIndex
                                                  ? StudioColors.cyan.withValues(
                                                      alpha: 0.5,
                                                    )
                                                  : StudioColors.borderSubtle,
                                        ),
                                      ),
                                      child: Row(
                                        children: [
                                          Text(
                                            s.padLabel,
                                            style: const TextStyle(
                                              fontSize: 11,
                                              fontWeight: FontWeight.w700,
                                              color: StudioColors.cyan,
                                            ),
                                          ),
                                          const SizedBox(width: 6),
                                          Expanded(
                                            child: Text(
                                              s.model.shortLabel,
                                              maxLines: 1,
                                              overflow: TextOverflow.ellipsis,
                                              style: const TextStyle(
                                                fontSize: 11.5,
                                                color: StudioColors.textPrimary,
                                              ),
                                            ),
                                          ),
                                          Text(
                                            '${s.outputBusBadge} • ${s.rxHz}Hz',
                                            style: const TextStyle(
                                              fontSize: 11,
                                              color: StudioColors.textSecondary,
                                              fontFeatures: [
                                                FontFeature.tabularFigures(),
                                              ],
                                            ),
                                          ),
                                        ],
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        );
                      },
                    ),
                  ),
                ),

                // 1. Connection Health Summary (Focused Pad)
                ExcludeSemantics(
                  child: RepaintBoundary(
                    child: ListenableBuilder(
                      listenable: vm.telemetry,
                      builder: (context, _) {
                        final live = _liveSlot();
                        if (live == null) {
                          return const StudioCard(
                            title: 'Connection Health',
                            subtitle: 'No controller is currently awake.',
                            padding: EdgeInsets.all(12),
                            child: Text(
                              'Wake your DualSense, DualShock 4, or Xbox controller to run live sensor tests.',
                              style: TextStyle(
                                fontSize: 12,
                                color: StudioColors.textSecondary,
                              ),
                            ),
                          );
                        }
                        final p50Ms = live.p50WriteUs / 1000.0;
                        final warn =
                            live.droppedRxCrc > 5 || live.competingHandle;
                        final label = live.competingHandle
                            ? 'Shared App (${live.competingProcess.isEmpty ? 'Other' : live.competingProcess})'
                            : p50Ms <= 2.5
                            ? 'Healthy Link'
                            : 'Active Link';
                        return StudioCard(
                          title: '${live.padLabel} • ${live.model.shortLabel}',
                          subtitle:
                              '${live.transport.label} • Bus: ${live.outputBusBadge}',
                          padding: const EdgeInsets.all(12),
                          trailing: StatusBadge(
                            label: label,
                            color: warn
                                ? StudioColors.amber
                                : StudioColors.emerald,
                          ),
                          child: Wrap(
                            spacing: 8,
                            runSpacing: 8,
                            children: [
                              _miniMetric(
                                'Input',
                                '${live.rxHz} Hz',
                                StudioColors.cyan,
                              ),
                              _miniMetric(
                                'Write p50',
                                live.p50WriteUs > 0
                                    ? '${p50Ms.toStringAsFixed(2)} ms'
                                    : 'Idle',
                                StudioColors.emerald,
                              ),
                              _miniMetric(
                                'Drops',
                                '${live.droppedTx + live.droppedRxCrc}',
                                (live.droppedTx + live.droppedRxCrc) == 0
                                    ? StudioColors.emerald
                                    : StudioColors.amber,
                              ),
                            ],
                          ),
                        );
                      },
                    ),
                  ),
                ),
                const SizedBox(height: 12),

                // 2. Quick Motor & Audio Bench (Per-Slot Isolated 2s auto-stop)
                StudioCard(
                  title: slot != null
                      ? 'Motor & Audio Bench (${slot.padLabel})'
                      : 'Motor & Audio Bench',
                  padding: const EdgeInsets.all(12),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      StudioSlider(
                        label: 'Left Heavy Motor',
                        valueText: '${(rumble.$1 * 100 / 255).round()}%',
                        value: rumble.$1.toDouble(),
                        min: 0,
                        max: 255,
                        onChanged: slot == null
                            ? null
                            : (v) => vm.setTestRumbleForSlot(
                                slot,
                                v.round(),
                                rumble.$2,
                              ),
                      ),
                      StudioSlider(
                        label: 'Right Crisp Motor',
                        valueText: '${(rumble.$2 * 100 / 255).round()}%',
                        value: rumble.$2.toDouble(),
                        min: 0,
                        max: 255,
                        onChanged: slot == null
                            ? null
                            : (v) => vm.setTestRumbleForSlot(
                                slot,
                                rumble.$1,
                                v.round(),
                              ),
                      ),
                      const SizedBox(height: 6),
                      Wrap(
                        spacing: 8,
                        runSpacing: 8,
                        children: [
                          OutlinedButton.icon(
                            onPressed: slot == null
                                ? null
                                : () => vm.pulseMotors2s(targetSlot: slot),
                            icon: const Icon(Icons.vibration_rounded, size: 15),
                            label: const Text('Pulse Motors (2s)'),
                          ),
                          OutlinedButton.icon(
                            onPressed: slot == null
                                ? null
                                : () => vm.setTestRumbleForSlot(slot, 0, 0),
                            icon: const Icon(
                              Icons.stop_circle_outlined,
                              size: 15,
                            ),
                            label: const Text('Stop'),
                          ),
                          if (caps.hasAnyAudio)
                            FilledButton.icon(
                              onPressed: slot == null
                                  ? null
                                  : () => vm.playTestChirp(
                                      hapticsAlso: false,
                                      targetSlot: slot,
                                    ),
                              icon: const Icon(
                                Icons.music_note_rounded,
                                size: 15,
                              ),
                              label: const Text('Test Tone'),
                            ),
                        ],
                      ),
                    ],
                  ),
                ),
                const SizedBox(height: 12),

                // 3. Stick Circularity Error Plot (Keyed by slotIndex + generationId -> auto-resets on switch!)
                StudioCard(
                  padding: const EdgeInsets.all(12),
                  child: StickCircularityPlot(
                    key: ValueKey(
                      '${slot?.slotIndex ?? -1}:${slot?.generationId ?? 0}',
                    ),
                    telemetry: vm.telemetry,
                    slotIndex: vm.selectedSlotIndex,
                  ),
                ),
                const SizedBox(height: 12),

                // 4. Touchpad 2-Finger Live Canvas (Sony only)
                if (caps.touchpad2Finger.isSupported) ...[
                  StudioCard(
                    title: '2-Finger Touchpad Canvas',
                    padding: const EdgeInsets.all(12),
                    child: TouchpadLiveCanvas(
                      telemetry: vm.telemetry,
                      slotIndex: vm.selectedSlotIndex,
                    ),
                  ),
                  const SizedBox(height: 12),
                ],

                // 5. 6-Axis IMU Artificial Horizon (Sony only)
                if (caps.calibratedImu6Axis.isSupported) ...[
                  StudioCard(
                    title: '6-Axis IMU Horizon',
                    padding: const EdgeInsets.all(12),
                    child: ImuHorizonWidget(
                      telemetry: vm.telemetry,
                      slotIndex: vm.selectedSlotIndex,
                    ),
                  ),
                  const SizedBox(height: 12),
                ],

                // 6. Collapsed Advanced Hardware Telemetry
                AdvancedDisclosureCard(
                  title: 'Advanced Hardware Telemetry',
                  subtitle: 'Write percentiles, ASRC clock drift, CRC drops, ABI',
                  child: ExcludeSemantics(
                    child: RepaintBoundary(
                      child: ListenableBuilder(
                        listenable: vm.telemetry,
                        builder: (context, _) {
                          final snap = vm.telemetry.snapshot;
                          final live = _liveSlot();
                          return Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                'ABI v${snap.abiVersion} • Win Build ${snap.osBuild} • XInput ${snap.xinputBusUsedCount}/4 • BT Audio ${snap.btAudioActiveCount} • Foreground: ${snap.foregroundExe.isEmpty ? 'None' : snap.foregroundExe}',
                                style: Theme.of(context).textTheme.labelSmall,
                              ),
                              if (live != null) ...[
                                const SizedBox(height: 6),
                                Text(
                                  '${live.padLabel} (${live.outputBusBadge}) | p50/p95: ${live.p50WriteUs}/${live.p95WriteUs} µs | RX: ${live.rxHz} Hz\n'
                                  'ASRC: ${live.asrcPpm.toStringAsFixed(1)} ppm | TX/CRC drops: ${live.droppedTx}/${live.droppedRxCrc}\n'
                                  'Game Rumble L/R: ${live.gameRumbleL}/${live.gameRumbleR} | Audio Status: ${live.audioErrorCode.label}',
                                  style: const TextStyle(
                                    fontSize: 11.5,
                                    color: StudioColors.textSecondary,
                                    height: 1.45,
                                    fontFeatures: [
                                      FontFeature.tabularFigures(),
                                    ],
                                  ),
                                ),
                              ],
                            ],
                          );
                        },
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _miniMetric(String label, String value, Color color) {
    return Container(
      width: 102,
      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 7),
      decoration: BoxDecoration(
        color: StudioColors.surfaceInput,
        borderRadius: BorderRadius.circular(8),
        border: Border.all(color: StudioColors.borderSubtle),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            label,
            style: const TextStyle(
              fontSize: 10.5,
              color: StudioColors.textMuted,
            ),
          ),
          const SizedBox(height: 2),
          Text(
            value,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              fontSize: 12.5,
              fontWeight: FontWeight.w600,
              color: color,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ],
      ),
    );
  }
}
