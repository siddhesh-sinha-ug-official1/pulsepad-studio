import 'package:flutter/foundation.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';

enum ControllerModel {
  unknown(0, 'Unknown Controller', false, false, false),
  dualShock4V1(1, 'DualShock 4 (v1)', true, false, false),
  dualShock4V2(2, 'DualShock 4 (v2)', true, false, false),
  dualShock4Dongle(3, 'DualShock 4 (Sony Dongle)', true, false, false),
  dualSense(4, 'DualSense Wireless Controller', false, true, false),
  dualSenseEdge(5, 'DualSense Edge', false, true, false),
  xboxOne(6, 'Xbox One Wireless Controller', false, false, true),
  xboxSeries(7, 'Xbox Series X|S Controller', false, false, true),
  xbox360(8, 'Xbox 360 Controller', false, false, true);

  const ControllerModel(
    this.code,
    this.label,
    this.isDs4,
    this.isDualSense,
    this.isXbox,
  );
  final int code;
  final String label;
  final bool isDs4;
  final bool isDualSense;
  final bool isXbox;

  bool get isSony => isDs4 || isDualSense;

  String get shortLabel => switch (this) {
    ControllerModel.dualShock4V1 ||
    ControllerModel.dualShock4V2 ||
    ControllerModel.dualShock4Dongle => 'DS4',
    ControllerModel.dualSense => 'DualSense',
    ControllerModel.dualSenseEdge => 'DualSense Edge',
    ControllerModel.xboxOne => 'Xbox One',
    ControllerModel.xboxSeries => 'Xbox Series',
    ControllerModel.xbox360 => 'Xbox 360',
    ControllerModel.unknown => 'Controller',
  };

  int get touchpadMaxX => isSony ? 1919 : 0;
  int get touchpadMaxY => isDs4 ? 942 : (isDualSense ? 1079 : 0);

  static ControllerModel fromCode(int code) => values.firstWhere(
    (m) => m.code == code,
    orElse: () => ControllerModel.unknown,
  );
}

enum ControllerTransport {
  unknown(0, 'Unknown'),
  usb(1, 'USB Wired'),
  bluetooth(2, 'Bluetooth');

  const ControllerTransport(this.code, this.label);
  final int code;
  final String label;

  static ControllerTransport fromCode(int code) => values.firstWhere(
    (t) => t.code == code,
    orElse: () => ControllerTransport.unknown,
  );
}

enum AudioErrorCode {
  ok(0, 'OK'),
  endpointLost(1, 'Audio Output Disconnected'),
  targetPidExited(2, 'Captured App Closed'),
  initFailed(3, 'Audio Capture Unavailable'),
  hidWriteError(4, 'Wireless Audio Write Interrupted'),
  feedbackLoopBlocked(5, 'Audio Mirror Blocked (Feedback Loop)'),
  btRadioBudgetFull(6, 'Bluetooth Audio Limit Reached (Max 8 Wireless Streams)'),
  xinputBusFull(7, 'Windows XInput Full (4/4 Lanes Used — Use PS4 or Native)');

  const AudioErrorCode(this.code, this.label);
  final int code;
  final String label;

  static AudioErrorCode fromCode(int code) => values.firstWhere(
    (e) => e.code == code,
    orElse: () => AudioErrorCode.ok,
  );
}

enum CapabilityLevel {
  unsupported('Unsupported'),
  experimental('Experimental'),
  verified('Verified');

  const CapabilityLevel(this.label);
  final String label;

  bool get isSupported => this != CapabilityLevel.unsupported;
}

@immutable
class CapabilityMatrix {
  const CapabilityMatrix({
    required this.btSpeakerAudio,
    required this.btHeadsetJackAudio,
    required this.usbAudioRouting,
    required this.usbSplitAudio,
    required this.btVoiceCoilHaptics,
    required this.ermBassRumble,
    required this.adaptiveTriggers,
    required this.hardwareMuteButton,
    required this.playerLeds5Dot,
    required this.lightbarRgb,
    required this.ds4Flash,
    required this.touchpad2Finger,
    required this.calibratedImu6Axis,
    required this.supportsVirtualXbox360,
  });

  final CapabilityLevel btSpeakerAudio;
  final CapabilityLevel btHeadsetJackAudio;
  final CapabilityLevel usbAudioRouting;
  final CapabilityLevel usbSplitAudio;
  final CapabilityLevel btVoiceCoilHaptics;
  final CapabilityLevel ermBassRumble;
  final CapabilityLevel adaptiveTriggers;
  final CapabilityLevel hardwareMuteButton;
  final CapabilityLevel playerLeds5Dot;
  final CapabilityLevel lightbarRgb;
  final CapabilityLevel ds4Flash;
  final CapabilityLevel touchpad2Finger;
  final CapabilityLevel calibratedImu6Axis;
  final CapabilityLevel supportsVirtualXbox360;

  bool get hasAnyAudio =>
      btSpeakerAudio.isSupported ||
      btHeadsetJackAudio.isSupported ||
      usbAudioRouting.isSupported;

  bool get hasAnyLighting =>
      lightbarRgb.isSupported ||
      playerLeds5Dot.isSupported ||
      ds4Flash.isSupported;

