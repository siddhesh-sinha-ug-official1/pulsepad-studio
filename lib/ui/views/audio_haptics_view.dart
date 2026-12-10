import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/interactive_controller_hero.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// Vertical Scrollable Controller `1..N` Audio & Haptics Mixer:
/// - Scroll seamlessly from Controller 1 down to Controller N (`P1..P8`).
/// - Matches the unified side-by-side notebook layout: compact live controller silhouette + live
///   16-band spectrum on the left, independent audio output / Windows source / tactile feel on the right.
/// - Zero artificial 2-pad Bluetooth audio ceiling: all connected pads can stream simultaneously up
///   to the physical host radio limit, with live per-pad link congestion awareness.
class AudioHapticsView extends StatelessWidget {
  const AudioHapticsView({super.key, required this.vm});

  final StudioViewModel vm;

  @override
  Widget build(BuildContext context) {
    final activeSlots = vm.activeSlots;
    final topo = vm.audioTopology;
    final btUsed = vm.snapshot.btAudioActiveCount;
    final btCongested = activeSlots.any(
      (s) =>
          s.transport == ControllerTransport.bluetooth &&
          s.audioStreamingLive &&
          (s.audioErrorCode == AudioErrorCode.hidWriteError ||
              s.p95WriteUs > 12000 ||
              s.droppedTx > 5),
    );

    final itemCount = 1 + (activeSlots.isEmpty ? 1 : activeSlots.length);

    return ListView.separated(
      padding: const EdgeInsets.all(20),
      itemCount: itemCount,
      separatorBuilder: (_, _) => const SizedBox(height: 16),
      itemBuilder: (context, index) {
        if (index == 0) {
          return StudioCard(
            title: 'Multi-Controller Audio & Haptics Hub',
            subtitle: topo.processLoopbackSupported
                ? 'Scroll down to route any Windows app (Win11 Per-App Capture) or output device independently to each connected controller.'
                : 'Scroll down to route Windows audio devices independently to each connected controller with zero cross-pad interference.',
            trailing: Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                StatusBadge(
                  label: btCongested
                      ? 'BT Audio $btUsed (Congested)'
                      : 'BT Audio $btUsed Active',
                  color: btCongested
                      ? StudioColors.amber
                      : btUsed > 0
                      ? StudioColors.emerald
                      : StudioColors.cyan,
                ),
                IconButton(
                  tooltip: 'Refresh Windows audio devices & active apps',
                  icon: const Icon(Icons.refresh_rounded, size: 19),
                  onPressed: () => vm.refreshAudioTopology(),
                ),
              ],
            ),
            child: Container(
              padding: const EdgeInsets.all(11),
              decoration: BoxDecoration(
                color: StudioColors.surfaceInput,
                borderRadius: BorderRadius.circular(10),
                border: Border.all(color: StudioColors.borderSubtle),
              ),
              child: Row(
                children: [
                  const Icon(
                    Icons.info_outline_rounded,
                    size: 16,
                    color: StudioColors.cyan,
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(
                      'DualSense uses 48 kHz voice-coil audio haptics, while DualShock 4 and Xbox use our physics-calibrated rumble motor bass engine. Shared sources automatically reuse one capture thread while keeping every pad independent.',
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                  ),
                ],
              ),
            ),
          );
        }

        if (activeSlots.isEmpty) {
          return _PadAudioHapticsCard(
            vm: vm,
            slot: null,
            profile: vm.currentProfile,
            caps: vm.selectedCapabilities,
            topo: topo,
          );
        }

        final slot = activeSlots[index - 1];
        return _PadAudioHapticsCard(
          vm: vm,
          slot: slot,
          profile: vm.profileForSlot(slot),
          caps: slot.capabilities,
          topo: topo,
        );
      },
    );
  }
}

class _PadAudioHapticsCard extends StatelessWidget {
  const _PadAudioHapticsCard({
    required this.vm,
    required this.slot,
    required this.profile,
    required this.caps,
    required this.topo,
  });

