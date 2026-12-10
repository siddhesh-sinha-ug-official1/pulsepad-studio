import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';

/// Virtual controller persona exposed to Windows games via ViGEmBus.
enum VirtualControllerMode {
  nativeOnly(0, 'NativeOnly', 'Native PlayStation', 'Direct controller without emulation'),
  xbox360(1, 'Xbox360', 'Xbox 360 (Universal)', 'Works in Call of Duty, Game Pass & all PC games'),
  dualShock4(2, 'DualShock4', 'PlayStation 4 (Wired)', 'PlayStation prompts wirelessly via virtual USB');

  const VirtualControllerMode(this.code, this.rustTag, this.label, this.subtitle);
  final int code;
  final String rustTag;
  final String label;
  final String subtitle;

  static VirtualControllerMode fromCode(int code) => values.firstWhere(
    (m) => m.code == code,
    orElse: () => VirtualControllerMode.nativeOnly,
  );

  static VirtualControllerMode fromRustTag(String? tag) => values.firstWhere(
    (m) => m.rustTag == tag,
    orElse: () => VirtualControllerMode.xbox360,
  );
}

enum StickCurveKind {
  linear('Linear', 'Linear', '1:1 raw stick response'),
  precision('Precision', 'Precision', 'Gentle micro-aim near center'),
  dynamic('Dynamic', 'Dynamic S-Curve', 'Fine center aim + fast outer turn'),
  aggressive('Aggressive', 'Aggressive', 'Fast snap response off center'),
  custom('Custom', 'Custom Gamma', 'Dial your own curve exponent');

  const StickCurveKind(this.rustTag, this.label, this.description);
  final String rustTag;
  final String label;
  final String description;

  static StickCurveKind fromRustTag(String? tag) => values.firstWhere(
    (c) => c.rustTag == tag,
    orElse: () => StickCurveKind.linear,
  );
}

@immutable
class StickTuning {
  const StickTuning({
    this.innerDeadzone = 0.04,
    this.outerThreshold = 0.98,
    this.antiDeadzone = 0.0,
    this.curve = StickCurveKind.linear,
    this.customGamma = 1.0,
    this.invertY = false,
  });

  final double innerDeadzone;
  final double outerThreshold;
  final double antiDeadzone;
  final StickCurveKind curve;
  final double customGamma;
  final bool invertY;

  StickTuning copyWith({
    double? innerDeadzone,
    double? outerThreshold,
    double? antiDeadzone,
    StickCurveKind? curve,
    double? customGamma,
    bool? invertY,
  }) => StickTuning(
    innerDeadzone: innerDeadzone ?? this.innerDeadzone,
    outerThreshold: outerThreshold ?? this.outerThreshold,
    antiDeadzone: antiDeadzone ?? this.antiDeadzone,
    curve: curve ?? this.curve,
    customGamma: customGamma ?? this.customGamma,
    invertY: invertY ?? this.invertY,
  );

  /// Pure preview curve evaluator matching Rust `apply_stick_tuning` for live curve visualization.
  double evaluateMagnitude(double inputMag) {
    final dz = innerDeadzone.clamp(0.0, 0.45);
    final outer = outerThreshold.clamp(dz + 0.05, 1.0);
    if (inputMag <= dz) return 0.0;
    final normR = ((inputMag - dz) / (outer - dz)).clamp(0.0, 1.0);
    final curved = switch (curve) {
      StickCurveKind.linear => normR,
      StickCurveKind.precision => math.pow(normR, 1.55).toDouble(),
      StickCurveKind.dynamic =>
        (0.45 * normR + 0.55 * (3.0 * normR * normR - 2.0 * normR * normR * normR))
            .clamp(0.0, 1.0),
      StickCurveKind.aggressive => math.pow(normR, 0.72).toDouble(),
      StickCurveKind.custom => math.pow(normR, customGamma.clamp(0.4, 3.0)).toDouble(),
    };
    final anti = antiDeadzone.clamp(0.0, 0.30);
    return (anti + (1.0 - anti) * curved).clamp(0.0, 1.0);
  }