  static CapabilityMatrix forDevice(
    ControllerModel model,
    ControllerTransport transport,
  ) {
    if (model == ControllerModel.dualSense &&
        transport == ControllerTransport.bluetooth) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.verified,
        btHeadsetJackAudio: CapabilityLevel.verified,
        usbAudioRouting: CapabilityLevel.unsupported,
        usbSplitAudio: CapabilityLevel.unsupported,
        btVoiceCoilHaptics: CapabilityLevel.verified,
        ermBassRumble: CapabilityLevel.unsupported,
        adaptiveTriggers: CapabilityLevel.verified,
        hardwareMuteButton: CapabilityLevel.verified,
        playerLeds5Dot: CapabilityLevel.verified,
        lightbarRgb: CapabilityLevel.verified,
        ds4Flash: CapabilityLevel.unsupported,
        touchpad2Finger: CapabilityLevel.verified,
        calibratedImu6Axis: CapabilityLevel.verified,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model == ControllerModel.dualSense &&
        transport == ControllerTransport.usb) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.unsupported,
        btHeadsetJackAudio: CapabilityLevel.unsupported,
        usbAudioRouting: CapabilityLevel.verified,
        usbSplitAudio: CapabilityLevel.verified,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.unsupported,
        adaptiveTriggers: CapabilityLevel.verified,
        hardwareMuteButton: CapabilityLevel.verified,
        playerLeds5Dot: CapabilityLevel.verified,
        lightbarRgb: CapabilityLevel.verified,
        ds4Flash: CapabilityLevel.unsupported,
        touchpad2Finger: CapabilityLevel.verified,
        calibratedImu6Axis: CapabilityLevel.verified,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model == ControllerModel.dualSenseEdge &&
        transport == ControllerTransport.bluetooth) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.experimental,
        btHeadsetJackAudio: CapabilityLevel.experimental,
        usbAudioRouting: CapabilityLevel.unsupported,
        usbSplitAudio: CapabilityLevel.unsupported,
        btVoiceCoilHaptics: CapabilityLevel.experimental,
        ermBassRumble: CapabilityLevel.unsupported,
        adaptiveTriggers: CapabilityLevel.experimental,
        hardwareMuteButton: CapabilityLevel.experimental,
        playerLeds5Dot: CapabilityLevel.experimental,
        lightbarRgb: CapabilityLevel.experimental,
        ds4Flash: CapabilityLevel.unsupported,
        touchpad2Finger: CapabilityLevel.experimental,
        calibratedImu6Axis: CapabilityLevel.experimental,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model == ControllerModel.dualSenseEdge &&
        transport == ControllerTransport.usb) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.unsupported,
        btHeadsetJackAudio: CapabilityLevel.unsupported,
        usbAudioRouting: CapabilityLevel.experimental,
        usbSplitAudio: CapabilityLevel.experimental,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.unsupported,
        adaptiveTriggers: CapabilityLevel.experimental,
        hardwareMuteButton: CapabilityLevel.experimental,
        playerLeds5Dot: CapabilityLevel.experimental,
        lightbarRgb: CapabilityLevel.experimental,
        ds4Flash: CapabilityLevel.unsupported,
        touchpad2Finger: CapabilityLevel.experimental,
        calibratedImu6Axis: CapabilityLevel.experimental,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model.isDs4 && transport == ControllerTransport.bluetooth) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.verified,
        btHeadsetJackAudio: CapabilityLevel.verified,
        usbAudioRouting: CapabilityLevel.unsupported,
        usbSplitAudio: CapabilityLevel.unsupported,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.verified,
        adaptiveTriggers: CapabilityLevel.unsupported,
        hardwareMuteButton: CapabilityLevel.unsupported,
        playerLeds5Dot: CapabilityLevel.unsupported,
        lightbarRgb: CapabilityLevel.verified,
        ds4Flash: CapabilityLevel.verified,
        touchpad2Finger: CapabilityLevel.verified,
        calibratedImu6Axis: CapabilityLevel.verified,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if ((model == ControllerModel.dualShock4V2 ||
            model == ControllerModel.dualShock4Dongle) &&
        transport == ControllerTransport.usb) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.unsupported,
        btHeadsetJackAudio: CapabilityLevel.unsupported,
        usbAudioRouting: CapabilityLevel.verified,
        usbSplitAudio: CapabilityLevel.verified,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.verified,
        adaptiveTriggers: CapabilityLevel.unsupported,
        hardwareMuteButton: CapabilityLevel.unsupported,
        playerLeds5Dot: CapabilityLevel.unsupported,
        lightbarRgb: CapabilityLevel.verified,
        ds4Flash: CapabilityLevel.verified,
        touchpad2Finger: CapabilityLevel.verified,
        calibratedImu6Axis: CapabilityLevel.verified,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model == ControllerModel.dualShock4V1 &&
        transport == ControllerTransport.usb) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.unsupported,
        btHeadsetJackAudio: CapabilityLevel.unsupported,
        usbAudioRouting: CapabilityLevel.unsupported,
        usbSplitAudio: CapabilityLevel.unsupported,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.verified,
        adaptiveTriggers: CapabilityLevel.unsupported,
        hardwareMuteButton: CapabilityLevel.unsupported,
        playerLeds5Dot: CapabilityLevel.unsupported,
        lightbarRgb: CapabilityLevel.verified,
        ds4Flash: CapabilityLevel.verified,
        touchpad2Finger: CapabilityLevel.verified,
        calibratedImu6Axis: CapabilityLevel.verified,
        supportsVirtualXbox360: CapabilityLevel.verified,
      );
    }
    if (model.isXbox) {
      return const CapabilityMatrix(
        btSpeakerAudio: CapabilityLevel.unsupported,
        btHeadsetJackAudio: CapabilityLevel.unsupported,
        usbAudioRouting: CapabilityLevel.unsupported,
        usbSplitAudio: CapabilityLevel.unsupported,
        btVoiceCoilHaptics: CapabilityLevel.unsupported,
        ermBassRumble: CapabilityLevel.verified,
        adaptiveTriggers: CapabilityLevel.unsupported,
        hardwareMuteButton: CapabilityLevel.unsupported,
        playerLeds5Dot: CapabilityLevel.unsupported,
        lightbarRgb: CapabilityLevel.unsupported,
        ds4Flash: CapabilityLevel.unsupported,
        touchpad2Finger: CapabilityLevel.unsupported,
        calibratedImu6Axis: CapabilityLevel.unsupported,
        supportsVirtualXbox360: CapabilityLevel.unsupported,
      );
    }
    return const CapabilityMatrix(
      btSpeakerAudio: CapabilityLevel.unsupported,
      btHeadsetJackAudio: CapabilityLevel.unsupported,
      usbAudioRouting: CapabilityLevel.unsupported,
      usbSplitAudio: CapabilityLevel.unsupported,
      btVoiceCoilHaptics: CapabilityLevel.unsupported,
      ermBassRumble: CapabilityLevel.unsupported,
      adaptiveTriggers: CapabilityLevel.unsupported,
      hardwareMuteButton: CapabilityLevel.unsupported,
      playerLeds5Dot: CapabilityLevel.unsupported,
      lightbarRgb: CapabilityLevel.unsupported,
      ds4Flash: CapabilityLevel.unsupported,
      touchpad2Finger: CapabilityLevel.unsupported,
      calibratedImu6Axis: CapabilityLevel.unsupported,
      supportsVirtualXbox360: CapabilityLevel.unsupported,
    );
  }
}

abstract final class ControllerButtons {
  static const int dpadUp = 1 << 0;
  static const int dpadDown = 1 << 1;
  static const int dpadLeft = 1 << 2;
  static const int dpadRight = 1 << 3;
  static const int square = 1 << 4;
  static const int cross = 1 << 5;
  static const int circle = 1 << 6;
  static const int triangle = 1 << 7;
  static const int l1 = 1 << 8;
  static const int r1 = 1 << 9;
  static const int l2Digital = 1 << 10;
  static const int r2Digital = 1 << 11;
  static const int shareCreate = 1 << 12;
  static const int options = 1 << 13;
  static const int l3 = 1 << 14;
  static const int r3 = 1 << 15;
  static const int ps = 1 << 16;
  static const int touchpadClick = 1 << 17;
  static const int muteButton = 1 << 18;
  static const int edgeFnL = 1 << 19;
  static const int edgeFnR = 1 << 20;
  static const int edgeBlp = 1 << 21;
  static const int edgeBrp = 1 << 22;
  static const int xboxShare = 1 << 23;
}

abstract final class JackFlags {
  static const int headphonesPlugged = 1 << 0;
  static const int externalMicPlugged = 1 << 1;
  static const int usbCablePower = 1 << 2;
  static const int extPortConnected = 1 << 3;
  static const int hwMuteLatched = 1 << 4;
}

@immutable
class TouchPoint {
  const TouchPoint({
    required this.active,
    required this.trackingId,
    required this.x,
    required this.y,
  });

  final bool active;
  final int trackingId;
  final int x;
  final int y;

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is TouchPoint &&
          other.active == active &&
          other.trackingId == trackingId &&
          other.x == x &&
          other.y == y;

  @override
  int get hashCode => Object.hash(active, trackingId, x, y);
}

@immutable
class ControllerSlotSnapshot {
  const ControllerSlotSnapshot({
    required this.slotIndex,
    required this.active,
    required this.generationId,
    required this.model,
    required this.transport,
    required this.fullExtendedMode,
    required this.deviceName,
    required this.btMac,
    required this.batteryPct,
    required this.chargingState,
    required this.jackFlags,
    required this.competingHandle,
    required this.competingProcess,
    required this.audioStreamingLive,
    required this.activeAudioDest,
    required this.buttons,
    required this.lx,
    required this.ly,
    required this.rx,
    required this.ry,
    required this.l2,
    required this.r2,
    required this.gyroDps,
    required this.accelG,
    required this.touches,
    required this.p50WriteUs,
    required this.p95WriteUs,
    required this.droppedTx,
    required this.droppedRxCrc,
    required this.rxHz,
    required this.asrcPpm,
    required this.hapticRmsL,
    required this.hapticRmsR,
    required this.fftBands,
    this.virtualOutputMode = VirtualControllerMode.nativeOnly,
    this.virtualOutputConnected = false,
    this.virtualLaneNumber = 0,
    this.hidhideCloaked = false,
    this.gameRumbleL = 0,
    this.gameRumbleR = 0,
    this.audioErrorCode = AudioErrorCode.ok,
    this.activeProfileId = 'default',
    this.activeProfileName = 'Default Studio',
  });

  final int slotIndex;
  final bool active;
  final int generationId;
  final ControllerModel model;
  final ControllerTransport transport;
  final bool fullExtendedMode;
  final String deviceName;
  final List<int> btMac;
  final int batteryPct;
  final int chargingState;
  final int jackFlags;
  final bool competingHandle;
  final String competingProcess;
  final bool audioStreamingLive;
  final int activeAudioDest;
  final int buttons;
  final int lx;
  final int ly;
  final int rx;
  final int ry;
  final int l2;
  final int r2;
  final List<double> gyroDps;
  final List<double> accelG;
  final List<TouchPoint> touches;
  final int p50WriteUs;
  final int p95WriteUs;
  final int droppedTx;
  final int droppedRxCrc;
  final int rxHz;
  final double asrcPpm;
  final double hapticRmsL;
  final double hapticRmsR;
  final List<double> fftBands;
  final VirtualControllerMode virtualOutputMode;
  final bool virtualOutputConnected;
  /// 1-based OS output bus lane (`1..=4` XInput `X1..X4`, `1..=8` Virtual DS4 `DS1..DS8`, `0` Native/Off).
  final int virtualLaneNumber;
  final bool hidhideCloaked;
  final int gameRumbleL;
  final int gameRumbleR;
  final AudioErrorCode audioErrorCode;
  final String activeProfileId;
  final String activeProfileName;

