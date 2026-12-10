import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/interactive_controller_hero.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// Vertical Scrollable Controller `1..N` Lighting Studio:
/// - Scroll directly from Controller 1 down to Controller N (`P1..P8`).
/// - Each RGB-capable PlayStation pad renders a side-by-side card matching the notebook sketch:
///   `[Live Lightbar Controller Preview on Left | Swatches + RGB Sliders + Indicators/Flash on Right]`.
/// - Physical Xbox pads show a clean, honest capability card in their natural `P1..PN` order.
class LightingView extends StatelessWidget {
  const LightingView({super.key, required this.vm});

  final StudioViewModel vm;

  static const _swatches = <(String, Color)>[
    ('PlayStation Cyan', Color(0xFF00B8FF)),
    ('Tactical Emerald', Color(0xFF00E676)),
    ('DualSense Indigo', Color(0xFF3B82F6)),
    ('Crimson Pulse', Color(0xFFEF4444)),
    ('Solar Amber', Color(0xFFF59E0B)),
    ('Ultraviolet', Color(0xFFA855F7)),
    ('Arctic White', Color(0xFFE2E8F0)),
    ('Stealth Off', Color(0xFF000000)),
  ];

  @override
  Widget build(BuildContext context) {
    final activeSlots = vm.activeSlots;
    final hasAnySony = activeSlots.any((s) => s.capabilities.hasAnyLighting);

    final itemCount = 1 + (activeSlots.isEmpty ? 1 : activeSlots.length);

    return ListView.separated(
      padding: const EdgeInsets.all(20),
      itemCount: itemCount,
      separatorBuilder: (_, _) => const SizedBox(height: 16),
      itemBuilder: (context, index) {
        if (index == 0) {
          return StudioCard(
            title: activeSlots.isEmpty
                ? 'Controller Lighting'
                : 'Controller Lighting (${activeSlots.length} Connected)',
            subtitle:
                'Scroll down to customize each connected controller independently, or auto-assign distinct player colors and LED dots.',
            trailing: hasAnySony
                ? FilledButton.icon(
                    onPressed: () => vm.autoAssignPlayerColorsAndDots(),
                    icon: const Icon(Icons.auto_fix_high_rounded, size: 15),
                    label: const Text('Auto-Assign Colors'),
                  )
                : null,
            child: const SizedBox.shrink(),
          );
        }

        if (activeSlots.isEmpty) {
          return _buildPadLightingCard(
            context,
            slot: null,
            profile: vm.currentProfile,
            caps: vm.selectedCapabilities,
          );
        }

        final slot = activeSlots[index - 1];
        return _buildPadLightingCard(
          context,
          slot: slot,
          profile: vm.profileForSlot(slot),
          caps: slot.capabilities,
        );
      },
    );
  }