  factory StickTuning.fromJson(Map<String, dynamic> j) => StickTuning(
    innerDeadzone: (j['inner_deadzone'] as num?)?.toDouble() ?? 0.04,
    outerThreshold: (j['outer_threshold'] as num?)?.toDouble() ?? 0.98,
    antiDeadzone: (j['anti_deadzone'] as num?)?.toDouble() ?? 0.0,
    curve: StickCurveKind.fromRustTag(j['curve'] as String?),
    customGamma: (j['custom_gamma'] as num?)?.toDouble() ?? 1.0,
    invertY: j['invert_y'] as bool? ?? false,
  );

  Map<String, dynamic> toRustJson() => {
    'inner_deadzone': innerDeadzone,
    'outer_threshold': outerThreshold,
    'anti_deadzone': antiDeadzone,
    'curve': curve.rustTag,
    'custom_gamma': customGamma,
    'invert_y': invertY,
  };
}

@immutable
class HairTriggerTuning {
  const HairTriggerTuning({
    this.startThreshold = 0.02,
    this.fullPullCeiling = 1.0,
    this.instantDigital = false,
  });

  final double startThreshold;
  final double fullPullCeiling;
  final bool instantDigital;

  HairTriggerTuning copyWith({
    double? startThreshold,
    double? fullPullCeiling,
    bool? instantDigital,
  }) => HairTriggerTuning(
    startThreshold: startThreshold ?? this.startThreshold,
    fullPullCeiling: fullPullCeiling ?? this.fullPullCeiling,
    instantDigital: instantDigital ?? this.instantDigital,
  );

  factory HairTriggerTuning.fromJson(Map<String, dynamic> j) => HairTriggerTuning(
    startThreshold: (j['start_threshold'] as num?)?.toDouble() ?? 0.02,
    fullPullCeiling: (j['full_pull_ceiling'] as num?)?.toDouble() ?? 1.0,
    instantDigital: j['instant_digital'] as bool? ?? false,
  );

  Map<String, dynamic> toRustJson() => {
    'start_threshold': startThreshold,
    'full_pull_ceiling': fullPullCeiling,
    'instant_digital': instantDigital,
  };
}

enum TouchpadMode {
  standardController('StandardController', 'Game Touchpad'),
  mouseTrackpad('MouseTrackpad', 'Mouse Trackpad'),
  splitButtons('SplitButtons', 'Split Left / Right Buttons');

  const TouchpadMode(this.rustTag, this.label);
  final String rustTag;
  final String label;

  static TouchpadMode fromRustTag(String? tag) => values.firstWhere(
    (m) => m.rustTag == tag,
    orElse: () => TouchpadMode.standardController,
  );
}

@immutable
class TouchpadMouseConfig {
  const TouchpadMouseConfig({
    this.mode = TouchpadMode.standardController,
    this.sensitivity = 1.25,
    this.tapToClick = true,
    this.twoFingerRightClick = true,
    this.twoFingerScroll = true,
  });

  final TouchpadMode mode;
  final double sensitivity;
  final bool tapToClick;
  final bool twoFingerRightClick;
  final bool twoFingerScroll;

  TouchpadMouseConfig copyWith({
    TouchpadMode? mode,
    double? sensitivity,
    bool? tapToClick,
    bool? twoFingerRightClick,
    bool? twoFingerScroll,
  }) => TouchpadMouseConfig(
    mode: mode ?? this.mode,
    sensitivity: sensitivity ?? this.sensitivity,
    tapToClick: tapToClick ?? this.tapToClick,
    twoFingerRightClick: twoFingerRightClick ?? this.twoFingerRightClick,
    twoFingerScroll: twoFingerScroll ?? this.twoFingerScroll,
  );

  factory TouchpadMouseConfig.fromJson(Map<String, dynamic> j) => TouchpadMouseConfig(
    mode: TouchpadMode.fromRustTag(j['mode'] as String?),
    sensitivity: (j['sensitivity'] as num?)?.toDouble() ?? 1.25,
    tapToClick: j['tap_to_click'] as bool? ?? true,
    twoFingerRightClick: j['two_finger_right_click'] as bool? ?? true,
    twoFingerScroll: j['two_finger_scroll'] as bool? ?? true,
  );

  Map<String, dynamic> toRustJson() => {
    'mode': mode.rustTag,
    'sensitivity': sensitivity,
    'tap_to_click': tapToClick,
    'two_finger_right_click': twoFingerRightClick,
    'two_finger_scroll': twoFingerScroll,
  };
}