  bool get headphonesPlugged => (jackFlags & JackFlags.headphonesPlugged) != 0;
  bool get externalMicPlugged =>
      (jackFlags & JackFlags.externalMicPlugged) != 0;
  bool get hwMuteLatched => (jackFlags & JackFlags.hwMuteLatched) != 0;
  bool get isCharging => chargingState == 1;

  int get effectiveLaneNumber =>
      virtualLaneNumber > 0 ? virtualLaneNumber : (virtualOutputConnected ? 1 : 0);

  /// Human-readable OS Output Bus badge (`X1..X4`, `DS1..DS8`, `XInput Full`, or `Native`).
  String get outputBusBadge {
    if (audioErrorCode == AudioErrorCode.xinputBusFull) {
      return 'XInput Full';
    }
    if (model.isXbox && virtualOutputMode == VirtualControllerMode.nativeOnly) {
      final lane = effectiveLaneNumber;
      return lane > 0 ? 'X$lane' : 'XInput';
    }
    return switch (virtualOutputMode) {
      VirtualControllerMode.xbox360 =>
        effectiveLaneNumber > 0 ? 'X$effectiveLaneNumber' : 'Xbox 360',
      VirtualControllerMode.dualShock4 =>
        effectiveLaneNumber > 0 ? 'DS$effectiveLaneNumber' : 'PS4',
      VirtualControllerMode.nativeOnly => 'Native',
    };
  }

  /// Concise player slot prefix (`P1..P8`).
  String get padLabel => 'P${slotIndex + 1}';

  String get macFormatted => btMac
      .map((b) => b.toRadixString(16).padLeft(2, '0').toUpperCase())
      .join(':');

  CapabilityMatrix get capabilities =>
      CapabilityMatrix.forDevice(model, transport);

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is ControllerSlotSnapshot &&
          other.slotIndex == slotIndex &&
          other.active == active &&
          other.generationId == generationId &&
          other.model == model &&
          other.transport == transport &&
          other.fullExtendedMode == fullExtendedMode &&
          other.deviceName == deviceName &&
          listEquals(other.btMac, btMac) &&
          other.batteryPct == batteryPct &&
          other.chargingState == chargingState &&
          other.jackFlags == jackFlags &&
          other.competingHandle == competingHandle &&
          other.competingProcess == competingProcess &&
          other.audioStreamingLive == audioStreamingLive &&
          other.activeAudioDest == activeAudioDest &&
          other.buttons == buttons &&
          other.lx == lx &&
          other.ly == ly &&
          other.rx == rx &&
          other.ry == ry &&
          other.l2 == l2 &&
          other.r2 == r2 &&
          listEquals(other.gyroDps, gyroDps) &&
          listEquals(other.accelG, accelG) &&
          listEquals(other.touches, touches) &&
          other.p50WriteUs == p50WriteUs &&
          other.p95WriteUs == p95WriteUs &&
          other.droppedTx == droppedTx &&
          other.droppedRxCrc == droppedRxCrc &&
          other.rxHz == rxHz &&
          other.asrcPpm == asrcPpm &&
          other.hapticRmsL == hapticRmsL &&
          other.hapticRmsR == hapticRmsR &&
          listEquals(other.fftBands, fftBands) &&
          other.virtualOutputMode == virtualOutputMode &&
          other.virtualOutputConnected == virtualOutputConnected &&
          other.virtualLaneNumber == virtualLaneNumber &&
          other.hidhideCloaked == hidhideCloaked &&
          other.gameRumbleL == gameRumbleL &&
          other.gameRumbleR == gameRumbleR &&
          other.audioErrorCode == audioErrorCode &&
          other.activeProfileId == activeProfileId &&
          other.activeProfileName == activeProfileName;

  @override
  int get hashCode => Object.hash(
    slotIndex,
    active,
    generationId,
    model,
    transport,
    buttons,
    lx,
    ly,
    rx,
    ry,
    l2,
    r2,
    batteryPct,
    jackFlags,
    audioErrorCode,
    activeProfileId,
  );
}

@immutable
class EngineSnapshot {
  const EngineSnapshot({
    required this.abiVersion,
    required this.osBuild,
    required this.processLoopbackSupported,
    required this.emergencyStopActive,
    required this.dsuRunning,
    required this.cuebusRunning,
    required this.dsuSubscribers,
    required this.activeControllerCount,
    required this.lastBtStatus,
    required this.slots,
    this.vigemInstalled = false,
    this.hidhideInstalled = false,
    this.hidhideActive = false,
    this.hidhideSelfWhitelisted = false,
    this.autoSwitchEnabled = true,
    this.hidhideBusy = false,
    this.duocontrollerInstalled = false,
    this.hidhideRecoveryPending = false,
    this.profilesCorruptRecovered = false,
    this.structuralSeq = 0,
    this.audioTopologySeq = 0,
    this.btAudioActiveCount = 0,
    this.xinputBusUsedCount = 0,
    this.foregroundExe = '',
  });

  final int abiVersion;
  final int osBuild;
  final bool processLoopbackSupported;
  final bool emergencyStopActive;
  final bool dsuRunning;
  final bool cuebusRunning;
  final int dsuSubscribers;
  final int activeControllerCount;
  final String lastBtStatus;
  final List<ControllerSlotSnapshot> slots;
  final bool vigemInstalled;
  final bool hidhideInstalled;
  final bool hidhideActive;
  final bool hidhideSelfWhitelisted;
  final bool autoSwitchEnabled;
  final bool hidhideBusy;
  final bool duocontrollerInstalled;
  final bool hidhideRecoveryPending;
  final bool profilesCorruptRecovered;
  final int structuralSeq;
  final int audioTopologySeq;
  final int btAudioActiveCount;
  final int xinputBusUsedCount;
  final String foregroundExe;

  static const EngineSnapshot empty = EngineSnapshot(
    abiVersion: 4,
    osBuild: 0,
    processLoopbackSupported: false,
    emergencyStopActive: false,
    dsuRunning: false,
    cuebusRunning: false,
    dsuSubscribers: 0,
    activeControllerCount: 0,
    lastBtStatus: 'Ready',
    slots: [],
  );

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is EngineSnapshot &&
          other.abiVersion == abiVersion &&
          other.osBuild == osBuild &&
          other.processLoopbackSupported == processLoopbackSupported &&
          other.emergencyStopActive == emergencyStopActive &&
          other.dsuRunning == dsuRunning &&
          other.cuebusRunning == cuebusRunning &&
          other.dsuSubscribers == dsuSubscribers &&
          other.activeControllerCount == activeControllerCount &&
          other.lastBtStatus == lastBtStatus &&
          other.vigemInstalled == vigemInstalled &&
          other.hidhideInstalled == hidhideInstalled &&
          other.hidhideActive == hidhideActive &&
          other.hidhideSelfWhitelisted == hidhideSelfWhitelisted &&
          other.autoSwitchEnabled == autoSwitchEnabled &&
          other.hidhideBusy == hidhideBusy &&
          other.duocontrollerInstalled == duocontrollerInstalled &&
          other.hidhideRecoveryPending == hidhideRecoveryPending &&
          other.profilesCorruptRecovered == profilesCorruptRecovered &&
          other.structuralSeq == structuralSeq &&
          other.audioTopologySeq == audioTopologySeq &&
          other.btAudioActiveCount == btAudioActiveCount &&
          other.xinputBusUsedCount == xinputBusUsedCount &&
          other.foregroundExe == foregroundExe &&
          listEquals(other.slots, slots);

