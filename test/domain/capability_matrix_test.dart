import 'package:flutter_test/flutter_test.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';

void main() {
  group('CapabilityMatrix & Domain Models', () {
    test('DualSense Bluetooth vs USB capabilities are strictly separated', () {
      final bt = CapabilityMatrix.forDevice(
        ControllerModel.dualSense,
        ControllerTransport.bluetooth,
      );
      expect(bt.btSpeakerAudio, CapabilityLevel.verified);
      expect(bt.btHeadsetJackAudio, CapabilityLevel.verified);
      expect(bt.usbAudioRouting, CapabilityLevel.unsupported);
      expect(bt.adaptiveTriggers, CapabilityLevel.verified);
      expect(bt.touchpad2Finger, CapabilityLevel.verified);
      expect(bt.calibratedImu6Axis, CapabilityLevel.verified);
      expect(bt.lightbarRgb, CapabilityLevel.verified);

      final usb = CapabilityMatrix.forDevice(
        ControllerModel.dualSense,
        ControllerTransport.usb,
      );
      expect(usb.btSpeakerAudio, CapabilityLevel.unsupported);
      expect(usb.usbAudioRouting, CapabilityLevel.verified);
      expect(usb.usbSplitAudio, CapabilityLevel.verified);
      expect(usb.adaptiveTriggers, CapabilityLevel.verified);
    });

    test('DualSense Edge capabilities respect transport cleanly', () {
      final bt = CapabilityMatrix.forDevice(
        ControllerModel.dualSenseEdge,
        ControllerTransport.bluetooth,
      );
      expect(bt.btSpeakerAudio, CapabilityLevel.experimental);
      expect(bt.usbAudioRouting, CapabilityLevel.unsupported);

      final usb = CapabilityMatrix.forDevice(
        ControllerModel.dualSenseEdge,
        ControllerTransport.usb,
      );
      expect(usb.btSpeakerAudio, CapabilityLevel.unsupported);
      expect(usb.usbAudioRouting, CapabilityLevel.experimental);
    });

    test('DS4 v1 USB rejects UAC routing while DS4 v2 BT supports verified audio', () {
      final v1Usb = CapabilityMatrix.forDevice(
        ControllerModel.dualShock4V1,
        ControllerTransport.usb,
      );
      expect(v1Usb.usbAudioRouting, CapabilityLevel.unsupported);
      expect(v1Usb.ds4Flash, CapabilityLevel.verified);

      final v2Bt = CapabilityMatrix.forDevice(
        ControllerModel.dualShock4V2,
        ControllerTransport.bluetooth,
      );
      expect(v2Bt.btSpeakerAudio, CapabilityLevel.verified);
      expect(v2Bt.adaptiveTriggers, CapabilityLevel.unsupported);
      expect(v2Bt.ermBassRumble, CapabilityLevel.verified);
    });

    test('Physical Xbox models gate out Sony-only controls and enable ERM bass rumble', () {
      for (final model in const [
        ControllerModel.xboxOne,
        ControllerModel.xboxSeries,
        ControllerModel.xbox360,
      ]) {
        expect(model.isXbox, isTrue);
        expect(model.touchpadMaxX, 0);
        expect(model.touchpadMaxY, 0);
        final caps = CapabilityMatrix.forDevice(
          model,
          ControllerTransport.bluetooth,
        );
        expect(caps.hasAnyAudio, isFalse);
        expect(caps.hasAnyLighting, isFalse);
        expect(caps.touchpad2Finger, CapabilityLevel.unsupported);
        expect(caps.calibratedImu6Axis, CapabilityLevel.unsupported);
        expect(caps.adaptiveTriggers, CapabilityLevel.unsupported);
        expect(caps.supportsVirtualXbox360, CapabilityLevel.unsupported);
        expect(caps.ermBassRumble, CapabilityLevel.verified);
      }
    });

    test('TriggerPresetKind uses plain-English labels without hex codes', () {
      for (final kind in TriggerPresetKind.values) {
        expect(
          kind.label.contains('0x'),
          isFalse,
          reason: '${kind.label} leaked hex',
        );
        expect(kind.technicalCode.startsWith('0x'), isTrue);
      }
    });

    test('All 11 sealed TriggerSettings variants roundtrip Rust JSON losslessly', () {
      const variants = <TriggerSettings>[
        TriggerOff(),
        TriggerContinuous(start: 30, force: 180),
        TriggerSection(start: 40, end: 160, force: 200),
        TriggerVibration(frequency: 45, force: 150, start: 20),
        TriggerMultiZoneFeedback(zones: [0, 1, 2, 3, 4, 5, 6, 7, 8, 8]),
        TriggerSlopeFeedback(
          startZone: 1,
          endZone: 8,
          startStrength: 2,
          endStrength: 8,
        ),
        TriggerBow(startZone: 2, endZone: 7, strength: 6, snapForce: 4),
        TriggerGalloping(
          startZone: 1,
          endZone: 8,
          firstFoot: 2,
          secondFoot: 5,
          frequency: 20,
        ),
        TriggerWeapon(startZone: 2, endZone: 6, strength: 7),
        TriggerMultiZoneVibration(
          amplitudes: [0, 2, 4, 6, 8, 8, 6, 4, 2, 0],
          frequency: 35,
        ),
        TriggerMachine(
          startZone: 1,
          endZone: 8,
          amplitudeA: 3,
          amplitudeB: 7,
          frequency: 30,
          period: 4,
        ),
      ];

      expect(variants.length, 11);
      for (final orig in variants) {
        final raw = orig.toRustJson();
        final decoded = TriggerSettings.fromRustJson(raw);
        expect(decoded, equals(orig), reason: 'Roundtrip drift on $orig');
      }
    });

    test('StickTuning evaluates deadzone, anti-deadzone, and monotonic curves', () {
      const tuning = StickTuning(
        innerDeadzone: 0.10,
        outerThreshold: 0.95,
        antiDeadzone: 0.05,
        curve: StickCurveKind.dynamic,
      );
      expect(tuning.evaluateMagnitude(0.05), 0.0);
      final mid = tuning.evaluateMagnitude(0.5);
      final hi = tuning.evaluateMagnitude(0.95);
      expect(mid, greaterThan(0.05));
      expect(mid, lessThan(hi));
      expect(hi, closeTo(1.0, 1e-4));
    });

    test('ControllerProfileModel roundtrips cleanly including hardware registers & lightbar effects', () {
      final orig = ControllerProfileModel.fallbackPresets()[1].copyWith(
        audio: const AudioRouteSettings(
          route: 'UsbSplitBoth',
          micVolumePct: 90,
          headphoneBalance: -25,
          usbWasapiMirror: true,
          targetPid: 9999,
        ),
        hapticsDsp: const HapticsDspSettings(
          rumbleStrengthPct: 85,
          ds5HapticPowerReduction: 2,
          ds5TriggerPowerReduction: 3,
          ds5HapticLpf: true,
          ds5ImprovedRumble: false,
        ),
        leds: const LedSettings(
          r: 255,
          g: 60,
          b: 120,
          effect: 'Flash',
          effectSpeed: 8,
          allowGameLightbar: false,
          ds4FlashOn: 30,
          ds4FlashOff: 20,
          playerLedMask: 0x24, // Center dot + instant snap bit 0x20
        ),
        triggerLeft: const TriggerMultiZoneFeedback(
          zones: [1, 2, 3, 4, 5, 6, 7, 8, 8, 8],
        ),
      );
      final json = orig.toRustJson();
      final decoded = ControllerProfileModel.fromJson(json);
      expect(decoded.id, orig.id);
      expect(decoded.name, orig.name);
      expect(decoded.virtualMode, orig.virtualMode);
      expect(decoded.linkedExecutables, contains('cod.exe'));
      expect(decoded.remaps.length, orig.remaps.length);
      expect(decoded.audio.route, 'UsbSplitBoth');
      expect(decoded.audio.micVolumePct, 90);
      expect(decoded.audio.headphoneBalance, -25);
      expect(decoded.audio.usbWasapiMirror, isTrue);
      expect(decoded.audio.targetPid, 0);
      expect(decoded.hapticsDsp.rumbleStrengthPct, 85);
      expect(decoded.hapticsDsp.ds5HapticPowerReduction, 2);
      expect(decoded.hapticsDsp.ds5TriggerPowerReduction, 3);
      expect(decoded.hapticsDsp.ds5HapticLpf, isTrue);
      expect(decoded.hapticsDsp.ds5ImprovedRumble, isFalse);
      expect(decoded.leds.effect, 'Flash');
      expect(decoded.leds.effectSpeed, 8);
      expect(decoded.leds.allowGameLightbar, isFalse);
      expect(decoded.leds.instantPlayerLedSnap, isTrue);
      expect(decoded.triggerLeft, equals(orig.triggerLeft));
      expect(TriggerPresetKind.values.length, 11);
    });
  });
}