enum GyroAimMode {
  off('Off', 'Off'),
  mouse('Mouse', 'Mouse Aim'),
  rightStick('RightStick', 'Right Stick Aim');

  const GyroAimMode(this.rustTag, this.label);
  final String rustTag;
  final String label;

  static GyroAimMode fromRustTag(String? tag) => values.firstWhere(
    (m) => m.rustTag == tag,
    orElse: () => GyroAimMode.off,
  );
}

enum GyroActivation {
  alwaysOn('AlwaysOn', 'Always Active'),
  holdL2('HoldL2', 'Hold L2 (Aim)'),
  touchpadTouch('TouchpadTouch', 'Touch Touchpad'),
  holdMuteButton('HoldMuteButton', 'Hold Mute Button');

  const GyroActivation(this.rustTag, this.label);
  final String rustTag;
  final String label;

  static GyroActivation fromRustTag(String? tag) => values.firstWhere(
    (a) => a.rustTag == tag,
    orElse: () => GyroActivation.holdL2,
  );
}

@immutable
class GyroAimConfig {
  const GyroAimConfig({
    this.mode = GyroAimMode.off,
    this.activation = GyroActivation.holdL2,
    this.sensitivityX = 1.2,
    this.sensitivityY = 1.0,
    this.smoothing = 0.15,
    this.invertY = false,
  });

  final GyroAimMode mode;
  final GyroActivation activation;
  final double sensitivityX;
  final double sensitivityY;
  final double smoothing;
  final bool invertY;

  GyroAimConfig copyWith({
    GyroAimMode? mode,
    GyroActivation? activation,
    double? sensitivityX,
    double? sensitivityY,
    double? smoothing,
    bool? invertY,
  }) => GyroAimConfig(
    mode: mode ?? this.mode,
    activation: activation ?? this.activation,
    sensitivityX: sensitivityX ?? this.sensitivityX,
    sensitivityY: sensitivityY ?? this.sensitivityY,
    smoothing: smoothing ?? this.smoothing,
    invertY: invertY ?? this.invertY,
  );

  factory GyroAimConfig.fromJson(Map<String, dynamic> j) => GyroAimConfig(
    mode: GyroAimMode.fromRustTag(j['mode'] as String?),
    activation: GyroActivation.fromRustTag(j['activation'] as String?),
    sensitivityX: (j['sensitivity_x'] as num?)?.toDouble() ?? 1.2,
    sensitivityY: (j['sensitivity_y'] as num?)?.toDouble() ?? 1.0,
    smoothing: (j['smoothing'] as num?)?.toDouble() ?? 0.15,
    invertY: j['invert_y'] as bool? ?? false,
  );

  Map<String, dynamic> toRustJson() => {
    'mode': mode.rustTag,
    'activation': activation.rustTag,
    'sensitivity_x': sensitivityX,
    'sensitivity_y': sensitivityY,
    'smoothing': smoothing,
    'invert_y': invertY,
  };
}

enum RemappableInput {
  cross('Cross', 'Cross (×)'),
  circle('Circle', 'Circle (○)'),
  square('Square', 'Square (□)'),
  triangle('Triangle', 'Triangle (△)'),
  l1('L1', 'L1'),
  r1('R1', 'R1'),
  l2Digital('L2Digital', 'L2'),
  r2Digital('R2Digital', 'R2'),
  l3('L3', 'L3 (Left Stick Click)'),
  r3('R3', 'R3 (Right Stick Click)'),
  dpadUp('DpadUp', 'D-Pad Up'),
  dpadDown('DpadDown', 'D-Pad Down'),
  dpadLeft('DpadLeft', 'D-Pad Left'),
  dpadRight('DpadRight', 'D-Pad Right'),
  createShare('CreateShare', 'Create / Share'),
  options('Options', 'Options'),
  psButton('PsButton', 'PlayStation Button'),
  touchpadClick('TouchpadClick', 'Touchpad Click'),
  touchpadLeft('TouchpadLeft', 'Touchpad Left Click'),
  touchpadRight('TouchpadRight', 'Touchpad Right Click'),
  muteButton('MuteButton', 'Mute Button'),
  edgeFnL('EdgeFnL', 'Edge Fn Left'),
  edgeFnR('EdgeFnR', 'Edge Fn Right'),
  edgeBlp('EdgeBlp', 'Edge Left Back Paddle'),
  edgeBrp('EdgeBrp', 'Edge Right Back Paddle'),
  xboxShare('XboxShare', 'Xbox Share Button');