  @override
  int get hashCode => Object.hash(
    abiVersion,
    osBuild,
    emergencyStopActive,
    activeControllerCount,
    structuralSeq,
    lastBtStatus,
    foregroundExe,
    Object.hashAll(slots),
  );
}

@immutable
class BtCandidate {
  const BtCandidate({
    required this.mac,
    required this.macText,
    required this.name,
    required this.connected,
    required this.remembered,
    required this.authenticated,
  });

  final List<int> mac;
  final String macText;
  final String name;
  final bool connected;
  final bool remembered;
  final bool authenticated;

  factory BtCandidate.fromJson(Map<String, dynamic> json) {
    final rawMac = (json['mac'] as List<dynamic>).map((e) => e as int).toList();
    return BtCandidate(
      mac: rawMac,
      macText: json['mac_text'] as String? ?? '',
      name: json['name'] as String? ?? 'Bluetooth Controller',
      connected: json['connected'] as bool? ?? false,
      remembered: json['remembered'] as bool? ?? false,
      authenticated: json['authenticated'] as bool? ?? false,
    );
  }
}

@immutable
class AudioEndpointInfo {
  const AudioEndpointInfo({
    required this.id,
    required this.name,
    required this.isDefault,
    required this.isAmbientSilentSink,
    required this.isSonyControllerUsb,
    this.sinkTag = '',
    this.containerId,
  });

  final String id;
  final String name;
  final bool isDefault;
  final bool isAmbientSilentSink;
  final bool isSonyControllerUsb;
  final String sinkTag;
  final String? containerId;

  factory AudioEndpointInfo.fromJson(Map<String, dynamic> json) =>
      AudioEndpointInfo(
        id: json['id'] as String? ?? '',
        name: json['name'] as String? ?? 'Audio Device',
        isDefault: json['is_default'] as bool? ?? false,
        isAmbientSilentSink: json['is_ambient_silent_sink'] as bool? ?? false,
        isSonyControllerUsb: json['is_sony_controller_usb'] as bool? ?? false,
        sinkTag: json['sink_tag'] as String? ?? '',
        containerId: json['container_id'] as String?,
      );
}

@immutable
class AudioAppSession {
  const AudioAppSession({
    required this.pid,
    required this.exeName,
    required this.isActive,
  });

  final int pid;
  final String exeName;
  final bool isActive;

  factory AudioAppSession.fromJson(Map<String, dynamic> json) => AudioAppSession(
    pid: json['pid'] as int? ?? 0,
    exeName: json['exe_name'] as String? ?? 'Unknown',
    isActive: json['is_active'] as bool? ?? false,
  );
}

@immutable
class AudioTopology {
  const AudioTopology({
    required this.osBuild,
    required this.processLoopbackSupported,
    required this.endpoints,
    required this.sessions,
  });

  final int osBuild;
  final bool processLoopbackSupported;
  final List<AudioEndpointInfo> endpoints;
  final List<AudioAppSession> sessions;

  static const AudioTopology empty = AudioTopology(
    osBuild: 0,
    processLoopbackSupported: false,
    endpoints: [],
    sessions: [],
  );

  factory AudioTopology.fromJson(Map<String, dynamic> json) {
    final eps = (json['endpoints'] as List<dynamic>? ?? [])
        .map((e) => AudioEndpointInfo.fromJson(e as Map<String, dynamic>))
        .toList();
    final sess = (json['sessions'] as List<dynamic>? ?? [])
        .map((e) => AudioAppSession.fromJson(e as Map<String, dynamic>))
        .toList();
    return AudioTopology(
      osBuild: json['os_build'] as int? ?? 0,
      processLoopbackSupported:
          json['process_loopback_supported'] as bool? ?? false,
      endpoints: eps,
      sessions: sess,
    );
  }
}

/// Editable UI audio routing state matching Rust `AudioRoutingConfig`.
@immutable
class AudioRouteSettings {
  const AudioRouteSettings({
    this.route = 'Off',
    this.speakerVolumePct = 80,
    this.headphoneVolumePct = 75,
    this.micVolumePct = 75,
    this.headphoneBalance = 0,
    this.speakerPreamp = 2,
    this.targetPid = 0,
    this.sourceEndpointId,
    this.usbWasapiMirror = false,
    this.ds5Cadence = 'Cadence10667Us',
    this.ds5Contract = 'DualSenseClient',
    this.ds4AudioPollMs = 4,
    this.ds4IdleDisarmSecs = 45,
    this.muteBehavior = 'Ps5DefaultShortLong',
  });

  final String route;
  final int speakerVolumePct;
  final int headphoneVolumePct;
  final int micVolumePct;
  final int headphoneBalance;
  final int speakerPreamp;
  final int targetPid;
  final String? sourceEndpointId;
  final bool usbWasapiMirror;
  final String ds5Cadence;
  final String ds5Contract;
  final int ds4AudioPollMs;
  final int ds4IdleDisarmSecs;
  final String muteBehavior;

  AudioRouteSettings copyWith({
    String? route,
    int? speakerVolumePct,
    int? headphoneVolumePct,
    int? micVolumePct,
    int? headphoneBalance,
    int? speakerPreamp,
    int? targetPid,
    String? sourceEndpointId,
    bool clearSourceEndpoint = false,
    bool? usbWasapiMirror,
    String? ds5Cadence,
    String? ds5Contract,
    int? ds4AudioPollMs,
    int? ds4IdleDisarmSecs,
    String? muteBehavior,
  }) => AudioRouteSettings(
    route: route ?? this.route,
    speakerVolumePct: speakerVolumePct ?? this.speakerVolumePct,
    headphoneVolumePct: headphoneVolumePct ?? this.headphoneVolumePct,
    micVolumePct: micVolumePct ?? this.micVolumePct,
    headphoneBalance: headphoneBalance ?? this.headphoneBalance,
    speakerPreamp: speakerPreamp ?? this.speakerPreamp,
    targetPid: targetPid ?? this.targetPid,
    sourceEndpointId: clearSourceEndpoint
        ? null
        : (sourceEndpointId ?? this.sourceEndpointId),
    usbWasapiMirror: usbWasapiMirror ?? this.usbWasapiMirror,
    ds5Cadence: ds5Cadence ?? this.ds5Cadence,
    ds5Contract: ds5Contract ?? this.ds5Contract,
    ds4AudioPollMs: ds4AudioPollMs ?? this.ds4AudioPollMs,
    ds4IdleDisarmSecs: ds4IdleDisarmSecs ?? this.ds4IdleDisarmSecs,
    muteBehavior: muteBehavior ?? this.muteBehavior,
  );

  factory AudioRouteSettings.fromJson(Map<String, dynamic> j) =>
      AudioRouteSettings(
        route: j['route'] as String? ?? 'Off',
        speakerVolumePct: (j['speaker_volume_pct'] as num?)?.toInt() ?? 80,
        headphoneVolumePct: (j['headphone_volume_pct'] as num?)?.toInt() ?? 75,
        micVolumePct: (j['mic_volume_pct'] as num?)?.toInt() ?? 75,
        headphoneBalance: (j['headphone_balance'] as num?)?.toInt() ?? 0,
        speakerPreamp: (j['speaker_preamp'] as num?)?.toInt() ?? 2,
        targetPid: (j['target_pid'] as num?)?.toInt() ?? 0,
        sourceEndpointId: j['source_endpoint_id'] as String?,
        usbWasapiMirror: j['usb_wasapi_mirror'] as bool? ?? false,
        ds5Cadence: j['ds5_cadence'] as String? ?? 'Cadence10667Us',
        ds5Contract: j['ds5_contract'] as String? ?? 'DualSenseClient',
        ds4AudioPollMs: (j['ds4_audio_poll_ms'] as num?)?.toInt() ?? 4,
        ds4IdleDisarmSecs: (j['ds4_idle_disarm_secs'] as num?)?.toInt() ?? 45,
        muteBehavior: j['mute_behavior'] as String? ?? 'Ps5DefaultShortLong',
      );

