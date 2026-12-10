import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/interactive_controller_hero.dart';
import 'package:pulsepad_studio/ui/widgets/stick_curve_visualizer.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// Vertical Scrollable Controller `1..N` Controls Studio:
/// - Every connected controller (`P1..P8`) renders as its own full side-by-side card
///   (`[Interactive Controller Hero on Left | Controls & Output Inspector on Right]`).
/// - Scroll seamlessly from Controller 1 down to Controller N without switching top dropdowns.
/// - Each card keeps independent zone tab state and automatic per-pad profile isolation.
class ControlsStudioView extends StatefulWidget {
  const ControlsStudioView({super.key, required this.vm});

  final StudioViewModel vm;

  @override
  State<ControlsStudioView> createState() => _ControlsStudioViewState();
}

class _ControlsStudioViewState extends State<ControlsStudioView> {
  final Map<int, ControllerHeroRegion> _regionBySlot = {};
  final Map<int, bool> _editRightStickBySlot = {};
  final Map<int, RemappableInput> _newRemapSourceBySlot = {};

  ControllerHeroRegion _regionFor(int slotKey, bool hasTouchOrGyro) {
    var r = _regionBySlot[slotKey] ?? ControllerHeroRegion.buttons;
    if (r == ControllerHeroRegion.lighting) {
      r = ControllerHeroRegion.buttons;
    }
    if (!hasTouchOrGyro && r == ControllerHeroRegion.touchGyro) {
      r = ControllerHeroRegion.buttons;
    }
    return r;
  }

  List<RemappableInput> _availableRemapInputs(
    ControllerModel model,
    CapabilityMatrix caps,
  ) {
    final base = <RemappableInput>[
      RemappableInput.cross,
      RemappableInput.circle,
      RemappableInput.square,
      RemappableInput.triangle,
      RemappableInput.l1,
      RemappableInput.r1,
      RemappableInput.l2Digital,
      RemappableInput.r2Digital,
      RemappableInput.l3,
      RemappableInput.r3,
      RemappableInput.dpadUp,
      RemappableInput.dpadDown,
      RemappableInput.dpadLeft,
      RemappableInput.dpadRight,
      RemappableInput.createShare,
      RemappableInput.options,
      if (!model.isXbox) RemappableInput.psButton,
    ];
    if (caps.touchpad2Finger.isSupported) {
      base.addAll(const [
        RemappableInput.touchpadClick,
        RemappableInput.touchpadLeft,
        RemappableInput.touchpadRight,
      ]);
    }
    if (caps.hardwareMuteButton.isSupported) {
      base.add(RemappableInput.muteButton);
    }
    if (model == ControllerModel.dualSenseEdge) {
      base.addAll(const [
        RemappableInput.edgeFnL,
        RemappableInput.edgeFnR,
        RemappableInput.edgeBlp,
        RemappableInput.edgeBrp,
      ]);
    }
    return base;
  }

  void _editSlot(
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    ControllerProfileModel Function(ControllerProfileModel current) transform, {
    required bool flushNow,
  }) {
    if (slot != null) {
      vm.selectSlot(slot.slotIndex);
      vm.editSlotProfile(slot, transform, flushNow: flushNow);
    } else {
      vm.saveProfileEdits(transform(vm.currentProfile), flushNow: flushNow);
    }
  }