  const RemappableInput(this.rustTag, this.label);
  final String rustTag;
  final String label;

  static RemappableInput fromRustTag(String? tag) => values.firstWhere(
    (b) => b.rustTag == tag,
    orElse: () => RemappableInput.cross,
  );

  /// Display label tailored to the active controller family (Xbox A/B/X/Y/LB/RB/LT/RT vs PlayStation).
  String labelForModel(ControllerModel model) {
    if (!model.isXbox) return label;
    return switch (this) {
      RemappableInput.cross => 'A',
      RemappableInput.circle => 'B',
      RemappableInput.square => 'X',
      RemappableInput.triangle => 'Y',
      RemappableInput.l1 => 'LB',
      RemappableInput.r1 => 'RB',
      RemappableInput.l2Digital => 'LT',
      RemappableInput.r2Digital => 'RT',
      RemappableInput.l3 => 'LS (Left Stick Click)',
      RemappableInput.r3 => 'RS (Right Stick Click)',
      RemappableInput.createShare => 'View',
      RemappableInput.options => 'Menu',
      _ => label,
    };
  }
}

@immutable
class ButtonRemapEntry {
  const ButtonRemapEntry({
    required this.input,
    required this.actionKind,
    this.gamepadTarget,
    this.vkCode,
    this.mouseButton,
    this.mediaKey,
  });

  final RemappableInput input;
  /// 'Default', 'Disabled', 'GamepadButton', 'KeyboardVk', 'MouseButton', 'MediaKey'
  final String actionKind;
  final RemappableInput? gamepadTarget;
  final int? vkCode;
  final int? mouseButton;
  final int? mediaKey;

  String get displayTarget => switch (actionKind) {
    'Default' => 'Default (${input.label})',
    'Disabled' => 'Disabled',
    'GamepadButton' => gamepadTarget?.label ?? 'Button',
    'KeyboardVk' => vkDisplayName(vkCode ?? 0x20),
    'MouseButton' => switch (mouseButton) {
      0 => 'Mouse Left Click',
      1 => 'Mouse Right Click',
      2 => 'Mouse Middle Click',
      3 => 'Mouse Back (X1)',
      _ => 'Mouse Forward (X2)',
    },
    'MediaKey' => switch (mediaKey) {
      0 => 'Volume Up',
      1 => 'Volume Down',
      2 => 'Play / Pause',
      _ => 'Mute Windows Audio',
    },
    _ => 'Default',
  };

  static String vkDisplayName(int vk) {
    if (vk >= 0x41 && vk <= 0x5A) {
      return 'Key: ${String.fromCharCode(vk)}';
    }
    if (vk >= 0x30 && vk <= 0x39) {
      return 'Key: ${String.fromCharCode(vk)}';
    }
    if (vk >= 0x70 && vk <= 0x87) {
      final fNum = vk - 0x70 + 1;
      return fNum == 13 ? 'Key: F13 (Push-to-Talk)' : 'Key: F$fNum';
    }
    return switch (vk) {
      0x08 => 'Key: Backspace',
      0x09 => 'Key: Tab',
      0x0D => 'Key: Enter',
      0x10 => 'Key: Shift',
      0x11 => 'Key: Ctrl',
      0x12 => 'Key: Alt',
      0x1B => 'Key: Escape',
      0x20 => 'Key: Space',
      0x21 => 'Key: Page Up',
      0x22 => 'Key: Page Down',
      0x23 => 'Key: End',
      0x24 => 'Key: Home',
      0x25 => 'Key: Left Arrow',
      0x26 => 'Key: Up Arrow',
      0x27 => 'Key: Right Arrow',
      0x28 => 'Key: Down Arrow',
      0x2D => 'Key: Insert',
      0x2E => 'Key: Delete',
      _ => 'Key #$vk',
    };
  }