  final StudioViewModel vm;
  final ControllerSlotSnapshot? slot;
  final ControllerProfileModel profile;
  final CapabilityMatrix caps;
  final AudioTopology topo;

  @override
  Widget build(BuildContext context) {
    final s = slot;
    final audio = profile.audio;
    final haptics = profile.hapticsDsp;
    final isDs5 = s?.model.isDualSense ?? true;
    final isDs4 = s?.model.isDs4 ?? false;
    final isUsb =
        (s?.transport ?? ControllerTransport.bluetooth) ==
        ControllerTransport.usb;
    final audioErr = s?.audioErrorCode ?? AudioErrorCode.ok;
    final streamLive = s?.audioStreamingLive ?? false;
    final audioOutputLive =
        streamLive &&
        ((s?.activeAudioDest ?? 0) != 0 && (!isUsb || audio.usbWasapiMirror));
    final hapticsOnlyLive = streamLive && !audioOutputLive;
    final allOff =
        (!caps.hasAnyAudio || audio.route == 'Off') &&
        haptics.mixPolicy == 'Off';
    final statusLabel = audioOutputLive
        ? 'Streaming Live'
        : hapticsOnlyLive
        ? 'Haptics Live'
        : allOff
        ? (caps.hasAnyAudio ? 'Audio Off' : 'Haptics Off')
        : 'Ready';
    final statusColor = (audioOutputLive || hapticsOnlyLive)
        ? StudioColors.emerald
        : StudioColors.textSecondary;
    final slotPid = s != null
        ? vm.sessionTargetPidForSlot(s.slotIndex)
        : vm.sessionTargetPid;
    final isSelected = s != null && s.slotIndex == vm.selectedSlotIndex;

    final headerTitle = s != null
        ? '${s.padLabel} • ${s.model.label}'
        : 'Controller Audio Output (Offline Preview)';
    final headerSubtitle = s != null
        ? '${s.transport.label} • Bus: ${vm.isSlotXInputBusFull(s) ? 'XInput Full' : s.outputBusBadge} • Profile: ${profile.name}'
        : 'Preview & pre-configure wireless audio and bass haptics before connecting a controller.';

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: s != null ? (_) => vm.selectSlot(s.slotIndex) : null,
      child: StudioCard(
        title: headerTitle,
        subtitle: headerSubtitle,
        accentBorder:
            isSelected ? StudioColors.cyan.withValues(alpha: 0.45) : null,
        trailing: StatusBadge(label: statusLabel, color: statusColor),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final sideBySide = constraints.maxWidth >= 820;
            final leftVisualPane = Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                SizedBox(
                  height: sideBySide ? 195 : 155,
                  child: InteractiveControllerHero(
                    telemetry: vm.telemetry,
                    slotIndex: s?.slotIndex ?? vm.selectedSlotIndex,
                    ledSettings: profile.leds,
                    selectedRegion: ControllerHeroRegion.buttons,
                    compact: true,
                  ),
                ),
                const SizedBox(height: 12),
                _LiveAudioSpectrumBar(
                  telemetry: vm.telemetry,
                  slotIndex: s?.slotIndex ?? vm.selectedSlotIndex,
                ),
                if (caps.hasAnyAudio) ...[
                  const SizedBox(height: 12),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      FilledButton.icon(
                        onPressed: s == null
                            ? null
                            : () => vm.playTestChirp(
                                hapticsAlso: false,
                                targetSlot: s,
                              ),
                        icon: const Icon(Icons.volume_up_rounded, size: 16),
                        label: const Text('Test Speaker Tone'),
                      ),
                      if (isDs5)
                        OutlinedButton.icon(
                          onPressed: s == null
                              ? null
                              : () => vm.playTestChirp(
                                  hapticsAlso: true,
                                  targetSlot: s,
                                ),
                          icon: const Icon(Icons.vibration_rounded, size: 16),
                          label: const Text('Test Tone + Haptics'),
                        ),
                    ],
                  ),
                ],
              ],
            );

            final rightTwoCol = sideBySide
                ? (constraints.maxWidth * 0.62) >= 480
                : constraints.maxWidth >= 520;
            final rightControlsPane = Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (audioErr != AudioErrorCode.ok) ...[
                  _buildAudioErrorBanner(context, audioErr, s),
                  const SizedBox(height: 14),
                ],

                // 1. Controller Audio Output
                if (caps.hasAnyAudio) ...[
                  _sectionHeading(
                    context,
                    'Controller Audio Output',
                    isUsb
                        ? 'Hardware speaker/headset volumes, USB split routing, or optional Windows audio mirror.'
                        : 'Low-latency wireless audio to controller speaker or 3.5 mm headset jack.',
                  ),
                  const SizedBox(height: 10),
                  StudioSegmented<String>(
                    value: !caps.usbSplitAudio.isSupported &&
                            audio.route == 'UsbSplitBoth'
                        ? 'AutoFollowJack'
                        : audio.route,
                    options: [
                      const ('Off', 'Off'),
                      const ('AutoFollowJack', 'Auto (Jack)'),
                      const ('ForceSpeaker', 'Speaker'),
                      const ('ForceHeadsetJack', '3.5mm Jack'),
                      if (caps.usbSplitAudio.isSupported)
                        const ('UsbSplitBoth', 'USB Split'),
                    ],
                    onChanged: (r) => vm.editAudioSettings(
                      (a) => a.copyWith(route: r),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                  const SizedBox(height: 14),
                  _responsivePair(
                    twoCol: rightTwoCol,
                    left: StudioSlider(
                      label: 'Controller Speaker Volume',
                      valueText: '${audio.speakerVolumePct}%',
                      value: audio.speakerVolumePct.toDouble(),
                      min: 0,
                      max: 100,
                      divisions: 100,
                      onChanged: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(speakerVolumePct: v.round()),
                        flushNow: false,
                        targetSlot: s,
                      ),
                      onChangeEnd: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(speakerVolumePct: v.round()),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                    right: StudioSlider(
                      label: '3.5mm Headset Volume',
                      valueText: '${audio.headphoneVolumePct}%',
                      value: audio.headphoneVolumePct.toDouble(),
                      min: 0,
                      max: 100,
                      divisions: 100,
                      onChanged: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(headphoneVolumePct: v.round()),
                        flushNow: false,
                        targetSlot: s,
                      ),
                      onChangeEnd: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(headphoneVolumePct: v.round()),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                  ),
                  if (isDs5)
                    _responsivePair(
                      twoCol: rightTwoCol,
                      left: StudioSlider(
                        label: 'Speaker Clarity Boost',
                        valueText: 'Level ${audio.speakerPreamp} / 7',
                        value: audio.speakerPreamp.toDouble(),
                        min: 0,
                        max: 7,
                        divisions: 7,
                        onChanged: (v) => vm.editAudioSettings(
                          (a) => a.copyWith(speakerPreamp: v.round()),
                          flushNow: false,
                          targetSlot: s,
                        ),
                        onChangeEnd: (v) => vm.editAudioSettings(
                          (a) => a.copyWith(speakerPreamp: v.round()),
                          flushNow: true,
                          targetSlot: s,
                        ),
                      ),
                      right: StudioSlider(
                        label: 'Hardware Mic Preamp Gain',
                        valueText: '${audio.micVolumePct}%',
                        value: audio.micVolumePct.toDouble(),
                        min: 0,
                        max: 100,
                        divisions: 100,
                        onChanged: (v) => vm.editAudioSettings(
                          (a) => a.copyWith(micVolumePct: v.round()),
                          flushNow: false,
                          targetSlot: s,
                        ),
                        onChangeEnd: (v) => vm.editAudioSettings(
                          (a) => a.copyWith(micVolumePct: v.round()),
                          flushNow: true,
                          targetSlot: s,
                        ),
                      ),
                    )
                  else if (isDs4)
                    StudioSlider(
                      label: '3.5mm Headphone Stereo Balance',
                      valueText: audio.headphoneBalance == 0
                          ? 'Center'
                          : audio.headphoneBalance < 0
                          ? '${audio.headphoneBalance.abs()}% Left'
                          : '${audio.headphoneBalance}% Right',
                      value: audio.headphoneBalance.toDouble(),
                      min: -100,
                      max: 100,
                      divisions: 40,
                      onChanged: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(headphoneBalance: v.round()),
                        flushNow: false,
                        targetSlot: s,
                      ),
                      onChangeEnd: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(headphoneBalance: v.round()),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                  if (caps.usbAudioRouting.isSupported) ...[
                    const Divider(height: 18),
                    SwitchListTile(
                      contentPadding: EdgeInsets.zero,
                      title: const Text('Mirror Windows Audio to USB Controller'),
                      subtitle: const Text(
                        'Off by default so native USB game audio stays untouched. Enable only to mirror another app or device to this controller.',
                      ),
                      value: audio.usbWasapiMirror,
                      onChanged: (v) => vm.editAudioSettings(
                        (a) => a.copyWith(usbWasapiMirror: v),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                  ],
                  const Divider(height: 22),
                ],

                // 2. Per-Pad Windows Audio Source Routing
                _sectionHeading(
                  context,
                  'Windows Audio Source',
                  'Pick a specific running app or Windows output device dedicated to this controller.',
                ),
                const SizedBox(height: 10),
                _responsivePair(
                  twoCol: rightTwoCol,
                  left: topo.processLoopbackSupported
                      ? StudioDropdown<int>(
                          label: 'Target App (Per-App Capture)',
                          value: slotPid,
                          items: [
                            const DropdownMenuItem(
                              value: 0,
                              child: Text('All System Audio (Use Device)'),
                            ),
                            for (final sess in topo.sessions)
                              DropdownMenuItem(
                                value: sess.pid,
                                child: Text(
                                  '${sess.exeName}${sess.isActive ? ' (Playing)' : ''}',
                                  overflow: TextOverflow.ellipsis,
                                ),
                              ),
                          ],
                          onChanged: (pid) {
                            if (pid == null) return;
                            if (s != null) {
                              vm.setSessionTargetPidForSlot(s, pid);
                            } else {
                              vm.setSessionTargetPid(pid);
                            }
                          },
                        )
                      : null,
                  right: StudioDropdown<String>(
                    label: 'Windows Output Device',
                    value: audio.sourceEndpointId ?? '',
                    enabled: slotPid == 0,
                    items: [
                      const DropdownMenuItem(
                        value: '',
                        child: Text('Default Windows Speakers'),
                      ),
                      for (final ep in topo.endpoints)
                        DropdownMenuItem(
                          value: ep.id,
                          child: Text(
                            ep.sinkTag.isNotEmpty
                                ? '${ep.name} [${ep.sinkTag}]'
                                : ep.name,
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                    ],
                    onChanged: (id) {
                      if (id == null || id.isEmpty) {
                        vm.editAudioSettings(
                          (a) => a.copyWith(clearSourceEndpoint: true),
                          flushNow: true,
                          targetSlot: s,
                        );
                      } else {
                        vm.editAudioSettings(
                          (a) => a.copyWith(sourceEndpointId: id),
                          flushNow: true,
                          targetSlot: s,
                        );
                      }
                    },
                  ),
                ),
                const Divider(height: 22),

                // 3. Hardware-Calibrated Tactile Engine
                _sectionHeading(
                  context,
                  caps.btVoiceCoilHaptics.isSupported
                      ? 'Audio-to-Haptics (Voice-Coil Bass Feel)'
                      : isDs5 && isUsb
                      ? 'USB Mirror Audio-to-Haptics (4-Channel Voice-Coil)'
                      : isDs4
                      ? 'DS4 Audio-to-Rumble (Bass Feel)'
                      : 'Xbox Audio-to-Rumble (Bass Feel)',
                  isDs5 && isUsb && !audio.usbWasapiMirror
                      ? 'Native 4-channel USB game haptics pass through directly. Enable USB Mirror above to synthesize bass haptics from other apps.'
                      : caps.ermBassRumble.isSupported
                      ? 'Dual-band rumble motor feel: deep sub-bass drives the heavy left weight while kicks and impacts pulse the fast right motor with responsive kick-start and smooth decay.'
                      : 'Converts explosions, footsteps, and music bass into phase-aligned 48 kHz voice-coil feedback.',
                ),
                const SizedBox(height: 10),
                StudioSegmented<String>(
                  value: haptics.mixPolicy,
                  options: const [
                    ('Off', 'Off'),
                    ('MixPreserveNative', 'Mix with Game'),
                    ('ReplaceWithBassDsp', 'Bass Feel Only'),
                  ],
                  onChanged: (m) => vm.editHapticsSettings(
                    (h) => h.copyWith(mixPolicy: m),
                    flushNow: true,
                    targetSlot: s,
                  ),
                ),
                if (haptics.mixPolicy != 'Off') ...[
                  const SizedBox(height: 12),
                  _responsivePair(
                    twoCol: rightTwoCol,
                    left: StudioSlider(
                      label: 'Sub-Bass Strength',
                      valueText: '${(haptics.subBassGain * 100).round()}%',
                      value: haptics.subBassGain,
                      min: 0.0,
                      max: 2.0,
                      divisions: 40,
                      onChanged: (v) => vm.editHapticsSettings(
                        (h) => h.copyWith(subBassGain: v),
                        flushNow: false,
                        targetSlot: s,
                      ),
                      onChangeEnd: (v) => vm.editHapticsSettings(
                        (h) => h.copyWith(subBassGain: v),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                    right: StudioSlider(
                      label: 'Kick & Impact Punch',
                      valueText: '${(haptics.kickGain * 100).round()}%',
                      value: haptics.kickGain,
                      min: 0.0,
                      max: 2.0,
                      divisions: 40,
                      onChanged: (v) => vm.editHapticsSettings(
                        (h) => h.copyWith(kickGain: v),
                        flushNow: false,
                        targetSlot: s,
                      ),
                      onChangeEnd: (v) => vm.editHapticsSettings(
                        (h) => h.copyWith(kickGain: v),
                        flushNow: true,
                        targetSlot: s,
                      ),
                    ),
                  ),
                  StudioSlider(
                    label: 'Overall Intensity Ceiling',
                    valueText: '${(haptics.intensityCeiling * 100).round()}%',
                    value: haptics.intensityCeiling,
                    min: 0.0,
                    max: 1.0,
                    divisions: 20,
                    onChanged: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(intensityCeiling: v),
                      flushNow: false,
                      targetSlot: s,
                    ),
                    onChangeEnd: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(intensityCeiling: v),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                ],
                const SizedBox(height: 10),
                if (isDs5) ...[
                  StudioSlider(
                    label: 'Hardware Haptics / Rumble Motor Power',
                    valueText:
                        '${((8 - haptics.ds5HapticPowerReduction) * 12.5).toStringAsFixed(1)}%',
                    value: (7 - haptics.ds5HapticPowerReduction).toDouble(),
                    min: 0,
                    max: 7,
                    divisions: 7,
                    onChanged: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(
                        ds5HapticPowerReduction: (7 - v.round()).clamp(0, 7),
                      ),
                      flushNow: false,
                      targetSlot: s,
                    ),
                    onChangeEnd: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(
                        ds5HapticPowerReduction: (7 - v.round()).clamp(0, 7),
                      ),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                  const SizedBox(height: 8),
                  Text(
                    'DualSense Rumble Feel',
                    style: Theme.of(context).textTheme.labelMedium,
                  ),
                  const SizedBox(height: 6),
                  StudioSegmented<bool>(
                    value: haptics.ds5ImprovedRumble,
                    options: const [
                      (true, 'HD Refined'),
                      (false, 'Classic Heavy'),
                    ],
                    onChanged: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(ds5ImprovedRumble: v),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('Hardware Voice-Coil Low-Pass Filter'),
                    subtitle: const Text(
                      'Engages Sony’s on-chip actuator filter to soften sharp high-frequency buzz.',
                    ),
                    value: haptics.ds5HapticLpf,
                    onChanged: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(ds5HapticLpf: v),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                ] else ...[
                  StudioSlider(
                    label: 'Master Rumble Strength',
                    valueText: '${haptics.rumbleStrengthPct}%',
                    value: haptics.rumbleStrengthPct.toDouble(),
                    min: 0,
                    max: 100,
                    divisions: 20,
                    onChanged: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(rumbleStrengthPct: v.round()),
                      flushNow: false,
                      targetSlot: s,
                    ),
                    onChangeEnd: (v) => vm.editHapticsSettings(
                      (h) => h.copyWith(rumbleStrengthPct: v.round()),
                      flushNow: true,
                      targetSlot: s,
                    ),
                  ),
                ],

                // 4. DualSense Hardware Mute Button Behavior
                if (caps.hardwareMuteButton.isSupported) ...[
                  const Divider(height: 20),
                  StudioDropdown<String>(
                    label: 'DualSense Mute Button Action',
                    value: audio.muteBehavior,
                    items: const [
                      DropdownMenuItem(
                        value: 'Ps5DefaultShortLong',
                        child: Text(
                          'PS5 Style - Tap to mute mic, hold 1s to mute all audio',
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      DropdownMenuItem(
                        value: 'SyncWindowsDefaultMic',
                        child: Text(
                          'Sync Windows Microphone Mute (Discord / Game Chat)',
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      DropdownMenuItem(
                        value: 'ToggleAudioDestination',
                        child: Text(
                          'Switch between Speaker and 3.5mm Headset',
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ],
                    onChanged: (v) {
                      if (v != null) {
                        vm.editAudioSettings(
                          (a) => a.copyWith(muteBehavior: v),
                          flushNow: true,
                          targetSlot: s,
                        );
                      }
                    },
                  ),
                ],

                // 5. Collapsed Per-Pad Advanced Bluetooth Audio & DSP Tuning
                if (caps.hasAnyAudio && !isUsb) ...[
                  const SizedBox(height: 14),
                  AdvancedDisclosureCard(
                    title: 'Advanced Audio & DSP Tuning',
                    subtitle:
                        'Bluetooth stream cadence, phase alignment delay, harmonic fold-up, and power timeout.',
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (isDs5) ...[
                          StudioDropdown<String>(
                            label: 'DualSense Bluetooth Audio Timing',
                            value: audio.ds5Cadence,
                            items: const [
                              DropdownMenuItem(
                                value: 'Cadence10667Us',
                                child: Text(
                                  '10.667 ms Studio-Locked (Verified 100% Continuous)',
                                ),
                              ),
                              DropdownMenuItem(
                                value: 'Bresenham15Of16',
                                child: Text('10.000 ms Bresenham 15:16'),
                              ),
                              DropdownMenuItem(
                                value: 'Lockstep3200Hz',
                                child: Text('10.000 ms Lockstep 3200 Hz'),
                              ),
                            ],
                            onChanged: (v) {
                              if (v != null) {
                                vm.editAudioSettings(
                                  (a) => a.copyWith(ds5Cadence: v),
                                  flushNow: true,
                                  targetSlot: s,
                                );
                              }
                            },
                          ),
                          const SizedBox(height: 12),
                          StudioSlider(
                            label: 'Haptic Phase Alignment Delay',
                            valueText:
                                '${haptics.phaseDelayMs.toStringAsFixed(1)} ms',
                            value: haptics.phaseDelayMs,
                            min: 0.0,
                            max: 40.0,
                            divisions: 80,
                            onChanged: (v) => vm.editHapticsSettings(
                              (h) => h.copyWith(phaseDelayMs: v),
                              flushNow: false,
                              targetSlot: s,
                            ),
                            onChangeEnd: (v) => vm.editHapticsSettings(
                              (h) => h.copyWith(phaseDelayMs: v),
                              flushNow: true,
                              targetSlot: s,
                            ),
                          ),
                          StudioSlider(
                            label: 'Voice-Coil Harmonic Fold-Up',
                            valueText: '${(haptics.harmonicFold * 100).round()}%',
                            value: haptics.harmonicFold,
                            min: 0.0,
                            max: 1.0,
                            divisions: 20,
                            onChanged: (v) => vm.editHapticsSettings(
                              (h) => h.copyWith(harmonicFold: v),
                              flushNow: false,
                              targetSlot: s,
                            ),
                            onChangeEnd: (v) => vm.editHapticsSettings(
                              (h) => h.copyWith(harmonicFold: v),
                              flushNow: true,
                              targetSlot: s,
                            ),
                          ),
                          SwitchListTile(
                            contentPadding: EdgeInsets.zero,
                            title: const Text('High-Pass TPDF Haptic Dithering'),
                            value: haptics.enableTpdfDither,
                            onChanged: (v) => vm.editHapticsSettings(
                              (h) => h.copyWith(enableTpdfDither: v),
                              flushNow: true,
                              targetSlot: s,
                            ),
                          ),
                        ] else if (isDs4) ...[
                          StudioSlider(
                            label: 'DS4 Bluetooth Poll Floor',
                            valueText: '${audio.ds4AudioPollMs} ms',
                            value: audio.ds4AudioPollMs.toDouble(),
                            min: 4,
                            max: 16,
                            divisions: 12,
                            onChanged: (v) => vm.editAudioSettings(
                              (a) => a.copyWith(ds4AudioPollMs: v.round()),
                              flushNow: false,
                              targetSlot: s,
                            ),
                            onChangeEnd: (v) => vm.editAudioSettings(
                              (a) => a.copyWith(ds4AudioPollMs: v.round()),
                              flushNow: true,
                              targetSlot: s,
                            ),
                          ),
                          StudioSlider(
                            label: 'DS4 Idle Silence Auto-Sleep',
                            valueText: audio.ds4IdleDisarmSecs == 0
                                ? 'Never'
                                : '${audio.ds4IdleDisarmSecs}s',
                            value: audio.ds4IdleDisarmSecs.toDouble(),
                            min: 0,
                            max: 120,
                            divisions: 24,
                            onChanged: (v) => vm.editAudioSettings(
                              (a) => a.copyWith(ds4IdleDisarmSecs: v.round()),
                              flushNow: false,
                              targetSlot: s,
                            ),
                            onChangeEnd: (v) => vm.editAudioSettings(
                              (a) => a.copyWith(ds4IdleDisarmSecs: v.round()),
                              flushNow: true,
                              targetSlot: s,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ],
              ],
            );

            if (!sideBySide) {
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  leftVisualPane,
                  const SizedBox(height: 16),
                  rightControlsPane,
                ],
              );
            }

            return Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(flex: 36, child: leftVisualPane),
                const SizedBox(width: 20),
                Expanded(flex: 64, child: rightControlsPane),
              ],
            );
          },
        ),
      ),
    );
  }

  Widget _sectionHeading(BuildContext context, String title, String subtitle) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(title, style: Theme.of(context).textTheme.titleSmall),
        const SizedBox(height: 2),
        Text(subtitle, style: Theme.of(context).textTheme.bodySmall),
      ],
    );
  }

  Widget _responsivePair({
    required bool twoCol,
    Widget? left,
    required Widget right,
  }) {
    if (left == null) return right;
    if (!twoCol) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [left, const SizedBox(height: 10), right],
      );
    }
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Expanded(child: left),
        const SizedBox(width: 16),
        Expanded(child: right),
      ],
    );
  }

  Widget _buildAudioErrorBanner(
    BuildContext context,
    AudioErrorCode err,
    ControllerSlotSnapshot? targetSlot,
  ) {
    final message = switch (err) {
      AudioErrorCode.feedbackLoopBlocked =>
        'Audio mirror paused to prevent feedback loop: Windows default playback is already routed to an active USB controller. Pick a different output device or specific app.',
      AudioErrorCode.targetPidExited =>
        'The captured app has closed. Reset to All System Audio or pick a newly running app.',
      AudioErrorCode.endpointLost =>
        'Selected Windows audio endpoint disconnected. Waiting for reconnect or pick another output device.',
      AudioErrorCode.hidWriteError =>
        'Wireless audio frames experienced Bluetooth radio congestion. Move closer to the Bluetooth adapter, switch one pad to USB, or check 2.4 GHz interference.',
      AudioErrorCode.initFailed =>
        'Could not initialize Windows audio capture on the selected source.',
      AudioErrorCode.btRadioBudgetFull =>
        'Bluetooth audio stream limit reached (8/8 slots active). Switch one pad to Audio Off or connect via USB.',
      AudioErrorCode.xinputBusFull =>
        'Windows XInput bus is full (4/4 lanes occupied). Switch this controller to Virtual PlayStation 4 (DS1-DS8) or Native mode in Controls.',
      AudioErrorCode.ok => '',
    };

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
      decoration: BoxDecoration(
        color: StudioColors.amber.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: StudioColors.amber.withValues(alpha: 0.55)),
      ),
      child: Row(
        children: [
          const Icon(
            Icons.warning_amber_rounded,
            size: 18,
            color: StudioColors.amber,
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Text(
              message,
              style: const TextStyle(
                fontSize: 12.5,
                color: StudioColors.textPrimary,
              ),
            ),
          ),
          if (err == AudioErrorCode.targetPidExited) ...[
            const SizedBox(width: 10),
            OutlinedButton(
              onPressed: () {
                if (targetSlot != null) {
                  vm.setSessionTargetPidForSlot(targetSlot, 0);
                } else {
                  vm.setSessionTargetPid(0);
                }
                vm.refreshAudioTopology();
              },
              child: const Text('Reset to System Audio'),
            ),
          ],
        ],
      ),
    );
  }
}