  Map<String, dynamic> toRustJson() => {
    'route': route,
    'speaker_volume_pct': speakerVolumePct.clamp(0, 100),
    'headphone_volume_pct': headphoneVolumePct.clamp(0, 100),
    'mic_volume_pct': micVolumePct.clamp(0, 100),
    'headphone_balance': headphoneBalance.clamp(-100, 100),
    'speaker_preamp': speakerPreamp.clamp(0, 7),
    'target_pid': 0, // Ephemeral PID is sent strictly via set_session_target_pid
    'source_endpoint_id': sourceEndpointId,
    'usb_wasapi_mirror': usbWasapiMirror,
    'ds5_cadence': ds5Cadence,
    'ds5_contract': ds5Contract,
    'ds4_audio_poll_ms': ds4AudioPollMs.clamp(4, 16),
    'ds4_idle_disarm_secs': ds4IdleDisarmSecs.clamp(0, 3600),
    'mute_behavior': muteBehavior,
  };
}

/// Editable UI Bass-to-Haptics & Hardware Actuator state matching Rust `HapticsDspConfig`.
@immutable
class HapticsDspSettings {
  const HapticsDspSettings({
    this.mixPolicy = 'MixPreserveNative',
    this.subBassGain = 1.0,
    this.kickGain = 0.85,
    this.intensityCeiling = 0.80,
    this.harmonicFold = 0.35,
    this.phaseDelayMs = 8.0,
    this.enableTpdfDither = true,
    this.rumbleStrengthPct = 100,
    this.ds5HapticPowerReduction = 0,
    this.ds5TriggerPowerReduction = 0,
    this.ds5HapticLpf = false,
    this.ds5ImprovedRumble = true,
  });

  final String mixPolicy;
  final double subBassGain;
  final double kickGain;
  final double intensityCeiling;
  final double harmonicFold;
  final double phaseDelayMs;
  final bool enableTpdfDither;
  final int rumbleStrengthPct;
  final int ds5HapticPowerReduction;
  final int ds5TriggerPowerReduction;
  final bool ds5HapticLpf;
  final bool ds5ImprovedRumble;

  HapticsDspSettings copyWith({
    String? mixPolicy,
    double? subBassGain,
    double? kickGain,
    double? intensityCeiling,
    double? harmonicFold,
    double? phaseDelayMs,
    bool? enableTpdfDither,
    int? rumbleStrengthPct,
    int? ds5HapticPowerReduction,
    int? ds5TriggerPowerReduction,
    bool? ds5HapticLpf,
    bool? ds5ImprovedRumble,
  }) => HapticsDspSettings(
    mixPolicy: mixPolicy ?? this.mixPolicy,
    subBassGain: subBassGain ?? this.subBassGain,
    kickGain: kickGain ?? this.kickGain,
    intensityCeiling: intensityCeiling ?? this.intensityCeiling,
    harmonicFold: harmonicFold ?? this.harmonicFold,
    phaseDelayMs: phaseDelayMs ?? this.phaseDelayMs,
    enableTpdfDither: enableTpdfDither ?? this.enableTpdfDither,
    rumbleStrengthPct: rumbleStrengthPct ?? this.rumbleStrengthPct,
    ds5HapticPowerReduction:
        ds5HapticPowerReduction ?? this.ds5HapticPowerReduction,
    ds5TriggerPowerReduction:
        ds5TriggerPowerReduction ?? this.ds5TriggerPowerReduction,
    ds5HapticLpf: ds5HapticLpf ?? this.ds5HapticLpf,
    ds5ImprovedRumble: ds5ImprovedRumble ?? this.ds5ImprovedRumble,
  );

  factory HapticsDspSettings.fromJson(Map<String, dynamic> j) =>
      HapticsDspSettings(
        mixPolicy: j['mix_policy'] as String? ?? 'MixPreserveNative',
        subBassGain: (j['sub_bass_gain'] as num?)?.toDouble() ?? 1.0,
        kickGain: (j['kick_gain'] as num?)?.toDouble() ?? 0.85,
        intensityCeiling: (j['intensity_ceiling'] as num?)?.toDouble() ?? 0.80,
        harmonicFold: (j['harmonic_fold'] as num?)?.toDouble() ?? 0.35,
        phaseDelayMs: (j['phase_delay_ms'] as num?)?.toDouble() ?? 8.0,
        enableTpdfDither: j['enable_tpdf_dither'] as bool? ?? true,
        rumbleStrengthPct:
            ((j['rumble_strength_pct'] as num?)?.toInt() ?? 100).clamp(0, 100),
        ds5HapticPowerReduction:
            ((j['ds5_haptic_power_reduction'] as num?)?.toInt() ?? 0)
                .clamp(0, 7),
        ds5TriggerPowerReduction:
            ((j['ds5_trigger_power_reduction'] as num?)?.toInt() ?? 0)
                .clamp(0, 7),
        ds5HapticLpf: j['ds5_haptic_lpf'] as bool? ?? false,
        ds5ImprovedRumble: j['ds5_improved_rumble'] as bool? ?? true,
      );

  Map<String, dynamic> toRustJson() => {
    'mix_policy': mixPolicy,
    'sub_bass_gain': subBassGain,
    'kick_gain': kickGain,
    'intensity_ceiling': intensityCeiling,
    'harmonic_fold': harmonicFold,
    'phase_delay_ms': phaseDelayMs,
    'enable_tpdf_dither': enableTpdfDither,
    'rumble_strength_pct': rumbleStrengthPct.clamp(0, 100),
    'ds5_haptic_power_reduction': ds5HapticPowerReduction.clamp(0, 7),
    'ds5_trigger_power_reduction': ds5TriggerPowerReduction.clamp(0, 7),
    'ds5_haptic_lpf': ds5HapticLpf,
    'ds5_improved_rumble': ds5ImprovedRumble,
  };
}

/// Plain-English adaptive trigger presets editable in the UI (all 11 verified DualSense firmware modes).
enum TriggerPresetKind {
  off('Off', '0x05', 'No resistance - standard free trigger'),
  continuous(
    'Continuous Resistance',
    '0x01',
    'Steady weight from your chosen pull point',
  ),
  section('Trigger Wall', '0x02', 'Resistance band with a crisp break'),
  vibration('Rapid Pulse', '0x06', 'Rhythmic vibration while held down'),
  slopeFeedback(
    'Progressive Ramp',
    '0x21',
    'Resistance builds smoothly across zones as you squeeze',
  ),
  multiZoneFeedback(
    'Custom 10-Zone Resistance',
    '0x21',
    'Sculpt exact motor force independently across all 10 trigger zones',
  ),
  bow('Bow Draw & Snap', '0x22', 'Tension builds then snaps forward'),
  galloping('Dual-Beat Pulse', '0x23', 'Alternating rhythmic kick sensation'),
  weapon('Rifle Breakpoint', '0x25', 'Crisp semi-auto trigger wall & release'),
  multiZoneVibration(
    'Custom 10-Zone Vibration',
    '0x26',
    'Dial exact vibration amplitude independently across all 10 zones',
  ),
  machine('Machine Gun', '0x27', 'Heavy oscillating recoil vibration');

  const TriggerPresetKind(this.label, this.technicalCode, this.description);
  final String label;
  final String technicalCode;
  final String description;

  TriggerSettings createDefault() => switch (this) {
    TriggerPresetKind.off => const TriggerOff(),
    TriggerPresetKind.continuous => const TriggerContinuous(
      start: 40,
      force: 180,
    ),
    TriggerPresetKind.section => const TriggerSection(
      start: 40,
      end: 180,
      force: 200,
    ),
    TriggerPresetKind.vibration => const TriggerVibration(
      frequency: 18,
      force: 180,
      start: 40,
    ),
    TriggerPresetKind.slopeFeedback => const TriggerSlopeFeedback(
      startZone: 1,
      endZone: 8,
      startStrength: 2,
      endStrength: 8,
    ),
    TriggerPresetKind.multiZoneFeedback => const TriggerMultiZoneFeedback(
      zones: [0, 1, 2, 4, 6, 7, 8, 6, 3, 1],
    ),
    TriggerPresetKind.bow => const TriggerBow(
      startZone: 2,
      endZone: 6,
      strength: 6,
      snapForce: 4,
    ),
    TriggerPresetKind.galloping => const TriggerGalloping(
      startZone: 1,
      endZone: 8,
      firstFoot: 2,
      secondFoot: 5,
      frequency: 16,
    ),
    TriggerPresetKind.weapon => const TriggerWeapon(
      startZone: 2,
      endZone: 6,
      strength: 7,
    ),
    TriggerPresetKind.multiZoneVibration => const TriggerMultiZoneVibration(
      amplitudes: [0, 0, 2, 4, 6, 7, 8, 8, 5, 3],
      frequency: 24,
    ),
    TriggerPresetKind.machine => const TriggerMachine(
      startZone: 1,
      endZone: 8,
      amplitudeA: 3,
      amplitudeB: 7,
      frequency: 20,
      period: 4,
    ),
  };
}