  factory ButtonRemapEntry.fromJson(Map<String, dynamic> j) {
    final inp = RemappableInput.fromRustTag(j['input'] as String?);
    final act = j['action'];
    if (act is String) {
      return ButtonRemapEntry(input: inp, actionKind: act);
    }
    if (act is Map<String, dynamic>) {
      if (act.containsKey('GamepadButton')) {
        return ButtonRemapEntry(
          input: inp,
          actionKind: 'GamepadButton',
          gamepadTarget: RemappableInput.fromRustTag(act['GamepadButton'] as String?),
        );
      }
      if (act.containsKey('KeyboardVk')) {
        return ButtonRemapEntry(
          input: inp,
          actionKind: 'KeyboardVk',
          vkCode: (act['KeyboardVk'] as num).toInt(),
        );
      }
      if (act.containsKey('MouseButton')) {
        return ButtonRemapEntry(
          input: inp,
          actionKind: 'MouseButton',
          mouseButton: (act['MouseButton'] as num).toInt(),
        );
      }
      if (act.containsKey('MediaKey')) {
        return ButtonRemapEntry(
          input: inp,
          actionKind: 'MediaKey',
          mediaKey: (act['MediaKey'] as num).toInt(),
        );
      }
    }
    return ButtonRemapEntry(input: inp, actionKind: 'Default');
  }

  Map<String, dynamic> toRustJson() {
    final Object actionVal = switch (actionKind) {
      'Disabled' => 'Disabled',
      'GamepadButton' => {'GamepadButton': (gamepadTarget ?? input).rustTag},
      'KeyboardVk' => {'KeyboardVk': vkCode ?? 0x7C},
      'MouseButton' => {'MouseButton': mouseButton ?? 0},
      'MediaKey' => {'MediaKey': mediaKey ?? 2},
      _ => 'Default',
    };
    return {'input': input.rustTag, 'action': actionVal};
  }
}

@immutable
class ControllerProfileModel {
  const ControllerProfileModel({
    required this.id,
    required this.name,
    required this.description,
    required this.builtIn,
    this.linkedExecutables = const [],
    this.virtualMode = VirtualControllerMode.xbox360,
    this.virtualRumblePassthrough = true,
    this.competitiveLowLatency = false,
    this.leftStick = const StickTuning(),
    this.rightStick = const StickTuning(),
    this.leftHairTrigger = const HairTriggerTuning(),
    this.rightHairTrigger = const HairTriggerTuning(),
    this.triggerLeft = const TriggerOff(),
    this.triggerRight = const TriggerOff(),
    this.touchpad = const TouchpadMouseConfig(),
    this.gyro = const GyroAimConfig(),
    this.remaps = const [],
    this.leds = const LedSettings(),
    this.audio = const AudioRouteSettings(),
    this.hapticsDsp = const HapticsDspSettings(),
  });

  final String id;
  final String name;
  final String description;
  final bool builtIn;
  final List<String> linkedExecutables;
  final VirtualControllerMode virtualMode;
  final bool virtualRumblePassthrough;
  final bool competitiveLowLatency;
  final StickTuning leftStick;
  final StickTuning rightStick;
  final HairTriggerTuning leftHairTrigger;
  final HairTriggerTuning rightHairTrigger;
  final TriggerSettings triggerLeft;
  final TriggerSettings triggerRight;
  final TouchpadMouseConfig touchpad;
  final GyroAimConfig gyro;
  final List<ButtonRemapEntry> remaps;
  final LedSettings leds;
  final AudioRouteSettings audio;
  final HapticsDspSettings hapticsDsp;

  ControllerProfileModel copyWith({
    String? id,
    String? name,
    String? description,
    bool? builtIn,
    List<String>? linkedExecutables,
    VirtualControllerMode? virtualMode,
    bool? virtualRumblePassthrough,
    bool? competitiveLowLatency,
    StickTuning? leftStick,
    StickTuning? rightStick,
    HairTriggerTuning? leftHairTrigger,
    HairTriggerTuning? rightHairTrigger,
    TriggerSettings? triggerLeft,
    TriggerSettings? triggerRight,
    TouchpadMouseConfig? touchpad,
    GyroAimConfig? gyro,
    List<ButtonRemapEntry>? remaps,
    LedSettings? leds,
    AudioRouteSettings? audio,
    HapticsDspSettings? hapticsDsp,
  }) => ControllerProfileModel(
    id: id ?? this.id,
    name: name ?? this.name,
    description: description ?? this.description,
    builtIn: builtIn ?? this.builtIn,
    linkedExecutables: linkedExecutables ?? this.linkedExecutables,
    virtualMode: virtualMode ?? this.virtualMode,
    virtualRumblePassthrough: virtualRumblePassthrough ?? this.virtualRumblePassthrough,
    competitiveLowLatency: competitiveLowLatency ?? this.competitiveLowLatency,
    leftStick: leftStick ?? this.leftStick,
    rightStick: rightStick ?? this.rightStick,
    leftHairTrigger: leftHairTrigger ?? this.leftHairTrigger,
    rightHairTrigger: rightHairTrigger ?? this.rightHairTrigger,
    triggerLeft: triggerLeft ?? this.triggerLeft,
    triggerRight: triggerRight ?? this.triggerRight,
    touchpad: touchpad ?? this.touchpad,
    gyro: gyro ?? this.gyro,
    remaps: remaps ?? this.remaps,
    leds: leds ?? this.leds,
    audio: audio ?? this.audio,
    hapticsDsp: hapticsDsp ?? this.hapticsDsp,
  );