class _LiveAudioSpectrumBar extends StatelessWidget {
  const _LiveAudioSpectrumBar({
    required this.telemetry,
    required this.slotIndex,
  });

  final TelemetryNotifier telemetry;
  final int slotIndex;

  @override
  Widget build(BuildContext context) {
    return ExcludeSemantics(
      child: RepaintBoundary(
        child: Container(
          height: 58,
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
          decoration: BoxDecoration(
            color: StudioColors.surfaceInput,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: StudioColors.borderSubtle),
          ),
          child: ListenableBuilder(
            listenable: telemetry,
            builder: (context, _) {
              final snap = telemetry.snapshot;
              final slot = (slotIndex >= 0 && slotIndex < snap.slots.length)
                  ? snap.slots[slotIndex]
                  : null;
              final bands = slot?.fftBands ?? const <double>[];
              return Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  for (var i = 0; i < 16; i++) ...[
                    Expanded(
                      child: FractionallySizedBox(
                        heightFactor: (i < bands.length ? bands[i] : 0.0).clamp(
                          0.08,
                          1.0,
                        ),
                        alignment: Alignment.bottomCenter,
                        child: Container(
                          decoration: BoxDecoration(
                            color: i < 4
                                ? StudioColors.indigo
                                : StudioColors.cyan,
                            borderRadius: BorderRadius.circular(3),
                          ),
                        ),
                      ),
                    ),
                    if (i < 15) const SizedBox(width: 4),
                  ],
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}