/// Lossless 11-variant Dart 3 sealed hierarchy mirroring Rust `TriggerEffectConfig` 1:1.
@immutable
sealed class TriggerSettings {
  const TriggerSettings();

  TriggerPresetKind? get editablePresetKind => switch (this) {
    TriggerOff() => TriggerPresetKind.off,
    TriggerContinuous() => TriggerPresetKind.continuous,
    TriggerSection() => TriggerPresetKind.section,
    TriggerVibration() => TriggerPresetKind.vibration,
    TriggerSlopeFeedback() => TriggerPresetKind.slopeFeedback,
    TriggerMultiZoneFeedback() => TriggerPresetKind.multiZoneFeedback,
    TriggerBow() => TriggerPresetKind.bow,
    TriggerGalloping() => TriggerPresetKind.galloping,
    TriggerWeapon() => TriggerPresetKind.weapon,
    TriggerMultiZoneVibration() => TriggerPresetKind.multiZoneVibration,
    TriggerMachine() => TriggerPresetKind.machine,
  };

  bool get isCustom10Zone => false;

  Object toRustJson();

  static TriggerSettings fromRustJson(Object? raw) {
    if (raw == null || raw == 'Off') return const TriggerOff();
    if (raw is Map<String, dynamic>) {
      if (raw['Continuous'] is Map<String, dynamic>) {
        final m = raw['Continuous'] as Map<String, dynamic>;
        return TriggerContinuous(
          start: ((m['start'] as num?)?.toInt() ?? 40).clamp(0, 255),
          force: ((m['force'] as num?)?.toInt() ?? 180).clamp(0, 255),
        );
      }
      if (raw['Section'] is Map<String, dynamic>) {
        final m = raw['Section'] as Map<String, dynamic>;
        final s = ((m['start'] as num?)?.toInt() ?? 40).clamp(0, 255);
        final e = ((m['end'] as num?)?.toInt() ?? 180).clamp(s, 255);
        return TriggerSection(
          start: s,
          end: e,
          force: ((m['force'] as num?)?.toInt() ?? 200).clamp(0, 255),
        );
      }
      if (raw['Vibration'] is Map<String, dynamic>) {
        final m = raw['Vibration'] as Map<String, dynamic>;
        return TriggerVibration(
          frequency: ((m['frequency'] as num?)?.toInt() ?? 18).clamp(0, 255),
          force: ((m['force'] as num?)?.toInt() ?? 180).clamp(0, 255),
          start: ((m['start'] as num?)?.toInt() ?? 40).clamp(0, 255),
        );
      }
      if (raw['MultiZoneFeedback'] is Map<String, dynamic>) {
        final m = raw['MultiZoneFeedback'] as Map<String, dynamic>;
        return TriggerMultiZoneFeedback(
          zones: _parseTenZones(m['zones']),
        );
      }
      if (raw['SlopeFeedback'] is Map<String, dynamic>) {
        final m = raw['SlopeFeedback'] as Map<String, dynamic>;
        final sz = ((m['start_zone'] as num?)?.toInt() ?? 1).clamp(0, 8);
        final ez = ((m['end_zone'] as num?)?.toInt() ?? 8).clamp(sz + 1, 9);
        return TriggerSlopeFeedback(
          startZone: sz,
          endZone: ez,
          startStrength: ((m['start_strength'] as num?)?.toInt() ?? 2).clamp(
            1,
            8,
          ),
          endStrength: ((m['end_strength'] as num?)?.toInt() ?? 8).clamp(1, 8),
        );
      }
      if (raw['Bow'] is Map<String, dynamic>) {
        final m = raw['Bow'] as Map<String, dynamic>;
        final sz = ((m['start_zone'] as num?)?.toInt() ?? 2).clamp(0, 7);
        final ez = ((m['end_zone'] as num?)?.toInt() ?? 6).clamp(sz + 1, 8);
        return TriggerBow(
          startZone: sz,
          endZone: ez,
          strength: ((m['strength'] as num?)?.toInt() ?? 6).clamp(1, 8),
          snapForce: ((m['snap_force'] as num?)?.toInt() ?? 4).clamp(1, 8),
        );
      }
      if (raw['Galloping'] is Map<String, dynamic>) {
        final m = raw['Galloping'] as Map<String, dynamic>;
        final sz = ((m['start_zone'] as num?)?.toInt() ?? 1).clamp(0, 7);
        final ez = ((m['end_zone'] as num?)?.toInt() ?? 8).clamp(sz + 1, 9);
        final f1 = ((m['first_foot'] as num?)?.toInt() ?? 2).clamp(0, 6);
        final f2 = ((m['second_foot'] as num?)?.toInt() ?? 5).clamp(f1 + 1, 7);
        return TriggerGalloping(
          startZone: sz,
          endZone: ez,
          firstFoot: f1,
          secondFoot: f2,
          frequency: ((m['frequency'] as num?)?.toInt() ?? 16).clamp(1, 255),
        );
      }
      if (raw['Weapon'] is Map<String, dynamic>) {
        final m = raw['Weapon'] as Map<String, dynamic>;
        final sz = ((m['start_zone'] as num?)?.toInt() ?? 2).clamp(2, 7);
        final ez = ((m['end_zone'] as num?)?.toInt() ?? 6).clamp(sz + 1, 8);
        return TriggerWeapon(
          startZone: sz,
          endZone: ez,
          strength: ((m['strength'] as num?)?.toInt() ?? 7).clamp(1, 8),
        );
      }
      if (raw['MultiZoneVibration'] is Map<String, dynamic>) {
        final m = raw['MultiZoneVibration'] as Map<String, dynamic>;
        return TriggerMultiZoneVibration(
          amplitudes: _parseTenZones(m['amplitudes']),
          frequency: ((m['frequency'] as num?)?.toInt() ?? 20).clamp(1, 255),
        );
      }
      if (raw['Machine'] is Map<String, dynamic>) {
        final m = raw['Machine'] as Map<String, dynamic>;
        final sz = ((m['start_zone'] as num?)?.toInt() ?? 1).clamp(1, 8);
        final ez = ((m['end_zone'] as num?)?.toInt() ?? 8).clamp(sz + 1, 9);
        return TriggerMachine(
          startZone: sz,
          endZone: ez,
          amplitudeA: ((m['amplitude_a'] as num?)?.toInt() ?? 3).clamp(0, 7),
          amplitudeB: ((m['amplitude_b'] as num?)?.toInt() ?? 7).clamp(0, 7),
          frequency: ((m['frequency'] as num?)?.toInt() ?? 20).clamp(1, 255),
          period: ((m['period'] as num?)?.toInt() ?? 4).clamp(1, 255),
        );
      }
    }
    return const TriggerOff();
  }

  static List<int> _parseTenZones(Object? raw) {
    final out = List<int>.filled(10, 0);
    if (raw is List) {
      for (var i = 0; i < 10 && i < raw.length; i++) {
        out[i] = ((raw[i] as num?)?.toInt() ?? 0).clamp(0, 8);
      }
    }
    return out;
  }
}

final class TriggerOff extends TriggerSettings {
  const TriggerOff();

  @override
  Object toRustJson() => 'Off';

  @override
  bool operator ==(Object other) => other is TriggerOff;

  @override
  int get hashCode => 0x05;
}

final class TriggerContinuous extends TriggerSettings {
  const TriggerContinuous({required this.start, required this.force});

  final int start; // 0..255
  final int force; // 0..255

  TriggerContinuous copyWith({int? start, int? force}) =>
      TriggerContinuous(start: start ?? this.start, force: force ?? this.force);