  factory ControllerProfileModel.fromJson(Map<String, dynamic> j) =>
      ControllerProfileModel(
        id: j['id'] as String? ?? 'default',
        name: j['name'] as String? ?? 'Profile',
        description: j['description'] as String? ?? '',
        builtIn: j['built_in'] as bool? ?? false,
        linkedExecutables: (j['linked_executables'] as List<dynamic>? ?? [])
            .map((e) => e.toString())
            .toList(),
        virtualMode: VirtualControllerMode.fromRustTag(j['virtual_mode'] as String?),
        virtualRumblePassthrough: j['virtual_rumble_passthrough'] as bool? ?? true,
        competitiveLowLatency: j['competitive_low_latency'] as bool? ?? false,
        leftStick: j['left_stick'] is Map<String, dynamic>
            ? StickTuning.fromJson(j['left_stick'] as Map<String, dynamic>)
            : const StickTuning(),
        rightStick: j['right_stick'] is Map<String, dynamic>
            ? StickTuning.fromJson(j['right_stick'] as Map<String, dynamic>)
            : const StickTuning(),
        leftHairTrigger: j['left_hair_trigger'] is Map<String, dynamic>
            ? HairTriggerTuning.fromJson(j['left_hair_trigger'] as Map<String, dynamic>)
            : const HairTriggerTuning(),
        rightHairTrigger: j['right_hair_trigger'] is Map<String, dynamic>
            ? HairTriggerTuning.fromJson(j['right_hair_trigger'] as Map<String, dynamic>)
            : const HairTriggerTuning(),
        triggerLeft: TriggerSettings.fromRustJson(j['trigger_left']),
        triggerRight: TriggerSettings.fromRustJson(j['trigger_right']),
        touchpad: j['touchpad'] is Map<String, dynamic>
            ? TouchpadMouseConfig.fromJson(j['touchpad'] as Map<String, dynamic>)
            : const TouchpadMouseConfig(),
        gyro: j['gyro'] is Map<String, dynamic>
            ? GyroAimConfig.fromJson(j['gyro'] as Map<String, dynamic>)
            : const GyroAimConfig(),
        remaps: (j['remaps'] as List<dynamic>? ?? [])
            .whereType<Map<String, dynamic>>()
            .map(ButtonRemapEntry.fromJson)
            .toList(),
        leds: j['leds'] is Map<String, dynamic>
            ? LedSettings.fromJson(j['leds'] as Map<String, dynamic>)
            : const LedSettings(),
        audio: j['audio'] is Map<String, dynamic>
            ? AudioRouteSettings.fromJson(j['audio'] as Map<String, dynamic>)
            : const AudioRouteSettings(),
        hapticsDsp: j['haptics_dsp'] is Map<String, dynamic>
            ? HapticsDspSettings.fromJson(j['haptics_dsp'] as Map<String, dynamic>)
            : const HapticsDspSettings(),
      );

  Map<String, dynamic> toRustJson() => {
    'id': id,
    'name': name,
    'description': description,
    'built_in': builtIn,
    'linked_executables': linkedExecutables,
    'virtual_mode': virtualMode.rustTag,
    'virtual_rumble_passthrough': virtualRumblePassthrough,
    'competitive_low_latency': competitiveLowLatency,
    'left_stick': leftStick.toRustJson(),
    'right_stick': rightStick.toRustJson(),
    'left_hair_trigger': leftHairTrigger.toRustJson(),
    'right_hair_trigger': rightHairTrigger.toRustJson(),
    'trigger_left': triggerLeft.toRustJson(),
    'trigger_right': triggerRight.toRustJson(),
    'touchpad': touchpad.toRustJson(),
    'gyro': gyro.toRustJson(),
    'remaps': remaps.map((r) => r.toRustJson()).toList(),
    'leds': leds.toRustJson(),
    'audio': audio.toRustJson(),
    'haptics_dsp': hapticsDsp.toRustJson(),
  };