  Widget _buildPadLightingCard(
    BuildContext context, {
    required ControllerSlotSnapshot? slot,
    required ControllerProfileModel profile,
    required CapabilityMatrix caps,
  }) {
    final connected = slot != null;
    final led = profile.leds;
    final xinputFull = connected && vm.isSlotXInputBusFull(slot);
    final busBadge = connected
        ? (xinputFull ? 'XInput Full' : slot.outputBusBadge)
        : 'Preview';
    final busColor = !connected
        ? StudioColors.textSecondary
        : xinputFull
        ? StudioColors.amber
        : (slot.model.isXbox || slot.virtualOutputConnected) &&
                busBadge.startsWith('X')
        ? StudioColors.emerald
        : slot.virtualOutputConnected && busBadge.startsWith('DS')
        ? StudioColors.cyan
        : StudioColors.textSecondary;

    if (!caps.hasAnyLighting) {
      return StudioCard(
        title: connected
            ? '${slot.padLabel} • ${slot.model.label}'
            : 'Controller Lighting Unavailable',
        subtitle: connected
            ? '${slot.transport.label} • Bus: $busBadge — Windows XInput does not expose programmable RGB lightbars on Xbox controllers.'
            : 'Connect a DualSense, DualSense Edge, or DualShock 4 controller to customize RGB lighting.',
        trailing: const StatusBadge(
          label: 'Hardware Unsupported',
          color: StudioColors.textSecondary,
        ),
        child: const SizedBox.shrink(),
      );
    }

    final isSelected = connected && slot.slotIndex == vm.selectedSlotIndex;

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: connected ? (_) => vm.selectSlot(slot.slotIndex) : null,
      child: StudioCard(
        title: connected
            ? '${slot.padLabel} • ${slot.model.label}'
            : 'Live Lightbar Preview (Offline)',
        subtitle: connected
            ? '${slot.transport.label} • Profile: ${profile.name}'
            : 'DualSense touchpad flank lightbars, 5 white player dots, and orange mute LED.',
        accentBorder:
            isSelected ? StudioColors.cyan.withValues(alpha: 0.45) : null,
        trailing: StatusBadge(label: busBadge, color: busColor),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final sideBySide = constraints.maxWidth >= 780;
            final previewPane = SizedBox(
              height: sideBySide ? 260 : 200,
              child: InteractiveControllerHero(
                telemetry: vm.telemetry,
                slotIndex: connected ? slot.slotIndex : vm.selectedSlotIndex,
                ledSettings: led,
                selectedRegion: ControllerHeroRegion.lighting,
                compact: true,
              ),
            );

            final controlsPane = Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    for (final (name, color) in _swatches)
                      InkWell(
                        borderRadius: BorderRadius.circular(10),
                        onTap: () => vm.editLeds(
                          (l) => l.copyWith(
                            r: (color.r * 255).round(),
                            g: (color.g * 255).round(),
                            b: (color.b * 255).round(),
                          ),
                          flushNow: true,
                          targetSlot: slot,
                        ),
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 7,
                          ),
                          decoration: BoxDecoration(
                            color: StudioColors.surfaceInput,
                            borderRadius: BorderRadius.circular(10),
                            border: Border.all(
                              color: led.r == (color.r * 255).round() &&
                                      led.g == (color.g * 255).round() &&
                                      led.b == (color.b * 255).round()
                                  ? StudioColors.cyan
                                  : StudioColors.border,
                            ),
                          ),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Container(
                                width: 13,
                                height: 13,
                                decoration: BoxDecoration(
                                  color: color,
                                  shape: BoxShape.circle,
                                  border: Border.all(
                                    color: StudioColors.border,
                                  ),
                                ),
                              ),
                              const SizedBox(width: 7),
                              Text(name, style: const TextStyle(fontSize: 12)),
                            ],
                          ),
                        ),
                      ),
                  ],
                ),
                const SizedBox(height: 14),
                StudioSlider(
                  label: 'Red',
                  valueText: '${led.r}',
                  value: led.r.toDouble(),
                  min: 0,
                  max: 255,
                  onChanged: (v) => vm.editLeds(
                    (l) => l.copyWith(r: v.round()),
                    flushNow: false,
                    targetSlot: slot,
                  ),
                  onChangeEnd: (v) => vm.editLeds(
                    (l) => l.copyWith(r: v.round()),
                    flushNow: true,
                    targetSlot: slot,
                  ),
                ),
                StudioSlider(
                  label: 'Green',
                  valueText: '${led.g}',
                  value: led.g.toDouble(),
                  min: 0,
                  max: 255,
                  onChanged: (v) => vm.editLeds(
                    (l) => l.copyWith(g: v.round()),
                    flushNow: false,
                    targetSlot: slot,
                  ),
                  onChangeEnd: (v) => vm.editLeds(
                    (l) => l.copyWith(g: v.round()),
                    flushNow: true,
                    targetSlot: slot,
                  ),
                ),
                StudioSlider(
                  label: 'Blue',
                  valueText: '${led.b}',
                  value: led.b.toDouble(),
                  min: 0,
                  max: 255,
                  onChanged: (v) => vm.editLeds(
                    (l) => l.copyWith(b: v.round()),
                    flushNow: false,
                    targetSlot: slot,
                  ),
                  onChangeEnd: (v) => vm.editLeds(
                    (l) => l.copyWith(b: v.round()),
                    flushNow: true,
                    targetSlot: slot,
                  ),
                ),

                const Divider(height: 22),
                Text(
                  'Lightbar Effect Mode',
                  style: Theme.of(context).textTheme.labelMedium,
                ),
                const SizedBox(height: 4),
                Text(
                  LightbarEffect.fromRustTag(led.effect).description,
                  style: Theme.of(context).textTheme.labelSmall,
                ),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    for (final fx in LightbarEffect.values)
                      ChoiceChip(
                        selected: led.effect == fx.rustTag,
                        showCheckmark: false,
                        label: Text(fx.label),
                        selectedColor: StudioColors.cyan.withValues(alpha: 0.2),
                        backgroundColor: StudioColors.surfaceInput,
                        side: BorderSide(
                          color: led.effect == fx.rustTag
                              ? StudioColors.cyan
                              : StudioColors.border,
                        ),
                        onSelected: (_) {
                          vm.editLeds(
                            (l) => l.copyWith(
                              effect: fx.rustTag,
                              ds4FlashOn:
                                  fx == LightbarEffect.flash &&
                                      l.ds4FlashOn == 0 &&
                                      l.ds4FlashOff == 0
                                  ? 40
                                  : l.ds4FlashOn,
                              ds4FlashOff:
                                  fx == LightbarEffect.flash &&
                                      l.ds4FlashOn == 0 &&
                                      l.ds4FlashOff == 0
                                  ? 40
                                  : l.ds4FlashOff,
                            ),
                            flushNow: true,
                            targetSlot: slot,
                          );
                        },
                      ),
                  ],
                ),
                if (led.effect == 'Flash') ...[
                  const SizedBox(height: 12),
                  StudioSlider(
                    label: 'Flash On Duration',
                    valueText: '${led.ds4FlashOn * 10} ms',
                    value: led.ds4FlashOn.toDouble(),
                    min: 0,
                    max: 255,
                    onChanged: (v) => vm.editLeds(
                      (l) => l.copyWith(ds4FlashOn: v.round()),
                      flushNow: false,
                      targetSlot: slot,
                    ),
                    onChangeEnd: (v) => vm.editLeds(
                      (l) => l.copyWith(ds4FlashOn: v.round()),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                  StudioSlider(
                    label: 'Flash Off Duration',
                    valueText: '${led.ds4FlashOff * 10} ms',
                    value: led.ds4FlashOff.toDouble(),
                    min: 0,
                    max: 255,
                    onChanged: (v) => vm.editLeds(
                      (l) => l.copyWith(ds4FlashOff: v.round()),
                      flushNow: false,
                      targetSlot: slot,
                    ),
                    onChangeEnd: (v) => vm.editLeds(
                      (l) => l.copyWith(ds4FlashOff: v.round()),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                ] else if (led.effect == 'Breathe' ||
                    led.effect == 'Rainbow') ...[
                  const SizedBox(height: 12),
                  StudioSlider(
                    label: 'Effect Speed',
                    valueText: '${led.effectSpeed} / 10',
                    value: led.effectSpeed.toDouble(),
                    min: 1,
                    max: 10,
                    divisions: 9,
                    onChanged: (v) => vm.editLeds(
                      (l) => l.copyWith(effectSpeed: v.round()),
                      flushNow: false,
                      targetSlot: slot,
                    ),
                    onChangeEnd: (v) => vm.editLeds(
                      (l) => l.copyWith(effectSpeed: v.round()),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                ],
                const SizedBox(height: 8),
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('Allow Game Lightbar Passthrough'),
                  subtitle: const Text(
                    'Lets games in Virtual PlayStation 4 mode drive your controller lightbar live (police sirens, health, cues).',
                  ),
                  value: led.allowGameLightbar,
                  onChanged: (v) => vm.editLeds(
                    (l) => l.copyWith(allowGameLightbar: v),
                    flushNow: true,
                    targetSlot: slot,
                  ),
                ),

                if (caps.playerLeds5Dot.isSupported) ...[
                  const Divider(height: 22),
                  Text(
                    'Lightbar Brightness',
                    style: Theme.of(context).textTheme.labelMedium,
                  ),
                  const SizedBox(height: 8),
                  StudioSegmented<String>(
                    value: led.brightness,
                    options: const [
                      ('Low', 'Low'),
                      ('Medium', 'Medium'),
                      ('High', 'High'),
                    ],
                    onChanged: (b) => vm.editLeds(
                      (l) => l.copyWith(brightness: b),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                  const SizedBox(height: 14),
                  Text(
                    'Player Indicator Dots (5 White LEDs)',
                    style: Theme.of(context).textTheme.labelMedium,
                  ),
                  const SizedBox(height: 8),
                  Row(
                    children: [
                      for (var i = 0; i < 5; i++) ...[
                        Expanded(
                          child: FilterChip(
                            selected: (led.playerLedMask & (1 << i)) != 0,
                            showCheckmark: false,
                            label: Center(child: Text('${i + 1}')),
                            selectedColor: StudioColors.cyan.withValues(
                              alpha: 0.2,
                            ),
                            backgroundColor: StudioColors.surfaceInput,
                            side: BorderSide(
                              color: (led.playerLedMask & (1 << i)) != 0
                                  ? StudioColors.cyan
                                  : StudioColors.border,
                            ),
                            onSelected: (on) {
                              vm.editLeds(
                                (l) => l.copyWith(
                                  playerLedMask: on
                                      ? (l.playerLedMask | (1 << i))
                                      : (l.playerLedMask & ~(1 << i)),
                                ),
                                flushNow: true,
                                targetSlot: slot,
                              );
                            },
                          ),
                        ),
                        if (i < 4) const SizedBox(width: 6),
                      ],
                    ],
                  ),
                  const SizedBox(height: 6),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('Instant Player LED Snap'),
                    subtitle: const Text(
                      'Switch the 5 white player dots instantaneously instead of Sony’s smooth fade.',
                    ),
                    value: led.instantPlayerLedSnap,
                    onChanged: (snap) => vm.editLeds(
                      (l) => l.copyWith(
                        playerLedMask: snap
                            ? (l.playerLedMask | 0x20)
                            : (l.playerLedMask & ~0x20),
                      ),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                  const SizedBox(height: 10),
                  Text(
                    'Orange Mute Button LED',
                    style: Theme.of(context).textTheme.labelMedium,
                  ),
                  const SizedBox(height: 8),
                  StudioSegmented<String>(
                    value: led.muteLed,
                    options: const [
                      ('Off', 'Off'),
                      ('Solid', 'Solid'),
                      ('Breathing', 'Breathing'),
                    ],
                    onChanged: (m) => vm.editLeds(
                      (l) => l.copyWith(muteLed: m),
                      flushNow: true,
                      targetSlot: slot,
                    ),
                  ),
                ],
              ],
            );

            if (!sideBySide) {
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  previewPane,
                  const SizedBox(height: 16),
                  controlsPane,
                ],
              );
            }

            return Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(flex: 42, child: previewPane),
                const SizedBox(width: 20),
                Expanded(flex: 58, child: controlsPane),
              ],
            );
          },
        ),
      ),
    );
  }
}