  @override
  Widget build(BuildContext context) {
    final vm = widget.vm;
    final activeSlots = vm.activeSlots;

    if (activeSlots.isEmpty) {
      return ListView(
        padding: const EdgeInsets.all(20),
        children: [
          _buildControllerCard(
            context,
            vm: vm,
            slot: null,
            profile: vm.currentProfile,
            caps: vm.selectedCapabilities,
          ),
        ],
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.all(20),
      itemCount: activeSlots.length,
      separatorBuilder: (_, _) => const SizedBox(height: 18),
      itemBuilder: (context, index) {
        final slot = activeSlots[index];
        return _buildControllerCard(
          context,
          vm: vm,
          slot: slot,
          profile: vm.profileForSlot(slot),
          caps: slot.capabilities,
        );
      },
    );
  }

  Widget _buildControllerCard(
    BuildContext context, {
    required StudioViewModel vm,
    required ControllerSlotSnapshot? slot,
    required ControllerProfileModel profile,
    required CapabilityMatrix caps,
  }) {
    final connected = slot != null;
    final slotKey = slot?.slotIndex ?? -1;
    final model = slot?.model ?? ControllerModel.dualSense;
    final hasTouchOrGyro =
        caps.touchpad2Finger.isSupported || caps.calibratedImu6Axis.isSupported;
    final region = _regionFor(slotKey, hasTouchOrGyro);
    final sharedCount =
        connected ? vm.activePadCountUsingProfile(profile.id) : 0;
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
    final isSelected = connected && slot.slotIndex == vm.selectedSlotIndex;

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: connected ? (_) => vm.selectSlot(slot.slotIndex) : null,
      child: Container(
        decoration: BoxDecoration(
          color: StudioColors.card,
          borderRadius: BorderRadius.circular(14),
          border: Border.all(
            color: isSelected
                ? StudioColors.cyan.withValues(alpha: 0.45)
                : StudioColors.border,
          ),
        ),
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // Full-width Controller Card Header (zero right-edge clipping!)
            Wrap(
              spacing: 10,
              runSpacing: 10,
              crossAxisAlignment: WrapCrossAlignment.center,
              alignment: WrapAlignment.spaceBetween,
              children: [
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    if (connected)
                      StatusBadge(label: slot.padLabel, color: StudioColors.cyan),
                    StatusBadge(
                      label: connected
                          ? '${slot.model.label} • ${slot.transport.label}'
                          : 'Waiting for Controller (Offline Preview)',
                      color: connected ? StudioColors.emerald : StudioColors.amber,
                    ),
                    StatusBadge(label: busBadge, color: busColor),
                    if (connected && slot.batteryPct > 0)
                      StatusBadge(
                        label:
                            '${slot.batteryPct}%${slot.isCharging ? ' Charging' : ''}',
                        color: slot.batteryPct <= 20
                            ? StudioColors.amber
                            : StudioColors.textSecondary,
                        icon: slot.isCharging
                            ? Icons.battery_charging_full_rounded
                            : Icons.battery_std_rounded,
                      ),
                    if (connected &&
                        (slot.jackFlags & JackFlags.headphonesPlugged) != 0)
                      const StatusBadge(
                        label: '3.5mm Headset',
                        color: StudioColors.cyan,
                        icon: Icons.headphones_rounded,
                      ),
                    if (connected &&
                        (slot.jackFlags & JackFlags.externalMicPlugged) != 0)
                      const StatusBadge(
                        label: 'Ext Mic',
                        color: StudioColors.indigo,
                        icon: Icons.mic_rounded,
                      ),
                    if (connected &&
                        caps.supportsVirtualXbox360.isSupported &&
                        vm.driverEnv.hidhide.installed &&
                        !vm.driverEnv.hidhide.busy)
                      Tooltip(
                        message:
                            'Hides the raw physical controller from games so only the virtual pad is visible (zero double-input). Automatically restores on exit.',
                        child: FilterChip(
                          selected: slot.hidhideCloaked,
                          showCheckmark: false,
                          avatar: Icon(
                            slot.hidhideCloaked
                                ? Icons.visibility_off_rounded
                                : Icons.visibility_rounded,
                            size: 16,
                            color: slot.hidhideCloaked
                                ? StudioColors.emerald
                                : StudioColors.textSecondary,
                          ),
                          label: Text(
                            slot.hidhideCloaked
                                ? 'Hidden from Games'
                                : 'Hide Physical Pad',
                            style: const TextStyle(fontSize: 12),
                          ),
                          selectedColor:
                              StudioColors.emerald.withValues(alpha: 0.16),
                          backgroundColor: StudioColors.surfaceInput,
                          side: BorderSide(
                            color: slot.hidhideCloaked
                                ? StudioColors.emerald.withValues(alpha: 0.55)
                                : StudioColors.border,
                          ),
                          onSelected: (v) =>
                              vm.toggleSlotHidHideCloak(v, targetSlot: slot),
                        ),
                      )
                    else if (connected &&
                        caps.supportsVirtualXbox360.isSupported &&
                        vm.driverEnv.hidhide.installed &&
                        vm.driverEnv.hidhide.busy)
                      const Tooltip(
                        message:
                            'HidHide is currently held by another app. Close it and refresh in Devices & System.',
                        child: StatusBadge(
                          label: 'HidHide Busy',
                          color: StudioColors.amber,
                        ),
                      ),
                  ],
                ),

                // Per-Controller Profile Picker + Shared Fork Button
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    SizedBox(
                      width: 196,
                      child: StudioDropdown<String>(
                        label: '',
                        value: profile.id,
                        items: [
                          for (final p in vm.profileStore.profiles)
                            DropdownMenuItem(
                              value: p.id,
                              child: Text(
                                p.name,
                                overflow: TextOverflow.ellipsis,
                              ),
                            ),
                        ],
                        onChanged: (id) {
                          if (id == null) return;
                          if (connected) {
                            vm.assignProfileToSlot(slot, id);
                          } else {
                            vm.applyProfile(id);
                          }
                        },
                      ),
                    ),
                    if (connected && sharedCount > 1)
                      Tooltip(
                        message:
                            'Currently shared by $sharedCount controllers (any edit also auto-creates an independent copy for ${slot.padLabel})',
                        child: OutlinedButton.icon(
                          style: OutlinedButton.styleFrom(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 10,
                              vertical: 9,
                            ),
                          ),
                          onPressed: () => vm.cloneProfileForSlot(slot),
                          icon: const Icon(Icons.call_split_rounded, size: 15),
                          label: const Text(
                            'Split Profile',
                            style: TextStyle(fontSize: 11.5),
                          ),
                        ),
                      ),
                  ],
                ),
              ],
            ),
            const Divider(height: 22, color: StudioColors.borderSubtle),

            // Notebook-Sketch Side-by-Side Layout: [Controller Hero Left | Settings Right]
            LayoutBuilder(
              builder: (context, constraints) {
                final sideBySide = constraints.maxWidth >= 820;
                final heroPane = Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    SizedBox(
                      height: sideBySide ? 320 : 260,
                      child: InteractiveControllerHero(
                        telemetry: vm.telemetry,
                        slotIndex: connected ? slot.slotIndex : vm.selectedSlotIndex,
                        ledSettings: profile.leds,
                        selectedRegion: region,
                        onSelectRegion: (r) {
                          if (connected) vm.selectSlot(slot.slotIndex);
                          if (r == ControllerHeroRegion.lighting) {
                            vm.selectNav(2);
                          } else {
                            setState(() => _regionBySlot[slotKey] = r);
                          }
                        },
                      ),
                    ),
                    const SizedBox(height: 12),
                    StudioSegmented<ControllerHeroRegion>(
                      value: region,
                      options: [
                        const (ControllerHeroRegion.buttons, 'Buttons & Output'),
                        const (ControllerHeroRegion.sticks, 'Thumbsticks'),
                        const (ControllerHeroRegion.triggers, 'Triggers'),
                        if (hasTouchOrGyro)
                          const (ControllerHeroRegion.touchGyro, 'Touch & Gyro'),
                      ],
                      onChanged: (r) {
                        if (connected) vm.selectSlot(slot.slotIndex);
                        setState(() => _regionBySlot[slotKey] = r);
                      },
                    ),
                  ],
                );

                final inspectorPane = _buildInspectorBody(
                  context,
                  vm: vm,
                  slot: slot,
                  slotKey: slotKey,
                  profile: profile,
                  model: model,
                  caps: caps,
                  region: region,
                );

                if (!sideBySide) {
                  return Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      heroPane,
                      const SizedBox(height: 16),
                      inspectorPane,
                    ],
                  );
                }

                return Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(flex: 46, child: heroPane),
                    const SizedBox(width: 18),
                    Expanded(flex: 54, child: inspectorPane),
                  ],
                );
              },
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildInspectorBody(
    BuildContext context, {
    required StudioViewModel vm,
    required ControllerSlotSnapshot? slot,
    required int slotKey,
    required ControllerProfileModel profile,
    required ControllerModel model,
    required CapabilityMatrix caps,
    required ControllerHeroRegion region,
  }) {
    return switch (region) {
      ControllerHeroRegion.buttons ||
      ControllerHeroRegion.lighting =>
        _buildButtonsAndOutputInspector(
          context,
          vm,
          slot,
          slotKey,
          profile,
          model,
          caps,
        ),
      ControllerHeroRegion.sticks => _buildSticksInspector(
        context,
        vm,
        slot,
        slotKey,
        profile,
        model,
        caps,
      ),
      ControllerHeroRegion.triggers => _buildTriggersInspector(
        context,
        vm,
        slot,
        profile,
        model,
        caps,
      ),
      ControllerHeroRegion.touchGyro => _buildTouchGyroInspector(
        context,
        vm,
        slot,
        profile,
        caps,
      ),
    };
  }

  Widget _buildButtonsAndOutputInspector(
    BuildContext context,
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    int slotKey,
    ControllerProfileModel profile,
    ControllerModel model,
    CapabilityMatrix caps,
  ) {
    final vgReady = vm.driverEnv.vigemInstalled;
    final remapChoices = _availableRemapInputs(model, caps);
    final chosenSource = _newRemapSourceBySlot[slotKey] ?? RemappableInput.cross;
    final safeRemapSource = remapChoices.contains(chosenSource)
        ? chosenSource
        : remapChoices.first;
    final xinputFull = vm.isSlotXInputBusFull(slot);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (caps.supportsVirtualXbox360.isSupported)
          StudioCard(
            title: 'Game Output Mode',
            subtitle:
                'Assign this controller to an XInput lane (X1-X4, max 4 on Windows), Virtual PS4 (DS1-DS8), or Native mode.',
            trailing: StatusBadge(
              label: !vgReady
                  ? 'ViGEmBus Missing'
                  : xinputFull
                  ? 'XInput Full (4/4)'
                  : (slot?.virtualOutputConnected ?? false)
                  ? '${slot!.outputBusBadge} Active'
                  : profile.virtualMode == VirtualControllerMode.nativeOnly
                  ? 'Native Mode'
                  : 'Ready',
              color: !vgReady || xinputFull
                  ? StudioColors.amber
                  : (slot?.virtualOutputConnected ?? false)
                  ? StudioColors.emerald
                  : StudioColors.cyan,
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                StudioSegmented<VirtualControllerMode>(
                  value: profile.virtualMode,
                  options: [
                    (
                      VirtualControllerMode.xbox360,
                      'Xbox 360 (${vm.snapshot.xinputBusUsedCount}/4)',
                    ),
                    const (VirtualControllerMode.dualShock4, 'PlayStation 4'),
                    const (VirtualControllerMode.nativeOnly, 'Native Only'),
                  ],
                  onChanged: (mode) =>
                      vm.setVirtualOutputMode(mode, targetSlot: slot),
                ),
                if (xinputFull) ...[
                  const SizedBox(height: 10),
                  Container(
                    padding: const EdgeInsets.all(10),
                    decoration: BoxDecoration(
                      color: StudioColors.amber.withValues(alpha: 0.12),
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: StudioColors.amber.withValues(alpha: 0.5),
                      ),
                    ),
                    child: const Text(
                      'All 4 Windows XInput lanes (X1-X4) are currently occupied by other controllers. Switch this pad to PlayStation 4 (DS1-DS8) or Native Only, or free one XInput pad.',
                      style: TextStyle(
                        fontSize: 12,
                        color: StudioColors.textPrimary,
                      ),
                    ),
                  ),
                ],
                const SizedBox(height: 8),
                Text(
                  profile.virtualMode.subtitle,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const SizedBox(height: 12),
                Row(
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'Game Vibration Feedback',
                            style: Theme.of(context).textTheme.bodyMedium,
                          ),
                          Text(
                            'Pass in-game rumble from Call of Duty & PC games back to your controller',
                            style: Theme.of(context).textTheme.labelSmall,
                          ),
                        ],
                      ),
                    ),
                    Switch(
                      value: profile.virtualRumblePassthrough,
                      onChanged: (v) => _editSlot(
                        vm,
                        slot,
                        (p) => p.copyWith(virtualRumblePassthrough: v),
                        flushNow: true,
                      ),
                    ),
                  ],
                ),
              ],
            ),
          )
        else
          StudioCard(
            title: 'Native Xbox XInput Mode',
            subtitle:
                'Physical Xbox controllers run natively in Windows games without virtual controller emulation.',
            trailing: const StatusBadge(
              label: 'Native XInput',
              color: StudioColors.emerald,
            ),
            child: Text(
              '1:1 desktop remaps, live diagnostics, stick circularity checks, and Audio-to-Rumble bass feedback all work directly with your ${model.shortLabel}.',
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ),
        const SizedBox(height: 12),
        StudioCard(
          title: '1:1 Button Remapping',
          subtitle: model.isXbox
              ? 'Bind any Xbox button to a desktop key, mouse click, or media action (strictly 1:1, zero macros).'
              : 'Bind any button to another gamepad button, single key, mouse click, or media action (strictly 1:1, zero macros).',
          trailing: StatusBadge(
            label: '${profile.remaps.length} Active',
            color: StudioColors.cyan,
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  Expanded(
                    child: StudioDropdown<RemappableInput>(
                      label: 'Physical Button',
                      value: safeRemapSource,
                      items: [
                        for (final b in remapChoices)
                          DropdownMenuItem(
                            value: b,
                            child: Text(b.labelForModel(model)),
                          ),
                      ],
                      onChanged: (v) {
                        if (v != null) {
                          setState(() => _newRemapSourceBySlot[slotKey] = v);
                        }
                      },
                    ),
                  ),
                  const SizedBox(width: 10),
                  Padding(
                    padding: const EdgeInsets.only(top: 22),
                    child: FilledButton.icon(
                      onPressed: () => _addOrUpdateRemap(
                        vm,
                        slot,
                        ButtonRemapEntry(
                          input: safeRemapSource,
                          actionKind: 'KeyboardVk',
                          vkCode: 0x7C,
                        ),
                      ),
                      icon: const Icon(Icons.add_rounded, size: 17),
                      label: const Text('Bind'),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              if (profile.remaps.isEmpty)
                Container(
                  padding: const EdgeInsets.all(14),
                  decoration: BoxDecoration(
                    color: StudioColors.surfaceInput,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: StudioColors.borderSubtle),
                  ),
                  child: Text(
                    'All buttons are currently on standard 1:1 defaults. Pick any button above to assign a custom binding.',
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                )
              else
                for (final entry in profile.remaps) ...[
                  _buildRemapRow(context, vm, slot, entry, model, caps),
                  const SizedBox(height: 8),
                ],
            ],
          ),
        ),
      ],
    );
  }

  Widget _buildRemapRow(
    BuildContext context,
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    ButtonRemapEntry entry,
    ControllerModel model,
    CapabilityMatrix caps,
  ) {
    final allowGamepadSwap = caps.supportsVirtualXbox360.isSupported;
    final presets = <(String, ButtonRemapEntry)>[
      (
        'Push-to-Talk (F13)',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'KeyboardVk',
          vkCode: 0x7C,
        ),
      ),
      (
        'Spacebar',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'KeyboardVk',
          vkCode: 0x20,
        ),
      ),
      (
        'Mouse Left Click',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'MouseButton',
          mouseButton: 0,
        ),
      ),
      (
        'Mouse Right Click',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'MouseButton',
          mouseButton: 1,
        ),
      ),
      (
        'Play / Pause Media',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'MediaKey',
          mediaKey: 2,
        ),
      ),
      (
        'Mute Windows Volume',
        ButtonRemapEntry(
          input: entry.input,
          actionKind: 'MediaKey',
          mediaKey: 3,
        ),
      ),
      if (allowGamepadSwap) ...[
        (
          'Swap -> L3',
          ButtonRemapEntry(
            input: entry.input,
            actionKind: 'GamepadButton',
            gamepadTarget: RemappableInput.l3,
          ),
        ),
        (
          'Swap -> R3',
          ButtonRemapEntry(
            input: entry.input,
            actionKind: 'GamepadButton',
            gamepadTarget: RemappableInput.r3,
          ),
        ),
        (
          'Swap -> Cross / A',
          ButtonRemapEntry(
            input: entry.input,
            actionKind: 'GamepadButton',
            gamepadTarget: RemappableInput.cross,
          ),
        ),
        (
          'Swap -> Circle / B',
          ButtonRemapEntry(
            input: entry.input,
            actionKind: 'GamepadButton',
            gamepadTarget: RemappableInput.circle,
          ),
        ),
        (
          'Disabled',
          ButtonRemapEntry(input: entry.input, actionKind: 'Disabled'),
        ),
      ],
    ];

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: StudioColors.surfaceInput,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: StudioColors.borderSubtle),
      ),
      child: Row(
        children: [
          SizedBox(
            width: 120,
            child: Text(
              entry.input.labelForModel(model),
              style: Theme.of(context).textTheme.titleSmall,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
          const Icon(
            Icons.arrow_forward_rounded,
            size: 14,
            color: StudioColors.textMuted,
          ),
          const SizedBox(width: 8),
          Expanded(
            child: PopupMenuButton<ButtonRemapEntry>(
              color: StudioColors.elevated,
              onSelected: (next) => _addOrUpdateRemap(vm, slot, next),
              itemBuilder: (_) => [
                for (final (label, val) in presets)
                  PopupMenuItem(value: val, child: Text(label)),
              ],
              child: Container(
                padding: const EdgeInsets.symmetric(
                  horizontal: 10,
                  vertical: 6,
                ),
                decoration: BoxDecoration(
                  color: StudioColors.card,
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(color: StudioColors.border),
                ),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        entry.displayTarget,
                        style: const TextStyle(
                          fontSize: 12.5,
                          color: StudioColors.cyan,
                          fontWeight: FontWeight.w500,
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    const Icon(
                      Icons.expand_more_rounded,
                      size: 16,
                      color: StudioColors.textSecondary,
                    ),
                  ],
                ),
              ),
            ),
          ),
          const SizedBox(width: 6),
          IconButton(
            tooltip: 'Remove binding',
            icon: const Icon(Icons.close_rounded, size: 17),
            color: StudioColors.textMuted,
            onPressed: () {
              _editSlot(
                vm,
                slot,
                (p) => p.copyWith(
                  remaps: p.remaps.where((r) => r.input != entry.input).toList(),
                ),
                flushNow: true,
              );
            },
          ),
        ],
      ),
    );
  }

  void _addOrUpdateRemap(
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    ButtonRemapEntry entry,
  ) {
    _editSlot(
      vm,
      slot,
      (p) => p.copyWith(
        remaps: [
          for (final r in p.remaps)
            if (r.input != entry.input) r,
          entry,
        ],
      ),
      flushNow: true,
    );
  }

  Widget _buildSticksInspector(
    BuildContext context,
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    int slotKey,
    ControllerProfileModel profile,
    ControllerModel model,
    CapabilityMatrix caps,
  ) {
    if (!caps.supportsVirtualXbox360.isSupported) {
      return StudioCard(
        title: 'Native Xbox Thumbsticks',
        subtitle:
            'Windows games read your ${model.shortLabel} thumbsticks directly via native XInput.',
        trailing: const StatusBadge(
          label: 'Native XInput',
          color: StudioColors.emerald,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Because PulsePad keeps physical Xbox controllers on Native XInput (avoiding duplicate virtual pads), in-game deadzones and response curves are controlled directly inside your game.',
              style: Theme.of(context).textTheme.bodySmall,
            ),
            const SizedBox(height: 10),
            Text(
              'Open Diagnostics in the top bar to test physical stick circularity error and centering drift in real time.',
              style: Theme.of(context).textTheme.labelSmall,
            ),
          ],
        ),
      );
    }

    final editRightStick = _editRightStickBySlot[slotKey] ?? true;
    final tuning = editRightStick ? profile.rightStick : profile.leftStick;
    void editStick(
      StickTuning Function(StickTuning cur) fn, {
      required bool flushNow,
    }) {
      _editSlot(
        vm,
        slot,
        (p) => editRightStick
            ? p.copyWith(rightStick: fn(p.rightStick))
            : p.copyWith(leftStick: fn(p.leftStick)),
        flushNow: flushNow,
      );
    }

    return StudioCard(
      title: 'Thumbstick Response & Deadzones',
      subtitle:
          'Dial out stick drift and shape your aim curve with a live physical stick preview.',
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          StudioSegmented<bool>(
            value: editRightStick,
            options: const [
              (false, 'Left Stick (Move)'),
              (true, 'Right Stick (Aim)'),
            ],
            onChanged: (v) =>
                setState(() => _editRightStickBySlot[slotKey] = v),
          ),
          const SizedBox(height: 12),
          StickCurveVisualizer(
            tuning: tuning,
            telemetry: vm.telemetry,
            slotIndex: slot?.slotIndex ?? vm.selectedSlotIndex,
            isRightStick: editRightStick,
          ),
          const SizedBox(height: 14),
          StudioDropdown<StickCurveKind>(
            label: 'Response Curve',
            value: tuning.curve,
            items: [
              for (final c in StickCurveKind.values)
                DropdownMenuItem(
                  value: c,
                  child: Text('${c.label} - ${c.description}'),
                ),
            ],
            onChanged: (c) {
              if (c != null) {
                editStick((s) => s.copyWith(curve: c), flushNow: true);
              }
            },
          ),
          const SizedBox(height: 12),
          StudioSlider(
            label: 'Inner Deadzone',
            valueText: '${(tuning.innerDeadzone * 100).round()}%',
            value: tuning.innerDeadzone,
            min: 0.0,
            max: 0.35,
            divisions: 35,
            onChanged: (v) =>
                editStick((s) => s.copyWith(innerDeadzone: v), flushNow: false),
            onChangeEnd: (v) =>
                editStick((s) => s.copyWith(innerDeadzone: v), flushNow: true),
          ),
          StudioSlider(
            label: 'Outer Reach Ceiling',
            valueText: '${(tuning.outerThreshold * 100).round()}%',
            value: tuning.outerThreshold,
            min: 0.70,
            max: 1.0,
            divisions: 30,
            onChanged: (v) => editStick(
              (s) => s.copyWith(outerThreshold: v),
              flushNow: false,
            ),
            onChangeEnd: (v) =>
                editStick((s) => s.copyWith(outerThreshold: v), flushNow: true),
          ),
          StudioSlider(
            label: 'Anti-Deadzone Boost',
            valueText: '${(tuning.antiDeadzone * 100).round()}%',
            value: tuning.antiDeadzone,
            min: 0.0,
            max: 0.25,
            divisions: 25,
            onChanged: (v) =>
                editStick((s) => s.copyWith(antiDeadzone: v), flushNow: false),
            onChangeEnd: (v) =>
                editStick((s) => s.copyWith(antiDeadzone: v), flushNow: true),
          ),
          if (tuning.curve == StickCurveKind.custom)
            StudioSlider(
              label: 'Custom Curve Gamma',
              valueText: tuning.customGamma.toStringAsFixed(2),
              value: tuning.customGamma,
              min: 0.4,
              max: 3.0,
              divisions: 52,
              onChanged: (v) =>
                  editStick((s) => s.copyWith(customGamma: v), flushNow: false),
              onChangeEnd: (v) =>
                  editStick((s) => s.copyWith(customGamma: v), flushNow: true),
            ),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('Invert Vertical (Y) Axis'),
            value: tuning.invertY,
            onChanged: (v) =>
                editStick((s) => s.copyWith(invertY: v), flushNow: true),
          ),
        ],
      ),
    );
  }

  Widget _buildTriggersInspector(
    BuildContext context,
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    ControllerProfileModel profile,
    ControllerModel model,
    CapabilityMatrix caps,
  ) {
    if (!caps.supportsVirtualXbox360.isSupported) {
      return StudioCard(
        title: 'Native Xbox Triggers (LT / RT)',
        subtitle:
            'Windows games read your ${model.shortLabel} triggers directly via native XInput.',
        trailing: const StatusBadge(
          label: 'Native XInput',
          color: StudioColors.emerald,
        ),
        child: Text(
          'Hair-trigger remapping applies to virtual PlayStation-to-XInput output. Physical Xbox controllers pass analog LT / RT directly to Windows games with zero added latency; live pull readouts are visible on the controller preview and in Diagnostics.',
          style: Theme.of(context).textTheme.bodySmall,
        ),
      );
    }

    final adaptiveSupported = caps.adaptiveTriggers.isSupported;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        StudioCard(
          title: 'Hair-Trigger Actuation (L2 / R2)',
          subtitle:
              'Fire or ADS with a light touch on DualSense and DualShock 4 virtual game output.',
          child: Column(
            children: [
              _hairTriggerBlock(
                context,
                title: 'Left Trigger (L2 / LT)',
                tuning: profile.leftHairTrigger,
                onEdit: (fn, flushNow) => _editSlot(
                  vm,
                  slot,
                  (p) => p.copyWith(leftHairTrigger: fn(p.leftHairTrigger)),
                  flushNow: flushNow,
                ),
              ),
              const Divider(height: 22),
              _hairTriggerBlock(
                context,
                title: 'Right Trigger (R2 / RT)',
                tuning: profile.rightHairTrigger,
                onEdit: (fn, flushNow) => _editSlot(
                  vm,
                  slot,
                  (p) => p.copyWith(rightHairTrigger: fn(p.rightHairTrigger)),
                  flushNow: flushNow,
                ),
              ),
            ],
          ),
        ),
        if (adaptiveSupported) ...[
          const SizedBox(height: 12),
          StudioCard(
            title: 'DualSense Adaptive Triggers',
            subtitle:
                'Physical motorized trigger resistance, rifle breakpoints, and recoil feedback on L2 and R2.',
            child: Column(
              children: [
                _adaptiveTriggerBlock(
                  context,
                  label: 'Left Trigger (L2)',
                  settings: profile.triggerLeft,
                  onChanged: (t, flushNow) => vm.updateTriggers(
                    left: t,
                    flushNow: flushNow,
                    targetSlot: slot,
                  ),
                ),
                const Divider(height: 24),
                _adaptiveTriggerBlock(
                  context,
                  label: 'Right Trigger (R2)',
                  settings: profile.triggerRight,
                  onChanged: (t, flushNow) => vm.updateTriggers(
                    right: t,
                    flushNow: flushNow,
                    targetSlot: slot,
                  ),
                ),
                const Divider(height: 24),
                StudioSlider(
                  label: 'Hardware Trigger Motor Power (Silicon Limiter)',
                  valueText:
                      '${((8 - profile.hapticsDsp.ds5TriggerPowerReduction) * 12.5).toStringAsFixed(1)}%',
                  value:
                      (7 - profile.hapticsDsp.ds5TriggerPowerReduction)
                          .toDouble(),
                  min: 0,
                  max: 7,
                  divisions: 7,
                  onChanged: (v) => vm.editHapticsSettings(
                    (h) => h.copyWith(
                      ds5TriggerPowerReduction: (7 - v.round()).clamp(0, 7),
                    ),
                    flushNow: false,
                    targetSlot: slot,
                  ),
                  onChangeEnd: (v) => vm.editHapticsSettings(
                    (h) => h.copyWith(
                      ds5TriggerPowerReduction: (7 - v.round()).clamp(0, 7),
                    ),
                    flushNow: true,
                    targetSlot: slot,
                  ),
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }

  Widget _hairTriggerBlock(
    BuildContext context, {
    required String title,
    required HairTriggerTuning tuning,
    required void Function(
      HairTriggerTuning Function(HairTriggerTuning cur) fn,
      bool flushNow,
    )
    onEdit,
  }) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(
              child: Text(title, style: Theme.of(context).textTheme.titleSmall),
            ),
            Text('Instant Tap', style: Theme.of(context).textTheme.labelSmall),
            const SizedBox(width: 6),
            Switch(
              value: tuning.instantDigital,
              onChanged: (v) =>
                  onEdit((t) => t.copyWith(instantDigital: v), true),
            ),
          ],
        ),
        StudioSlider(
          label: 'Actuation Point',
          valueText: '${(tuning.startThreshold * 100).round()}%',
          value: tuning.startThreshold,
          min: 0.0,
          max: 0.50,
          divisions: 50,
          onChanged: (v) =>
              onEdit((t) => t.copyWith(startThreshold: v), false),
          onChangeEnd: (v) =>
              onEdit((t) => t.copyWith(startThreshold: v), true),
        ),
        if (!tuning.instantDigital)
          StudioSlider(
            label: 'Full Pull Distance',
            valueText: '${(tuning.fullPullCeiling * 100).round()}%',
            value: tuning.fullPullCeiling,
            min: 0.15,
            max: 1.0,
            divisions: 34,
            onChanged: (v) =>
                onEdit((t) => t.copyWith(fullPullCeiling: v), false),
            onChangeEnd: (v) =>
                onEdit((t) => t.copyWith(fullPullCeiling: v), true),
          ),
      ],
    );
  }

  Widget _adaptiveTriggerBlock(
    BuildContext context, {
    required String label,
    required TriggerSettings settings,
    required void Function(TriggerSettings next, bool flushNow) onChanged,
  }) {
    if (settings.isCustom10Zone) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(label, style: Theme.of(context).textTheme.labelMedium),
          const SizedBox(height: 8),
          Container(
            padding: const EdgeInsets.all(12),
            decoration: BoxDecoration(
              color: StudioColors.surfaceInput,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(
                color: StudioColors.cyan.withValues(alpha: 0.5),
              ),
            ),
            child: Row(
              children: [
                const StatusBadge(
                  label: 'Custom 10-Zone Profile',
                  color: StudioColors.cyan,
                ),
                const Spacer(),
                OutlinedButton(
                  onPressed: () => onChanged(const TriggerOff(), true),
                  child: const Text('Reset to Off'),
                ),
              ],
            ),
          ),
        ],
      );
    }

    final presetKind = settings.editablePresetKind ?? TriggerPresetKind.off;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        StudioDropdown<TriggerPresetKind>(
          label: label,
          value: presetKind,
          items: [
            for (final k in TriggerPresetKind.values)
              DropdownMenuItem(value: k, child: Text(k.label)),
          ],
          onChanged: (k) {
            if (k != null && k != presetKind) {
              onChanged(k.createDefault(), true);
            }
          },
        ),
        const SizedBox(height: 4),
        Text(
          presetKind.description,
          style: Theme.of(context).textTheme.labelSmall,
        ),
        const SizedBox(height: 8),
        ..._buildTriggerSliders(settings, onChanged),
      ],
    );
  }

  List<Widget> _buildTriggerSliders(
    TriggerSettings settings,
    void Function(TriggerSettings next, bool flushNow) onChanged,
  ) {
    return switch (settings) {
      TriggerOff() => const [],
      TriggerContinuous(:final start, :final force) => [
        StudioSlider(
          label: 'Start Position',
          valueText: '${(start * 100 / 255).round()}%',
          value: start.toDouble(),
          min: 0,
          max: 255,
          divisions: 255,
          onChanged: (v) =>
              onChanged(settings.copyWith(start: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(start: v.round()), true),
        ),
        StudioSlider(
          label: 'Resistance Force',
          valueText: '${(force * 100 / 255).round()}%',
          value: force.toDouble(),
          min: 0,
          max: 255,
          divisions: 255,
          onChanged: (v) =>
              onChanged(settings.copyWith(force: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(force: v.round()), true),
        ),
      ],
      TriggerSection(:final start, :final end, :final force) => [
        StudioSlider(
          label: 'Start Position',
          valueText: '${(start * 100 / 255).round()}%',
          value: start.toDouble(),
          min: 0,
          max: 250,
          divisions: 250,
          onChanged: (v) =>
              onChanged(settings.copyWith(start: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(start: v.round()), true),
        ),
        StudioSlider(
          label: 'End Position',
          valueText: '${(end * 100 / 255).round()}%',
          value: end.toDouble(),
          min: (start + 1).toDouble().clamp(1, 255),
          max: 255,
          onChanged: (v) => onChanged(settings.copyWith(end: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(end: v.round()), true),
        ),
        StudioSlider(
          label: 'Wall Force',
          valueText: '${(force * 100 / 255).round()}%',
          value: force.toDouble(),
          min: 0,
          max: 255,
          divisions: 255,
          onChanged: (v) =>
              onChanged(settings.copyWith(force: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(force: v.round()), true),
        ),
      ],
      TriggerVibration(:final start, :final force, :final frequency) => [
        StudioSlider(
          label: 'Start Position',
          valueText: '${(start * 100 / 255).round()}%',
          value: start.toDouble(),
          min: 0,
          max: 255,
          onChanged: (v) =>
              onChanged(settings.copyWith(start: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(start: v.round()), true),
        ),
        StudioSlider(
          label: 'Pulse Strength',
          valueText: '${(force * 100 / 255).round()}%',
          value: force.toDouble(),
          min: 0,
          max: 255,
          onChanged: (v) =>
              onChanged(settings.copyWith(force: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(force: v.round()), true),
        ),
        StudioSlider(
          label: 'Pulse Speed',
          valueText: '$frequency Hz',
          value: frequency.toDouble(),
          min: 1,
          max: 60,
          divisions: 59,
          onChanged: (v) =>
              onChanged(settings.copyWith(frequency: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(frequency: v.round()), true),
        ),
      ],
      TriggerSlopeFeedback(
        :final startZone,
        :final endZone,
        :final startStrength,
        :final endStrength,
      ) =>
        [
          StudioSlider(
            label: 'Start Zone',
            valueText: 'Zone $startZone / 9',
            value: startZone.toDouble(),
            min: 0,
            max: 8,
            divisions: 8,
            onChanged: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), true),
          ),
          StudioSlider(
            label: 'End Zone',
            valueText: 'Zone $endZone / 9',
            value: endZone.toDouble(),
            min: (startZone + 1).toDouble(),
            max: 9,
            divisions: (9 - (startZone + 1)).clamp(1, 9),
            onChanged: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), true),
          ),
          StudioSlider(
            label: 'Start Strength',
            valueText: '$startStrength / 8',
            value: startStrength.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(startStrength: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(startStrength: v.round()), true),
          ),
          StudioSlider(
            label: 'End Strength',
            valueText: '$endStrength / 8',
            value: endStrength.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(endStrength: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(endStrength: v.round()), true),
          ),
        ],
      TriggerBow(
        :final startZone,
        :final endZone,
        :final strength,
        :final snapForce,
      ) =>
        [
          StudioSlider(
            label: 'Start Zone',
            valueText: 'Zone $startZone / 8',
            value: startZone.toDouble(),
            min: 0,
            max: 7,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), true),
          ),
          StudioSlider(
            label: 'End Zone',
            valueText: 'Zone $endZone / 8',
            value: endZone.toDouble(),
            min: (startZone + 1).toDouble(),
            max: 8,
            divisions: (8 - (startZone + 1)).clamp(1, 8),
            onChanged: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), true),
          ),
          StudioSlider(
            label: 'Draw Resistance',
            valueText: '$strength / 8',
            value: strength.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(strength: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(strength: v.round()), true),
          ),
          StudioSlider(
            label: 'Snap-Back Force',
            valueText: '$snapForce / 8',
            value: snapForce.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(snapForce: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(snapForce: v.round()), true),
          ),
        ],
      TriggerGalloping(
        :final startZone,
        :final endZone,
        :final firstFoot,
        :final secondFoot,
        :final frequency,
      ) =>
        [
          StudioSlider(
            label: 'Start Zone',
            valueText: 'Zone $startZone / 9',
            value: startZone.toDouble(),
            min: 0,
            max: 7,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), true),
          ),
          StudioSlider(
            label: 'End Zone',
            valueText: 'Zone $endZone / 9',
            value: endZone.toDouble(),
            min: (startZone + 1).toDouble(),
            max: 9,
            divisions: (9 - (startZone + 1)).clamp(1, 9),
            onChanged: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), true),
          ),
          StudioSlider(
            label: 'First Beat Timing',
            valueText: '$firstFoot / 7',
            value: firstFoot.toDouble(),
            min: 0,
            max: 6,
            divisions: 6,
            onChanged: (v) {
              final nextFirst = v.round();
              final nextSecond = secondFoot <= nextFirst
                  ? (nextFirst + 1).clamp(1, 7)
                  : secondFoot;
              onChanged(
                settings.copyWith(firstFoot: nextFirst, secondFoot: nextSecond),
                false,
              );
            },
            onChangeEnd: (v) {
              final nextFirst = v.round();
              final nextSecond = secondFoot <= nextFirst
                  ? (nextFirst + 1).clamp(1, 7)
                  : secondFoot;
              onChanged(
                settings.copyWith(firstFoot: nextFirst, secondFoot: nextSecond),
                true,
              );
            },
          ),
          StudioSlider(
            label: 'Second Beat Timing',
            valueText: '$secondFoot / 7',
            value: secondFoot.toDouble().clamp((firstFoot + 1).toDouble(), 7.0),
            min: (firstFoot + 1).toDouble(),
            max: 7,
            divisions: (7 - (firstFoot + 1)).clamp(1, 7),
            onChanged: (v) =>
                onChanged(settings.copyWith(secondFoot: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(secondFoot: v.round()), true),
          ),
          StudioSlider(
            label: 'Pulse Speed',
            valueText: '$frequency Hz',
            value: frequency.toDouble(),
            min: 1,
            max: 40,
            divisions: 39,
            onChanged: (v) =>
                onChanged(settings.copyWith(frequency: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(frequency: v.round()), true),
          ),
        ],
      TriggerWeapon(:final startZone, :final endZone, :final strength) => [
        StudioSlider(
          label: 'Wall Start Zone',
          valueText: 'Zone $startZone / 8',
          value: startZone.toDouble(),
          min: 2,
          max: 7,
          divisions: 5,
          onChanged: (v) =>
              onChanged(settings.copyWith(startZone: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(startZone: v.round()), true),
        ),
        StudioSlider(
          label: 'Breakpoint Release Zone',
          valueText: 'Zone $endZone / 8',
          value: endZone.toDouble(),
          min: (startZone + 1).toDouble(),
          max: 8,
          divisions: (8 - (startZone + 1)).clamp(1, 6),
          onChanged: (v) =>
              onChanged(settings.copyWith(endZone: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(endZone: v.round()), true),
        ),
        StudioSlider(
          label: 'Breakpoint Strength',
          valueText: '$strength / 8',
          value: strength.toDouble(),
          min: 1,
          max: 8,
          divisions: 7,
          onChanged: (v) =>
              onChanged(settings.copyWith(strength: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(strength: v.round()), true),
        ),
      ],
      TriggerMachine(
        :final startZone,
        :final endZone,
        :final amplitudeA,
        :final amplitudeB,
        :final frequency,
      ) =>
        [
          StudioSlider(
            label: 'Start Zone',
            valueText: 'Zone $startZone / 9',
            value: startZone.toDouble(),
            min: 1,
            max: 8,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(startZone: v.round()), true),
          ),
          StudioSlider(
            label: 'End Zone',
            valueText: 'Zone $endZone / 9',
            value: endZone.toDouble(),
            min: (startZone + 1).toDouble(),
            max: 9,
            divisions: (9 - (startZone + 1)).clamp(1, 8),
            onChanged: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(endZone: v.round()), true),
          ),
          StudioSlider(
            label: 'Primary Amplitude',
            valueText: '$amplitudeA / 7',
            value: amplitudeA.toDouble(),
            min: 0,
            max: 7,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(amplitudeA: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(amplitudeA: v.round()), true),
          ),
          StudioSlider(
            label: 'Secondary Recoil Amplitude',
            valueText: '$amplitudeB / 7',
            value: amplitudeB.toDouble(),
            min: 0,
            max: 7,
            divisions: 7,
            onChanged: (v) =>
                onChanged(settings.copyWith(amplitudeB: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(amplitudeB: v.round()), true),
          ),
          StudioSlider(
            label: 'Fire Rate Frequency',
            valueText: '$frequency Hz',
            value: frequency.toDouble(),
            min: 1,
            max: 60,
            divisions: 59,
            onChanged: (v) =>
                onChanged(settings.copyWith(frequency: v.round()), false),
            onChangeEnd: (v) =>
                onChanged(settings.copyWith(frequency: v.round()), true),
          ),
        ],
      TriggerMultiZoneFeedback(:final zones) => [
        _tenZoneEditor(
          context,
          title: '10-Zone Motor Resistance (Z0 Start -> Z9 Full Pull, 0..8)',
          values: zones,
          onChangeZone: (idx, val, flushNow) =>
              onChanged(settings.copyWithZone(idx, val), flushNow),
        ),
      ],
      TriggerMultiZoneVibration(:final amplitudes, :final frequency) => [
        StudioSlider(
          label: 'Zone Vibration Speed',
          valueText: '$frequency Hz',
          value: frequency.toDouble(),
          min: 1,
          max: 60,
          divisions: 59,
          onChanged: (v) =>
              onChanged(settings.copyWith(frequency: v.round()), false),
          onChangeEnd: (v) =>
              onChanged(settings.copyWith(frequency: v.round()), true),
        ),
        _tenZoneEditor(
          context,
          title: '10-Zone Vibration Amplitude (Z0 Start -> Z9 Full Pull, 0..8)',
          values: amplitudes,
          onChangeZone: (idx, val, flushNow) =>
              onChanged(settings.copyWithZone(idx, val), flushNow),
        ),
      ],
    };
  }

  Widget _tenZoneEditor(
    BuildContext context, {
    required String title,
    required List<int> values,
    required void Function(int index, int value, bool flushNow) onChangeZone,
  }) {
    final safe = List<int>.generate(
      10,
      (i) => i < values.length ? values[i].clamp(0, 8) : 0,
    );
    return Container(
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: StudioColors.surfaceInput,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: StudioColors.borderSubtle),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(title, style: Theme.of(context).textTheme.labelSmall),
          const SizedBox(height: 8),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: [
              for (var i = 0; i < 10; i++)
                InkWell(
                  borderRadius: BorderRadius.circular(8),
                  onTap: () => onChangeZone(i, (safe[i] + 1) % 9, true),
                  child: Container(
                    width: 48,
                    padding: const EdgeInsets.symmetric(
                      vertical: 6,
                      horizontal: 4,
                    ),
                    decoration: BoxDecoration(
                      color: safe[i] > 0
                          ? StudioColors.cyan.withValues(
                              alpha: 0.12 + (safe[i] / 8.0) * 0.28,
                            )
                          : StudioColors.card,
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(
                        color: safe[i] > 0
                            ? StudioColors.cyan
                            : StudioColors.border,
                      ),
                    ),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          'Z$i',
                          style: const TextStyle(
                            fontSize: 10,
                            color: StudioColors.textSecondary,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          '${safe[i]}',
                          style: TextStyle(
                            fontSize: 13,
                            fontWeight: FontWeight.w700,
                            color: safe[i] > 0
                                ? StudioColors.textPrimary
                                : StudioColors.textMuted,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
            ],
          ),
          const SizedBox(height: 6),
          Text(
            'Tap any zone Z0-Z9 to step strength 0 -> 8.',
            style: Theme.of(context).textTheme.labelSmall,
          ),
        ],
      ),
    );
  }

  Widget _buildTouchGyroInspector(
    BuildContext context,
    StudioViewModel vm,
    ControllerSlotSnapshot? slot,
    ControllerProfileModel profile,
    CapabilityMatrix caps,
  ) {
    final tp = profile.touchpad;
    final gy = profile.gyro;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (caps.touchpad2Finger.isSupported) ...[
          StudioCard(
            title: 'Touchpad Control',
            subtitle:
                'Use the capacitive touchpad as a Windows mouse trackpad or standard PlayStation pad.',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                StudioSegmented<TouchpadMode>(
                  value: tp.mode,
                  options: const [
                    (TouchpadMode.standardController, 'Game Pad'),
                    (TouchpadMode.mouseTrackpad, 'Mouse Trackpad'),
                    (TouchpadMode.splitButtons, 'Split L / R'),
                  ],
                  onChanged: (m) => _editSlot(
                    vm,
                    slot,
                    (p) => p.copyWith(touchpad: p.touchpad.copyWith(mode: m)),
                    flushNow: true,
                  ),
                ),
                if (tp.mode == TouchpadMode.mouseTrackpad) ...[
                  const SizedBox(height: 12),
                  StudioSlider(
                    label: 'Cursor Speed',
                    valueText: '${tp.sensitivity.toStringAsFixed(2)}×',
                    value: tp.sensitivity,
                    min: 0.25,
                    max: 3.5,
                    divisions: 26,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        touchpad: p.touchpad.copyWith(sensitivity: v),
                      ),
                      flushNow: false,
                    ),
                    onChangeEnd: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        touchpad: p.touchpad.copyWith(sensitivity: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('Tap to Left-Click'),
                    value: tp.tapToClick,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        touchpad: p.touchpad.copyWith(tapToClick: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('Two-Finger Tap to Right-Click'),
                    value: tp.twoFingerRightClick,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        touchpad: p.touchpad.copyWith(twoFingerRightClick: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                  SwitchListTile(
                    contentPadding: EdgeInsets.zero,
                    title: const Text('Two-Finger Scroll Wheel'),
                    value: tp.twoFingerScroll,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        touchpad: p.touchpad.copyWith(twoFingerScroll: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                ],
              ],
            ),
          ),
          const SizedBox(height: 12),
        ],
        if (caps.calibratedImu6Axis.isSupported)
          StudioCard(
            title: '6-Axis Gyro Motion Aim',
            subtitle:
                'Factory-calibrated gyroscope steering for fine aim adjustments.',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                StudioSegmented<GyroAimMode>(
                  value: gy.mode,
                  options: const [
                    (GyroAimMode.off, 'Off'),
                    (GyroAimMode.mouse, 'Mouse Aim'),
                    (GyroAimMode.rightStick, 'Right Stick'),
                  ],
                  onChanged: (m) => _editSlot(
                    vm,
                    slot,
                    (p) => p.copyWith(gyro: p.gyro.copyWith(mode: m)),
                    flushNow: true,
                  ),
                ),
                if (gy.mode != GyroAimMode.off) ...[
                  const SizedBox(height: 12),
                  StudioDropdown<GyroActivation>(
                    label: 'Activation Trigger',
                    value: gy.activation == GyroActivation.holdMuteButton &&
                            !caps.hardwareMuteButton.isSupported
                        ? GyroActivation.holdL2
                        : gy.activation,
                    items: [
                      for (final a in GyroActivation.values)
                        if (a != GyroActivation.holdMuteButton ||
                            caps.hardwareMuteButton.isSupported)
                          DropdownMenuItem(value: a, child: Text(a.label)),
                    ],
                    onChanged: (a) {
                      if (a != null) {
                        _editSlot(
                          vm,
                          slot,
                          (p) => p.copyWith(
                            gyro: p.gyro.copyWith(activation: a),
                          ),
                          flushNow: true,
                        );
                      }
                    },
                  ),
                  const SizedBox(height: 10),
                  StudioSlider(
                    label: 'Horizontal Sensitivity',
                    valueText: '${gy.sensitivityX.toStringAsFixed(1)}×',
                    value: gy.sensitivityX,
                    min: 0.2,
                    max: 4.0,
                    divisions: 38,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(sensitivityX: v),
                      ),
                      flushNow: false,
                    ),
                    onChangeEnd: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(sensitivityX: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                  StudioSlider(
                    label: 'Vertical Sensitivity',
                    valueText: '${gy.sensitivityY.toStringAsFixed(1)}×',
                    value: gy.sensitivityY,
                    min: 0.2,
                    max: 4.0,
                    divisions: 38,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(sensitivityY: v),
                      ),
                      flushNow: false,
                    ),
                    onChangeEnd: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(sensitivityY: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                  StudioSlider(
                    label: 'Motion Smoothing',
                    valueText: '${(gy.smoothing * 100).round()}%',
                    value: gy.smoothing,
                    min: 0.0,
                    max: 0.80,
                    divisions: 16,
                    onChanged: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(smoothing: v),
                      ),
                      flushNow: false,
                    ),
                    onChangeEnd: (v) => _editSlot(
                      vm,
                      slot,
                      (p) => p.copyWith(
                        gyro: p.gyro.copyWith(smoothing: v),
                      ),
                      flushNow: true,
                    ),
                  ),
                ],
              ],
            ),
          ),
      ],
    );
  }
}