  static List<ControllerProfileModel> fallbackPresets() => const [
    ControllerProfileModel(
      id: 'default',
      name: 'Default Studio',
      description: 'Balanced wireless Xbox 360 output with clean lighting and default controls.',
      builtIn: true,
    ),
    ControllerProfileModel(
      id: 'competitive-fps',
      name: 'Call of Duty Competitive',
      description: 'Minimum-latency wireless Xbox 360 mode, instant hair-triggers, and precision aim curve.',
      builtIn: true,
      linkedExecutables: ['cod.exe', 'modernwarfare.exe', 'blackops6.exe', 'r5apex.exe'],
      virtualMode: VirtualControllerMode.xbox360,
      virtualRumblePassthrough: false,
      competitiveLowLatency: true,
      leftStick: StickTuning(innerDeadzone: 0.03, outerThreshold: 0.96),
      rightStick: StickTuning(innerDeadzone: 0.03, outerThreshold: 0.98, curve: StickCurveKind.dynamic),
      leftHairTrigger: HairTriggerTuning(startThreshold: 0.05, fullPullCeiling: 0.25, instantDigital: true),
      rightHairTrigger: HairTriggerTuning(startThreshold: 0.05, fullPullCeiling: 0.25, instantDigital: true),
      remaps: [
        ButtonRemapEntry(
          input: RemappableInput.muteButton,
          actionKind: 'KeyboardVk',
          vkCode: 0x7C,
        ),
      ],
      leds: LedSettings(r: 0, g: 230, b: 118, brightness: 'Low'),
    ),
    ControllerProfileModel(
      id: 'story-immersive',
      name: 'Story & Haptics',
      description: 'PlayStation 4 wireless persona with weapon triggers and phase-aligned bass haptics.',
      builtIn: true,
      virtualMode: VirtualControllerMode.dualShock4,
      triggerLeft: TriggerContinuous(start: 35, force: 140),
      triggerRight: TriggerWeapon(startZone: 2, endZone: 6, strength: 7),
      leds: LedSettings(r: 59, g: 130, b: 246),
    ),
    ControllerProfileModel(
      id: 'desktop-media',
      name: 'Desktop & Media',
      description: 'Use your controller touchpad as a wireless Windows trackpad with media shortcuts.',
      builtIn: true,
      virtualMode: VirtualControllerMode.nativeOnly,
      virtualRumblePassthrough: false,
      touchpad: TouchpadMouseConfig(mode: TouchpadMode.mouseTrackpad, sensitivity: 1.4),
      remaps: [
        ButtonRemapEntry(input: RemappableInput.muteButton, actionKind: 'MediaKey', mediaKey: 2),
      ],
      leds: LedSettings(r: 168, g: 85, b: 247, brightness: 'Medium'),
    ),
  ];
}

@immutable
class ProfileStoreModel {
  const ProfileStoreModel({
    required this.activeProfileId,
    required this.autoSwitchEnabled,
    required this.profiles,
    this.deviceProfiles = const <String, String>{},
  });

  final String activeProfileId;
  final bool autoSwitchEnabled;
  final List<ControllerProfileModel> profiles;
  final Map<String, String> deviceProfiles;

  ControllerProfileModel get activeProfile => profiles.firstWhere(
    (p) => p.id == activeProfileId,
    orElse: () => profiles.isNotEmpty
        ? profiles.first
        : ControllerProfileModel.fallbackPresets().first,
  );

  ProfileStoreModel copyWith({
    String? activeProfileId,
    bool? autoSwitchEnabled,
    List<ControllerProfileModel>? profiles,
    Map<String, String>? deviceProfiles,
  }) => ProfileStoreModel(
    activeProfileId: activeProfileId ?? this.activeProfileId,
    autoSwitchEnabled: autoSwitchEnabled ?? this.autoSwitchEnabled,
    profiles: profiles ?? this.profiles,
    deviceProfiles: deviceProfiles ?? this.deviceProfiles,
  );