  @override
  Object toRustJson() => {
    'Continuous': {'start': start.clamp(0, 255), 'force': force.clamp(0, 255)},
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerContinuous && other.start == start && other.force == force;

  @override
  int get hashCode => Object.hash(0x01, start, force);
}

final class TriggerSection extends TriggerSettings {
  const TriggerSection({
    required this.start,
    required this.end,
    required this.force,
  });

  final int start; // 0..255
  final int end; // start..255
  final int force; // 0..255

  TriggerSection copyWith({int? start, int? end, int? force}) {
    final s = (start ?? this.start).clamp(0, 254);
    final e = (end ?? this.end).clamp(s + 1, 255);
    return TriggerSection(start: s, end: e, force: force ?? this.force);
  }

  @override
  Object toRustJson() => {
    'Section': {
      'start': start.clamp(0, 255),
      'end': end.clamp(start, 255),
      'force': force.clamp(0, 255),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerSection &&
      other.start == start &&
      other.end == end &&
      other.force == force;

  @override
  int get hashCode => Object.hash(0x02, start, end, force);
}

final class TriggerVibration extends TriggerSettings {
  const TriggerVibration({
    required this.frequency,
    required this.force,
    required this.start,
  });

  final int frequency; // 0..255
  final int force; // 0..255
  final int start; // 0..255

  TriggerVibration copyWith({int? frequency, int? force, int? start}) =>
      TriggerVibration(
        frequency: frequency ?? this.frequency,
        force: force ?? this.force,
        start: start ?? this.start,
      );

  @override
  Object toRustJson() => {
    'Vibration': {
      'frequency': frequency.clamp(0, 255),
      'force': force.clamp(0, 255),
      'start': start.clamp(0, 255),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerVibration &&
      other.frequency == frequency &&
      other.force == force &&
      other.start == start;

  @override
  int get hashCode => Object.hash(0x06, frequency, force, start);
}

final class TriggerMultiZoneFeedback extends TriggerSettings {
  const TriggerMultiZoneFeedback({required this.zones});

  final List<int> zones; // 10 values, each 0..8

  TriggerMultiZoneFeedback copyWithZone(int index, int strength) {
    final next = List<int>.from(zones.take(10));
    while (next.length < 10) {
      next.add(0);
    }
    if (index >= 0 && index < 10) {
      next[index] = strength.clamp(0, 8);
    }
    return TriggerMultiZoneFeedback(zones: next);
  }

  @override
  Object toRustJson() => {
    'MultiZoneFeedback': {'zones': zones.take(10).toList()},
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerMultiZoneFeedback && listEquals(other.zones, zones);

  @override
  int get hashCode => Object.hash(0x21, Object.hashAll(zones));
}

final class TriggerSlopeFeedback extends TriggerSettings {
  const TriggerSlopeFeedback({
    required this.startZone,
    required this.endZone,
    required this.startStrength,
    required this.endStrength,
  });

  final int startZone; // 0..8
  final int endZone; // startZone+1..9
  final int startStrength; // 1..8
  final int endStrength; // 1..8

  TriggerSlopeFeedback copyWith({
    int? startZone,
    int? endZone,
    int? startStrength,
    int? endStrength,
  }) {
    final sz = (startZone ?? this.startZone).clamp(0, 8);
    final ez = (endZone ?? this.endZone).clamp(sz + 1, 9);
    return TriggerSlopeFeedback(
      startZone: sz,
      endZone: ez,
      startStrength: (startStrength ?? this.startStrength).clamp(1, 8),
      endStrength: (endStrength ?? this.endStrength).clamp(1, 8),
    );
  }

  @override
  Object toRustJson() => {
    'SlopeFeedback': {
      'start_zone': startZone.clamp(0, 8),
      'end_zone': endZone.clamp(startZone + 1, 9),
      'start_strength': startStrength.clamp(1, 8),
      'end_strength': endStrength.clamp(1, 8),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerSlopeFeedback &&
      other.startZone == startZone &&
      other.endZone == endZone &&
      other.startStrength == startStrength &&
      other.endStrength == endStrength;

  @override
  int get hashCode =>
      Object.hash(0x121, startZone, endZone, startStrength, endStrength);
}

final class TriggerBow extends TriggerSettings {
  const TriggerBow({
    required this.startZone,
    required this.endZone,
    required this.strength,
    required this.snapForce,
  });

  final int startZone; // 0..7
  final int endZone; // startZone+1..8
  final int strength; // 1..8
  final int snapForce; // 1..8

  TriggerBow copyWith({
    int? startZone,
    int? endZone,
    int? strength,
    int? snapForce,
  }) {
    final sz = (startZone ?? this.startZone).clamp(0, 7);
    final ez = (endZone ?? this.endZone).clamp(sz + 1, 8);
    return TriggerBow(
      startZone: sz,
      endZone: ez,
      strength: (strength ?? this.strength).clamp(1, 8),
      snapForce: (snapForce ?? this.snapForce).clamp(1, 8),
    );
  }

  @override
  Object toRustJson() => {
    'Bow': {
      'start_zone': startZone.clamp(0, 7),
      'end_zone': endZone.clamp(startZone + 1, 8),
      'strength': strength.clamp(1, 8),
      'snap_force': snapForce.clamp(1, 8),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerBow &&
      other.startZone == startZone &&
      other.endZone == endZone &&
      other.strength == strength &&
      other.snapForce == snapForce;

  @override
  int get hashCode => Object.hash(0x22, startZone, endZone, strength, snapForce);
}

final class TriggerGalloping extends TriggerSettings {
  const TriggerGalloping({
    required this.startZone,
    required this.endZone,
    required this.firstFoot,
    required this.secondFoot,
    required this.frequency,
  });

  final int startZone; // 0..7
  final int endZone; // startZone+1..9
  final int firstFoot; // 0..6
  final int secondFoot; // firstFoot+1..7
  final int frequency; // 1..255

  TriggerGalloping copyWith({
    int? startZone,
    int? endZone,
    int? firstFoot,
    int? secondFoot,
    int? frequency,
  }) {
    final sz = (startZone ?? this.startZone).clamp(0, 7);
    final ez = (endZone ?? this.endZone).clamp(sz + 1, 9);
    final f1 = (firstFoot ?? this.firstFoot).clamp(0, 6);
    final f2 = (secondFoot ?? this.secondFoot).clamp(f1 + 1, 7);
    return TriggerGalloping(
      startZone: sz,
      endZone: ez,
      firstFoot: f1,
      secondFoot: f2,
      frequency: (frequency ?? this.frequency).clamp(1, 255),
    );
  }

  @override
  Object toRustJson() => {
    'Galloping': {
      'start_zone': startZone.clamp(0, 7),
      'end_zone': endZone.clamp(startZone + 1, 9),
      'first_foot': firstFoot.clamp(0, 6),
      'second_foot': secondFoot.clamp(firstFoot + 1, 7),
      'frequency': frequency.clamp(1, 255),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerGalloping &&
      other.startZone == startZone &&
      other.endZone == endZone &&
      other.firstFoot == firstFoot &&
      other.secondFoot == secondFoot &&
      other.frequency == frequency;

  @override
  int get hashCode =>
      Object.hash(0x23, startZone, endZone, firstFoot, secondFoot, frequency);
}

final class TriggerWeapon extends TriggerSettings {
  const TriggerWeapon({
    required this.startZone,
    required this.endZone,
    required this.strength,
  });

  final int startZone; // 2..7
  final int endZone; // startZone+1..8
  final int strength; // 1..8

  TriggerWeapon copyWith({int? startZone, int? endZone, int? strength}) {
    final sz = (startZone ?? this.startZone).clamp(2, 7);
    final ez = (endZone ?? this.endZone).clamp(sz + 1, 8);
    return TriggerWeapon(
      startZone: sz,
      endZone: ez,
      strength: (strength ?? this.strength).clamp(1, 8),
    );
  }

  @override
  Object toRustJson() => {
    'Weapon': {
      'start_zone': startZone.clamp(2, 7),
      'end_zone': endZone.clamp(startZone + 1, 8),
      'strength': strength.clamp(1, 8),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerWeapon &&
      other.startZone == startZone &&
      other.endZone == endZone &&
      other.strength == strength;

  @override
  int get hashCode => Object.hash(0x25, startZone, endZone, strength);
}

final class TriggerMultiZoneVibration extends TriggerSettings {
  const TriggerMultiZoneVibration({
    required this.amplitudes,
    required this.frequency,
  });

  final List<int> amplitudes; // 10 values, each 0..8
  final int frequency; // 1..255

  TriggerMultiZoneVibration copyWith({List<int>? amplitudes, int? frequency}) =>
      TriggerMultiZoneVibration(
        amplitudes: amplitudes ?? this.amplitudes,
        frequency: (frequency ?? this.frequency).clamp(1, 255),
      );

  TriggerMultiZoneVibration copyWithZone(int index, int amp) {
    final next = List<int>.from(amplitudes.take(10));
    while (next.length < 10) {
      next.add(0);
    }
    if (index >= 0 && index < 10) {
      next[index] = amp.clamp(0, 8);
    }
    return TriggerMultiZoneVibration(amplitudes: next, frequency: frequency);
  }

  @override
  Object toRustJson() => {
    'MultiZoneVibration': {
      'amplitudes': amplitudes.take(10).toList(),
      'frequency': frequency.clamp(1, 255),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerMultiZoneVibration &&
      other.frequency == frequency &&
      listEquals(other.amplitudes, amplitudes);

  @override
  int get hashCode => Object.hash(0x26, frequency, Object.hashAll(amplitudes));
}

final class TriggerMachine extends TriggerSettings {
  const TriggerMachine({
    required this.startZone,
    required this.endZone,
    required this.amplitudeA,
    required this.amplitudeB,
    required this.frequency,
    required this.period,
  });

  final int startZone; // 1..8
  final int endZone; // startZone+1..9
  final int amplitudeA; // 0..7
  final int amplitudeB; // 0..7
  final int frequency; // 1..255
  final int period; // 1..255

  TriggerMachine copyWith({
    int? startZone,
    int? endZone,
    int? amplitudeA,
    int? amplitudeB,
    int? frequency,
    int? period,
  }) {
    final sz = (startZone ?? this.startZone).clamp(1, 8);
    final ez = (endZone ?? this.endZone).clamp(sz + 1, 9);
    return TriggerMachine(
      startZone: sz,
      endZone: ez,
      amplitudeA: (amplitudeA ?? this.amplitudeA).clamp(0, 7),
      amplitudeB: (amplitudeB ?? this.amplitudeB).clamp(0, 7),
      frequency: (frequency ?? this.frequency).clamp(1, 255),
      period: (period ?? this.period).clamp(1, 255),
    );
  }

  @override
  Object toRustJson() => {
    'Machine': {
      'start_zone': startZone.clamp(1, 8),
      'end_zone': endZone.clamp(startZone + 1, 9),
      'amplitude_a': amplitudeA.clamp(0, 7),
      'amplitude_b': amplitudeB.clamp(0, 7),
      'frequency': frequency.clamp(1, 255),
      'period': period.clamp(1, 255),
    },
  };

  @override
  bool operator ==(Object other) =>
      other is TriggerMachine &&
      other.startZone == startZone &&
      other.endZone == endZone &&
      other.amplitudeA == amplitudeA &&
      other.amplitudeB == amplitudeB &&
      other.frequency == frequency &&
      other.period == period;

  @override
  int get hashCode => Object.hash(
    0x27,
    startZone,
    endZone,
    amplitudeA,
    amplitudeB,
    frequency,
    period,
  );
}

/// Dynamic lightbar animation effect supported across BOTH DualSense/Edge and DualShock 4.
enum LightbarEffect {
  solid('Solid', 'Solid Glow', 'Static color with zero extra controller traffic'),
  flash(
    'Flash',
    'Flash / Blink',
    'Custom on/off pulse (hardware timer on DS4; monotonic host timer on DualSense)',
  ),
  breathe('Breathe', 'Breathe', 'Smooth cosine breathing pulse of your chosen color'),
  rainbow('Rainbow', 'Rainbow Cycle', 'Smooth continuous color spectrum loop'),
  batteryMeter(
    'BatteryMeter',
    'Battery Meter',
    'Live battery health glow (Emerald -> Cyan -> Amber -> Pulsing Red)',
  ),
  audioReactive(
    'AudioReactive',
    'Audio Reactive',
    'Pulses live in sync with controller bass & haptic energy',
  );

  const LightbarEffect(this.rustTag, this.label, this.description);
  final String rustTag;
  final String label;
  final String description;

  static LightbarEffect fromRustTag(String? tag) => values.firstWhere(
    (e) => e.rustTag == tag,
    orElse: () => LightbarEffect.solid,
  );
}

@immutable
class LedSettings {
  const LedSettings({
    this.r = 0,
    this.g = 184,
    this.b = 255,
    this.effect = 'Solid',
    this.effectSpeed = 5,
    this.allowGameLightbar = true,
    this.ds4FlashOn = 0,
    this.ds4FlashOff = 0,
    this.brightness = 'High',
    this.playerLedMask = 0x04,
    this.muteLed = 'Off',
  });

  final int r;
  final int g;
  final int b;
  final String effect;
  final int effectSpeed;
  final bool allowGameLightbar;
  final int ds4FlashOn;
  final int ds4FlashOff;
  final String brightness;
  final int playerLedMask;
  final String muteLed;

  bool get instantPlayerLedSnap => (playerLedMask & 0x20) != 0;

  LedSettings copyWith({
    int? r,
    int? g,
    int? b,
    String? effect,
    int? effectSpeed,
    bool? allowGameLightbar,
    int? ds4FlashOn,
    int? ds4FlashOff,
    String? brightness,
    int? playerLedMask,
    String? muteLed,
  }) => LedSettings(
    r: r ?? this.r,
    g: g ?? this.g,
    b: b ?? this.b,
    effect: effect ?? this.effect,
    effectSpeed: effectSpeed ?? this.effectSpeed,
    allowGameLightbar: allowGameLightbar ?? this.allowGameLightbar,
    ds4FlashOn: ds4FlashOn ?? this.ds4FlashOn,
    ds4FlashOff: ds4FlashOff ?? this.ds4FlashOff,
    brightness: brightness ?? this.brightness,
    playerLedMask: playerLedMask ?? this.playerLedMask,
    muteLed: muteLed ?? this.muteLed,
  );

  factory LedSettings.fromJson(Map<String, dynamic> j) => LedSettings(
    r: (j['r'] as num?)?.toInt() ?? 0,
    g: (j['g'] as num?)?.toInt() ?? 184,
    b: (j['b'] as num?)?.toInt() ?? 255,
    effect: j['effect'] as String? ?? 'Solid',
    effectSpeed: ((j['effect_speed'] as num?)?.toInt() ?? 5).clamp(1, 10),
    allowGameLightbar: j['allow_game_lightbar'] as bool? ?? true,
    ds4FlashOn: (j['ds4_flash_on'] as num?)?.toInt() ?? 0,
    ds4FlashOff: (j['ds4_flash_off'] as num?)?.toInt() ?? 0,
    brightness: j['brightness'] as String? ?? 'High',
    playerLedMask: (j['player_led_mask'] as num?)?.toInt() ?? 0x04,
    muteLed: j['mute_led'] as String? ?? 'Off',
  );

  Map<String, dynamic> toRustJson() => {
    'r': r,
    'g': g,
    'b': b,
    'effect': effect,
    'effect_speed': effectSpeed.clamp(1, 10),
    'allow_game_lightbar': allowGameLightbar,
    'ds4_flash_on': ds4FlashOn,
    'ds4_flash_off': ds4FlashOff,
    'brightness': brightness,
    'player_led_mask': playerLedMask,
    'mute_led': muteLed,
  };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is LedSettings &&
          other.r == r &&
          other.g == g &&
          other.b == b &&
          other.effect == effect &&
          other.effectSpeed == effectSpeed &&
          other.allowGameLightbar == allowGameLightbar &&
          other.ds4FlashOn == ds4FlashOn &&
          other.ds4FlashOff == ds4FlashOff &&
          other.brightness == brightness &&
          other.playerLedMask == playerLedMask &&
          other.muteLed == muteLed;

  @override
  int get hashCode => Object.hash(
    r,
    g,
    b,
    effect,
    effectSpeed,
    allowGameLightbar,
    ds4FlashOn,
    ds4FlashOff,
    brightness,
    playerLedMask,
    muteLed,
  );
}