  factory ProfileStoreModel.fromJson(Map<String, dynamic> j) {
    final list = (j['profiles'] as List<dynamic>? ?? [])
        .whereType<Map<String, dynamic>>()
        .map(ControllerProfileModel.fromJson)
        .toList();
    final safeList = list.isEmpty ? ControllerProfileModel.fallbackPresets() : list;
    final rawBindings = j['device_profiles'];
    final bindings = <String, String>{};
    if (rawBindings is Map<String, dynamic>) {
      for (final e in rawBindings.entries) {
        if (e.value is String) {
          bindings[e.key] = e.value as String;
        }
      }
    }
    return ProfileStoreModel(
      activeProfileId: j['active_profile_id'] as String? ?? safeList.first.id,
      autoSwitchEnabled: j['auto_switch_enabled'] as bool? ?? true,
      profiles: safeList,
      deviceProfiles: bindings,
    );
  }

  static ProfileStoreModel fallback() => ProfileStoreModel(
    activeProfileId: 'default',
    autoSwitchEnabled: true,
    profiles: ControllerProfileModel.fallbackPresets(),
  );
}

@immutable
class HidHideStatusModel {
  const HidHideStatusModel({
    this.installed = false,
    this.busy = false,
    this.active = false,
    this.inverseWhitelist = false,
    this.selfWhitelisted = false,
    this.selfNtPath = '',
    this.cloakedDevices = const [],
    this.lastError,
  });

  final bool installed;
  /// True when `\\.\HidHide` exists (driver installed) but another app holds its single exclusive handle.
  final bool busy;
  final bool active;
  final bool inverseWhitelist;
  final bool selfWhitelisted;
  final String selfNtPath;
  final List<String> cloakedDevices;
  final String? lastError;

  HidHideStatusModel copyWith({
    bool? installed,
    bool? busy,
    bool? active,
    bool? inverseWhitelist,
    bool? selfWhitelisted,
    String? selfNtPath,
    List<String>? cloakedDevices,
    String? lastError,
    bool clearLastError = false,
  }) => HidHideStatusModel(
    installed: installed ?? this.installed,
    busy: busy ?? this.busy,
    active: active ?? this.active,
    inverseWhitelist: inverseWhitelist ?? this.inverseWhitelist,
    selfWhitelisted: selfWhitelisted ?? this.selfWhitelisted,
    selfNtPath: selfNtPath ?? this.selfNtPath,
    cloakedDevices: cloakedDevices ?? this.cloakedDevices,
    lastError: clearLastError ? null : (lastError ?? this.lastError),
  );

  factory HidHideStatusModel.fromJson(Map<String, dynamic> j) => HidHideStatusModel(
    installed: j['installed'] as bool? ?? false,
    busy: j['busy'] as bool? ?? false,
    active: j['active'] as bool? ?? false,
    inverseWhitelist: j['inverse_whitelist'] as bool? ?? false,
    selfWhitelisted: j['self_whitelisted'] as bool? ?? false,
    selfNtPath: j['self_nt_path'] as String? ?? '',
    cloakedDevices: (j['cloaked_devices'] as List<dynamic>? ?? [])
        .map((e) => e.toString())
        .toList(),
    lastError: j['last_error'] as String?,
  );
}

@immutable
class DriverEnvModel {
  const DriverEnvModel({
    this.osBuild = 0,
    this.processLoopbackSupported = false,
    this.vigemInstalled = false,
    this.duocontrollerInstalled = false,
    this.hidhide = const HidHideStatusModel(),
  });

  final int osBuild;
  final bool processLoopbackSupported;
  final bool vigemInstalled;
  final bool duocontrollerInstalled;
  final HidHideStatusModel hidhide;

  factory DriverEnvModel.fromJson(Map<String, dynamic> j) => DriverEnvModel(
    osBuild: (j['os_build'] as num?)?.toInt() ?? 0,
    processLoopbackSupported: j['process_loopback_supported'] as bool? ?? false,
    vigemInstalled: j['vigem_installed'] as bool? ?? false,
    duocontrollerInstalled: j['duocontroller_installed'] as bool? ?? false,
    hidhide: j['hidhide'] is Map<String, dynamic>
        ? HidHideStatusModel.fromJson(j['hidhide'] as Map<String, dynamic>)
        : const HidHideStatusModel(),
  );
}
