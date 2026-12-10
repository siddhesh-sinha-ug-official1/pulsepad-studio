import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';

/// Interactive Vector Controller Hero supporting DualSense, DualShock 4, and Xbox silhouettes.
///
/// Performance invariants:
/// - Isolated inside `ExcludeSemantics` + `RepaintBoundary` listening strictly to `TelemetryNotifier`.
/// - `shouldRepaint` compares ONLY visually painted fields (ignoring noisy IMU/latency/ASRC floats ->
///   0 GPU repaints/sec while controller sits idle!).
/// - Static button/label glyphs use a bounded `TextPainter` cache (zero per-frame text layout allocations).
class InteractiveControllerHero extends StatefulWidget {
  const InteractiveControllerHero({
    super.key,
    required this.telemetry,
    required this.slotIndex,
    required this.ledSettings,
    required this.selectedRegion,
    this.onSelectRegion,
    this.compact = false,
  });

  final TelemetryNotifier telemetry;
  final int slotIndex;
  final LedSettings ledSettings;
  final ControllerHeroRegion selectedRegion;
  final ValueChanged<ControllerHeroRegion>? onSelectRegion;
  final bool compact;

  @override
  State<InteractiveControllerHero> createState() =>
      _InteractiveControllerHeroState();
}

class _InteractiveControllerHeroState extends State<InteractiveControllerHero> {
  ControllerHeroRegion? _hovered;
  final ValueNotifier<int> _slotRepaintTick = ValueNotifier<int>(0);
  ControllerModel _lastModel = ControllerModel.dualSense;
  int _lastButtons = 0;
  int _lastLx = 128;
  int _lastLy = 128;
  int _lastRx = 128;
  int _lastRy = 128;
  int _lastL2 = 0;
  int _lastR2 = 0;
  TouchPoint _lastT0 = const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
  TouchPoint _lastT1 = const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
  bool _lastMute = false;

  @override
  void initState() {
    super.initState();
    _syncSlotVisuals(notify: false);
    widget.telemetry.addListener(_onTelemetry);
  }

  @override
  void didUpdateWidget(covariant InteractiveControllerHero oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.telemetry != widget.telemetry) {
      oldWidget.telemetry.removeListener(_onTelemetry);
      widget.telemetry.addListener(_onTelemetry);
    }
    if (oldWidget.slotIndex != widget.slotIndex ||
        oldWidget.telemetry != widget.telemetry) {
      _syncSlotVisuals(notify: false);
    }
  }

  @override
  void dispose() {
    widget.telemetry.removeListener(_onTelemetry);
    _slotRepaintTick.dispose();
    super.dispose();
  }

  void _onTelemetry() => _syncSlotVisuals(notify: true);

  void _syncSlotVisuals({required bool notify}) {
    final snap = widget.telemetry.snapshot;
    ControllerSlotSnapshot? slot;
    if (widget.slotIndex >= 0 && widget.slotIndex < snap.slots.length) {
      final cand = snap.slots[widget.slotIndex];
      if (cand.active) slot = cand;
    }
    slot ??= snap.slots.where((s) => s.active).firstOrNull;
    final model = slot?.model ?? ControllerModel.dualSense;
    final buttons = slot?.buttons ?? 0;
    final lx = slot?.lx ?? 128;
    final ly = slot?.ly ?? 128;
    final rx = slot?.rx ?? 128;
    final ry = slot?.ry ?? 128;
    final l2 = slot?.l2 ?? 0;
    final r2 = slot?.r2 ?? 0;
    final t0 = (slot != null && slot.touches.isNotEmpty)
        ? slot.touches[0]
        : const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
    final t1 = (slot != null && slot.touches.length > 1)
        ? slot.touches[1]
        : const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
    final mute = slot?.hwMuteLatched ?? false;

    final changed =
        model != _lastModel ||
        buttons != _lastButtons ||
        (lx - _lastLx).abs() > 2 ||
        (ly - _lastLy).abs() > 2 ||
        (rx - _lastRx).abs() > 2 ||
        (ry - _lastRy).abs() > 2 ||
        (l2 - _lastL2).abs() > 1 ||
        (l2 == 0) != (_lastL2 == 0) ||
        (r2 - _lastR2).abs() > 1 ||
        (r2 == 0) != (_lastR2 == 0) ||
        t0 != _lastT0 ||
        t1 != _lastT1 ||
        mute != _lastMute;
    if (!changed) return;

    _lastModel = model;
    _lastButtons = buttons;
    _lastLx = lx;
    _lastLy = ly;
    _lastRx = rx;
    _lastRy = ry;
    _lastL2 = l2;
    _lastR2 = r2;
    _lastT0 = t0;
    _lastT1 = t1;
    _lastMute = mute;
    if (notify) {
      _slotRepaintTick.value++;
    }
  }

  ControllerModel _activeModel() {
    final snap = widget.telemetry.snapshot;
    if (widget.slotIndex >= 0 && widget.slotIndex < snap.slots.length) {
      final cand = snap.slots[widget.slotIndex];
      if (cand.active) return cand.model;
    }
    return snap.slots.where((s) => s.active).firstOrNull?.model ??
        ControllerModel.dualSense;
  }

  ControllerHeroRegion? _hitTest(Offset localPos, Size size) {
    if (size.width <= 0 || size.height <= 0) return null;
    final scale = math.min(size.width / 1000.0, size.height / 640.0);
    final ox = (size.width - 1000.0 * scale) * 0.5;
    final oy = (size.height - 640.0 * scale) * 0.5;
    final nx = (localPos.dx - ox) / scale;
    final ny = (localPos.dy - oy) / scale;

    if (nx < 60 || nx > 940 || ny < 20 || ny > 620) return null;
    final model = _activeModel();

    // Top L2/R2 or LT/RT trigger zone
    if (ny < 130 && (nx < 340 || nx > 660)) {
      return ControllerHeroRegion.triggers;
    }

    if (model.isXbox) {
      // Xbox asymmetric sticks: Left Stick upper-left (248, 260), Right Stick lower-right (630, 372)
      final distL = (Offset(nx, ny) - const Offset(248, 260)).distance;
      final distR = (Offset(nx, ny) - const Offset(630, 372)).distance;
      if (distL <= 78 || distR <= 78) {
        return ControllerHeroRegion.sticks;
      }
      return ControllerHeroRegion.buttons;
    }

    // Sony Touchpad + Lightbar center
    if (nx >= 335 && nx <= 665 && ny >= 115 && ny <= 295) {
      if (ny <= 145 || nx <= 360 || nx >= 640) {
        return ControllerHeroRegion.lighting;
      }
      return ControllerHeroRegion.touchGyro;
    }
    // Sony Symmetrical Analog Sticks
    final distL = (Offset(nx, ny) - const Offset(358, 376)).distance;
    final distR = (Offset(nx, ny) - const Offset(642, 376)).distance;
    if (distL <= 78 || distR <= 78) {
      return ControllerHeroRegion.sticks;
    }
    return ControllerHeroRegion.buttons;
  }

  @override
  Widget build(BuildContext context) {
    final rgb = Color.fromARGB(
      255,
      widget.ledSettings.r,
      widget.ledSettings.g,
      widget.ledSettings.b,
    );

    return LayoutBuilder(
      builder: (context, constraints) {
        final canvasSize = Size(
          constraints.maxWidth,
          constraints.maxHeight.isFinite ? constraints.maxHeight : 340,
        );
        final interactive = widget.onSelectRegion != null;
        return MouseRegion(
          cursor: (interactive && _hovered != null)
              ? SystemMouseCursors.click
              : SystemMouseCursors.basic,
          onHover: interactive
              ? (e) {
                  final hit = _hitTest(e.localPosition, canvasSize);
                  if (hit != _hovered) {
                    setState(() => _hovered = hit);
                  }
                }
              : null,
          onExit: interactive
              ? (_) {
                  if (_hovered != null) setState(() => _hovered = null);
                }
              : null,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapUp: interactive
                ? (d) {
                    final hit = _hitTest(d.localPosition, canvasSize);
                    if (hit != null) widget.onSelectRegion!(hit);
                  }
                : null,
            child: Stack(
              children: [
                Positioned.fill(
                  child: ExcludeSemantics(
                    child: RepaintBoundary(
                      child: ListenableBuilder(
                        listenable: _slotRepaintTick,
                        builder: (context, _) {
                          return CustomPaint(
                            painter: _ControllerHeroPainter(
                              model: _lastModel,
                              buttons: _lastButtons,
                              lxRaw: _lastLx,
                              lyRaw: _lastLy,
                              rxRaw: _lastRx,
                              ryRaw: _lastRy,
                              l2Raw: _lastL2,
                              r2Raw: _lastR2,
                              touch0: _lastT0,
                              touch1: _lastT1,
                              hwMuteLatched: _lastMute,
                              lightbarColor: rgb,
                              muteLedMode: widget.ledSettings.muteLed,
                              playerLedMask: widget.ledSettings.playerLedMask,
                              selectedRegion: widget.selectedRegion,
                              hoveredRegion: _hovered,
                            ),
                          );
                        },
                      ),
                    ),
                  ),
                ),
                if (!widget.compact)
                  Positioned(
                    left: 12,
                    bottom: 10,
                    child: ExcludeSemantics(
                      child: Container(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 10,
                          vertical: 5,
                        ),
                        decoration: BoxDecoration(
                          color: StudioColors.chrome.withValues(alpha: 0.85),
                          borderRadius: BorderRadius.circular(8),
                          border: Border.all(color: StudioColors.border),
                        ),
                        child: Text(
                          _hovered != null
                              ? 'Click to configure ${_hovered!.label}'
                              : 'Click any zone on the controller to configure it',
                          style: const TextStyle(
                            fontSize: 11.5,
                            color: StudioColors.textSecondary,
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
  }
}

class _ControllerHeroPainter extends CustomPainter {
  const _ControllerHeroPainter({
    required this.model,
    required this.buttons,
    required this.lxRaw,
    required this.lyRaw,
    required this.rxRaw,
    required this.ryRaw,
    required this.l2Raw,
    required this.r2Raw,
    required this.touch0,
    required this.touch1,
    required this.hwMuteLatched,
    required this.lightbarColor,
    required this.muteLedMode,
    required this.playerLedMask,
    required this.selectedRegion,
    required this.hoveredRegion,
  });

  final ControllerModel model;
  final int buttons;
  final int lxRaw;
  final int lyRaw;
  final int rxRaw;
  final int ryRaw;
  final int l2Raw;
  final int r2Raw;
  final TouchPoint touch0;
  final TouchPoint touch1;
  final bool hwMuteLatched;
  final Color lightbarColor;
  final String muteLedMode;
  final int playerLedMask;
  final ControllerHeroRegion selectedRegion;
  final ControllerHeroRegion? hoveredRegion;

  static final Map<String, TextPainter> _labelCache = <String, TextPainter>{};

  bool get _isDs4 => model.isDs4;
  bool get _isXbox => model.isXbox;

  @override
  void paint(Canvas canvas, Size size) {
    final scale = math.min(size.width / 1000.0, size.height / 640.0);
    final ox = (size.width - 1000.0 * scale) * 0.5;
    final oy = (size.height - 640.0 * scale) * 0.5;

    canvas.save();
    canvas.translate(ox, oy);
    canvas.scale(scale, scale);

    final lx = (lxRaw - 127.5) / 127.5;
    final ly = (lyRaw - 127.5) / 127.5;
    final rx = (rxRaw - 127.5) / 127.5;
    final ry = (ryRaw - 127.5) / 127.5;
    final l2 = l2Raw / 255.0;
    final r2 = r2Raw / 255.0;

    final ambientColor = _isXbox ? StudioColors.emerald : lightbarColor;
    final ambientPaint = Paint()
      ..shader = RadialGradient(
        colors: [
          ambientColor.withValues(alpha: 0.20),
          ambientColor.withValues(alpha: 0.04),
          Colors.transparent,
        ],
        stops: const [0.0, 0.55, 1.0],
      ).createShader(const Rect.fromLTWH(160, 40, 680, 500));
    canvas.drawOval(const Rect.fromLTWH(160, 50, 680, 480), ambientPaint);

    final trigHighlight =
        selectedRegion == ControllerHeroRegion.triggers ||
        hoveredRegion == ControllerHeroRegion.triggers;
    _drawTriggerBar(
      canvas,
      const Rect.fromLTWH(195, 52, 130, 32),
      _isXbox ? 'LT' : 'L2',
      l2,
      (buttons & ControllerButtons.l1) != 0,
      trigHighlight,
    );
    _drawTriggerBar(
      canvas,
      const Rect.fromLTWH(675, 52, 130, 32),
      _isXbox ? 'RT' : 'R2',
      r2,
      (buttons & ControllerButtons.r1) != 0,
      trigHighlight,
    );

    _drawShoulderButton(
      canvas,
      RRect.fromRectXY(const Rect.fromLTWH(185, 96, 145, 28), 14, 14),
      _isXbox ? 'LB' : 'L1',
      (buttons & ControllerButtons.l1) != 0,
    );
    _drawShoulderButton(
      canvas,
      RRect.fromRectXY(const Rect.fromLTWH(670, 96, 145, 28), 14, 14),
      _isXbox ? 'RB' : 'R1',
      (buttons & ControllerButtons.r1) != 0,
    );

    final bodyPath = _isXbox
        ? _buildXboxBodyPath()
        : (_isDs4 ? _buildDs4BodyPath() : _buildDualSenseBodyPath());
    final bodyGrad = Paint()
      ..shader = const LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: [Color(0xFF232E3F), Color(0xFF151D29), Color(0xFF0E141D)],
      ).createShader(const Rect.fromLTWH(100, 100, 800, 500));
    canvas.drawPath(bodyPath, bodyGrad);

    if (!_isDs4 && !_isXbox) {
      final trimPath = Path()
        ..moveTo(265, 425)
        ..quadraticBezierTo(500, 392, 735, 425)
        ..quadraticBezierTo(758, 495, 712, 535)
        ..quadraticBezierTo(665, 468, 600, 456)
        ..lineTo(400, 456)
        ..quadraticBezierTo(335, 468, 288, 535)
        ..quadraticBezierTo(242, 495, 265, 425)
        ..close();
      canvas.drawPath(trimPath, Paint()..color = const Color(0xFF0B0F16));
    }

    canvas.drawPath(
      bodyPath,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.4
        ..color = const Color(0xFF34455E),
    );

    final stickFocus =
        selectedRegion == ControllerHeroRegion.sticks ||
        hoveredRegion == ControllerHeroRegion.sticks;

    if (_isXbox) {
      _paintXboxInterior(canvas, lx, ly, rx, ry, stickFocus);
    } else {
      _paintSonyInterior(canvas, lx, ly, rx, ry, stickFocus);
    }

    canvas.restore();
  }

  void _paintXboxInterior(
    Canvas canvas,
    double lx,
    double ly,
    double rx,
    double ry,
    bool stickFocus,
  ) {
    // Center glowing Xbox Guide Button
    final guidePressed = (buttons & ControllerButtons.ps) != 0;
    canvas.drawCircle(
      const Offset(500, 198),
      26,
      Paint()
        ..color = guidePressed
            ? StudioColors.emerald
            : const Color(0xFF192333),
    );
    canvas.drawCircle(
      const Offset(500, 198),
      26,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.2
        ..color = guidePressed
            ? Colors.white
            : StudioColors.emerald.withValues(alpha: 0.75),
    );
    _drawLabel(
      canvas,
      'X',
      const Offset(500, 198),
      guidePressed ? const Color(0xFF04131A) : StudioColors.emerald,
      16,
    );

    // View, Share, Menu center pills
    _drawSmallCircleButton(
      canvas,
      const Offset(432, 266),
      (buttons & ControllerButtons.shareCreate) != 0,
      'V',
    );
    _drawSmallCircleButton(
      canvas,
      const Offset(568, 266),
      (buttons & ControllerButtons.options) != 0,
      'M',
    );
    _drawSmallPill(
      canvas,
      const Offset(500, 296),
      (buttons & ControllerButtons.xboxShare) != 0,
    );

    // Asymmetric Xbox layout: Left Stick upper-left, D-Pad lower-left, Right Stick lower-right
    _drawAnalogStick(
      canvas,
      const Offset(248, 260),
      lx,
      ly,
      (buttons & ControllerButtons.l3) != 0,
      'LS',
      stickFocus,
    );
    _drawDpad(canvas, const Offset(374, 372), buttons);
    _drawAnalogStick(
      canvas,
      const Offset(630, 372),
      rx,
      ry,
      (buttons & ControllerButtons.r3) != 0,
      'RS',
      stickFocus,
    );

    // Xbox A/B/X/Y Face Buttons
    _drawXboxFaceButtons(canvas, const Offset(758, 260), buttons);
  }

  void _paintSonyInterior(
    Canvas canvas,
    double lx,
    double ly,
    double rx,
    double ry,
    bool stickFocus,
  ) {
    // Touchpad & Glowing RGB Lightbar
    final padRect = RRect.fromRectAndCorners(
      const Rect.fromLTWH(350, 126, 300, 146),
      topLeft: const Radius.circular(14),
      topRight: const Radius.circular(14),
      bottomLeft: const Radius.circular(22),
      bottomRight: const Radius.circular(22),
    );
    final padPressed = (buttons & ControllerButtons.touchpadClick) != 0;
    final padHighlighted =
        selectedRegion == ControllerHeroRegion.touchGyro ||
        hoveredRegion == ControllerHeroRegion.touchGyro;

    canvas.drawRRect(
      padRect,
      Paint()
        ..color = padPressed
            ? StudioColors.cyan.withValues(alpha: 0.22)
            : const Color(0xFF111824),
    );
    canvas.drawRRect(
      padRect,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = padHighlighted ? 2.5 : 1.5
        ..color = padHighlighted ? StudioColors.cyan : const Color(0xFF2B3A4E),
    );

    final outerGlow = Paint()
      ..color = lightbarColor.withValues(alpha: 0.20)
      ..strokeWidth = _isDs4 ? 14 : 11
      ..strokeCap = StrokeCap.round;
    final midGlow = Paint()
      ..color = lightbarColor.withValues(alpha: 0.50)
      ..strokeWidth = _isDs4 ? 8.5 : 6.2
      ..strokeCap = StrokeCap.round;
    final corePaint = Paint()
      ..color = Color.lerp(lightbarColor, Colors.white, 0.35)!
      ..strokeWidth = _isDs4 ? 4.5 : 3.0
      ..strokeCap = StrokeCap.round;

    if (_isDs4) {
      canvas.drawLine(const Offset(375, 134), const Offset(625, 134), outerGlow);
      canvas.drawLine(const Offset(375, 134), const Offset(625, 134), midGlow);
      canvas.drawLine(const Offset(375, 134), const Offset(625, 134), corePaint);
    } else {
      canvas.drawLine(const Offset(346, 138), const Offset(358, 256), outerGlow);
      canvas.drawLine(const Offset(346, 138), const Offset(358, 256), midGlow);
      canvas.drawLine(const Offset(346, 138), const Offset(358, 256), corePaint);
      canvas.drawLine(const Offset(654, 138), const Offset(642, 256), outerGlow);
      canvas.drawLine(const Offset(654, 138), const Offset(642, 256), midGlow);
      canvas.drawLine(const Offset(654, 138), const Offset(642, 256), corePaint);

      for (var i = 0; i < 5; i++) {
        final on = (playerLedMask & (1 << i)) != 0;
        final dx = 456.0 + i * 22.0;
        canvas.drawCircle(
          Offset(dx, 286),
          on ? 3.5 : 2.3,
          Paint()
            ..color = on
                ? Colors.white.withValues(alpha: 0.95)
                : const Color(0xFF2A3649),
        );
      }
    }

    final maxY = _isDs4 ? 942.0 : 1079.0;
    for (var tIdx = 0; tIdx < 2; tIdx++) {
      final t = tIdx == 0 ? touch0 : touch1;
      if (!t.active) continue;
      final tx = 362.0 + (t.x / 1919.0) * 276.0;
      final ty = 140.0 + (t.y / maxY) * 118.0;
      final dotColor = tIdx == 0 ? StudioColors.cyan : StudioColors.emerald;
      canvas.drawCircle(
        Offset(tx, ty),
        14,
        Paint()..color = dotColor.withValues(alpha: 0.28),
      );
      canvas.drawCircle(Offset(tx, ty), 6.5, Paint()..color = dotColor);
    }

    _drawDpad(canvas, const Offset(225, 258), buttons);
    _drawSonyFaceButtons(canvas, const Offset(775, 258), buttons);
    _drawSmallPill(
      canvas,
      const Offset(312, 166),
      (buttons & ControllerButtons.shareCreate) != 0,
    );
    _drawSmallPill(
      canvas,
      const Offset(688, 166),
      (buttons & ControllerButtons.options) != 0,
    );

    final psPressed = (buttons & ControllerButtons.ps) != 0;
    canvas.drawCircle(
      const Offset(500, 354),
      21,
      Paint()
        ..color = psPressed ? StudioColors.cyan : const Color(0xFF192333),
    );
    canvas.drawCircle(
      const Offset(500, 354),
      21,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2
        ..color = psPressed ? Colors.white : const Color(0xFF394B66),
    );
    _drawLabel(
      canvas,
      'PS',
      const Offset(500, 354),
      psPressed ? const Color(0xFF04131A) : StudioColors.textSecondary,
      12,
    );

    if (!_isDs4) {
      final mutePressed = (buttons & ControllerButtons.muteButton) != 0;
      final muteOrange = muteLedMode != 'Off' || hwMuteLatched;
      final muteRect = RRect.fromRectXY(
        const Rect.fromLTWH(478, 392, 44, 10),
        5,
        5,
      );
      canvas.drawRRect(
        muteRect,
        Paint()
          ..color = mutePressed
              ? StudioColors.cyan
              : muteOrange
              ? StudioColors.amber
              : const Color(0xFF283548),
      );
    }

    _drawAnalogStick(
      canvas,
      const Offset(358, 376),
      lx,
      ly,
      (buttons & ControllerButtons.l3) != 0,
      'L',
      stickFocus,
    );
    _drawAnalogStick(
      canvas,
      const Offset(642, 376),
      rx,
      ry,
      (buttons & ControllerButtons.r3) != 0,
      'R',
      stickFocus,
    );
  }

  Path _buildDualSenseBodyPath() {
    return Path()
      ..moveTo(210, 128)
      ..lineTo(790, 128)
      ..quadraticBezierTo(885, 134, 905, 245)
      ..cubicTo(928, 375, 895, 558, 822, 588)
      ..cubicTo(758, 610, 704, 530, 668, 466)
      ..quadraticBezierTo(645, 434, 595, 434)
      ..lineTo(405, 434)
      ..quadraticBezierTo(355, 434, 332, 466)
      ..cubicTo(296, 530, 242, 610, 178, 588)
      ..cubicTo(105, 558, 72, 375, 95, 245)
      ..quadraticBezierTo(115, 134, 210, 128)
      ..close();
  }

  Path _buildDs4BodyPath() {
    return Path()
      ..moveTo(222, 132)
      ..lineTo(778, 132)
      ..quadraticBezierTo(875, 145, 892, 250)
      ..cubicTo(912, 380, 882, 540, 815, 575)
      ..cubicTo(748, 602, 695, 515, 658, 458)
      ..quadraticBezierTo(632, 425, 585, 425)
      ..lineTo(415, 425)
      ..quadraticBezierTo(368, 425, 342, 458)
      ..cubicTo(305, 515, 252, 602, 185, 575)
      ..cubicTo(118, 540, 88, 380, 108, 250)
      ..quadraticBezierTo(125, 145, 222, 132)
      ..close();
  }

  Path _buildXboxBodyPath() {
    return Path()
      ..moveTo(235, 126)
      ..quadraticBezierTo(500, 108, 765, 126)
      ..quadraticBezierTo(878, 144, 898, 265)
      ..cubicTo(916, 398, 886, 556, 810, 586)
      ..cubicTo(740, 610, 696, 512, 652, 466)
      ..quadraticBezierTo(615, 444, 575, 444)
      ..lineTo(425, 444)
      ..quadraticBezierTo(385, 444, 348, 466)
      ..cubicTo(304, 512, 260, 610, 190, 586)
      ..cubicTo(114, 556, 84, 398, 102, 265)
      ..quadraticBezierTo(122, 144, 235, 126)
      ..close();
  }

  void _drawTriggerBar(
    Canvas canvas,
    Rect rect,
    String label,
    double fill,
    bool shoulderActive,
    bool highlight,
  ) {
    final rr = RRect.fromRectXY(rect, 10, 10);
    canvas.drawRRect(rr, Paint()..color = const Color(0xFF101722));
    if (fill > 0.01) {
      final fillRect = Rect.fromLTWH(
        rect.left,
        rect.top,
        rect.width * fill.clamp(0.0, 1.0),
        rect.height,
      );
      canvas.save();
      canvas.clipRRect(rr);
      canvas.drawRect(
        fillRect,
        Paint()..color = StudioColors.cyan.withValues(alpha: 0.72),
      );
      canvas.restore();
    }
    canvas.drawRRect(
      rr,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = highlight ? 2.4 : 1.4
        ..color = highlight
            ? StudioColors.cyan
            : shoulderActive
            ? StudioColors.indigo
            : const Color(0xFF2D3E54),
    );
    _drawLabel(
      canvas,
      '$label ${(fill * 100).round()}%',
      rect.center,
      fill > 0.45 ? const Color(0xFF04131A) : StudioColors.textPrimary,
      13,
      cacheable: fill == 0.0 || fill >= 0.99,
    );
  }

  void _drawShoulderButton(
    Canvas canvas,
    RRect rect,
    String label,
    bool pressed,
  ) {
    canvas.drawRRect(
      rect,
      Paint()..color = pressed ? StudioColors.cyan : const Color(0xFF1B2534),
    );
    canvas.drawRRect(
      rect,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.4
        ..color = pressed ? Colors.white : const Color(0xFF33445D),
    );
    _drawLabel(
      canvas,
      label,
      rect.center,
      pressed ? const Color(0xFF04131A) : StudioColors.textSecondary,
      12,
    );
  }

  void _drawDpad(Canvas canvas, Offset center, int buttons) {
    void arm(Offset offset, bool pressed) {
      final r = RRect.fromRectAndRadius(
        Rect.fromCenter(center: center + offset, width: 34, height: 34),
        const Radius.circular(8),
      );
      canvas.drawRRect(
        r,
        Paint()..color = pressed ? StudioColors.cyan : const Color(0xFF1A2434),
      );
      canvas.drawRRect(
        r,
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.5
          ..color = pressed ? Colors.white : const Color(0xFF34465F),
      );
    }

    arm(const Offset(0, -38), (buttons & ControllerButtons.dpadUp) != 0);
    arm(const Offset(0, 38), (buttons & ControllerButtons.dpadDown) != 0);
    arm(const Offset(-38, 0), (buttons & ControllerButtons.dpadLeft) != 0);
    arm(const Offset(38, 0), (buttons & ControllerButtons.dpadRight) != 0);
    canvas.drawCircle(center, 14, Paint()..color = const Color(0xFF141C28));
  }

  void _drawSonyFaceButtons(Canvas canvas, Offset center, int buttons) {
    const specs = [
      (
        Offset(0, -44),
        '△',
        Color(0xFF34D399),
        ControllerButtons.triangle,
      ),
      (Offset(44, 0), '○', Color(0xFFF87171), ControllerButtons.circle),
      (Offset(0, 44), '×', Color(0xFF60A5FA), ControllerButtons.cross),
      (Offset(-44, 0), '□', Color(0xFFC084FC), ControllerButtons.square),
    ];
    _drawFaceCluster(canvas, center, buttons, specs);
  }

  void _drawXboxFaceButtons(Canvas canvas, Offset center, int buttons) {
    const specs = [
      (Offset(0, -44), 'Y', Color(0xFFF59E0B), ControllerButtons.triangle),
      (Offset(44, 0), 'B', Color(0xFFEF4444), ControllerButtons.circle),
      (Offset(0, 44), 'A', Color(0xFF22C55E), ControllerButtons.cross),
      (Offset(-44, 0), 'X', Color(0xFF3B82F6), ControllerButtons.square),
    ];
    _drawFaceCluster(canvas, center, buttons, specs);
  }

  void _drawFaceCluster(
    Canvas canvas,
    Offset center,
    int buttons,
    List<(Offset, String, Color, int)> specs,
  ) {
    for (final (offset, glyph, tint, mask) in specs) {
      final pressed = (buttons & mask) != 0;
      final c = center + offset;
      canvas.drawCircle(
        c,
        22,
        Paint()..color = pressed ? tint : const Color(0xFF182231),
      );
      canvas.drawCircle(
        c,
        22,
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = pressed ? 2.4 : 1.6
          ..color = pressed ? Colors.white : tint.withValues(alpha: 0.65),
      );
      _drawLabel(
        canvas,
        glyph,
        c,
        pressed ? const Color(0xFF04131A) : tint,
        17,
      );
    }
  }

  void _drawSmallPill(Canvas canvas, Offset center, bool pressed) {
    final r = RRect.fromRectAndRadius(
      Rect.fromCenter(center: center, width: 18, height: 30),
      const Radius.circular(9),
    );
    canvas.drawRRect(
      r,
      Paint()..color = pressed ? StudioColors.cyan : const Color(0xFF1E293A),
    );
  }

  void _drawSmallCircleButton(
    Canvas canvas,
    Offset center,
    bool pressed,
    String glyph,
  ) {
    canvas.drawCircle(
      center,
      14,
      Paint()..color = pressed ? StudioColors.cyan : const Color(0xFF1E293A),
    );
    _drawLabel(
      canvas,
      glyph,
      center,
      pressed ? const Color(0xFF04131A) : StudioColors.textSecondary,
      11,
    );
  }

  void _drawAnalogStick(
    Canvas canvas,
    Offset center,
    double dx,
    double dy,
    bool pressed,
    String tag,
    bool highlight,
  ) {
    canvas.drawCircle(center, 58, Paint()..color = const Color(0xFF0C1119));
    canvas.drawCircle(
      center,
      58,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = highlight ? 2.6 : 1.8
        ..color = highlight ? StudioColors.cyan : const Color(0xFF32435C),
    );
    final crossPaint = Paint()
      ..color = const Color(0xFF1F2B3D)
      ..strokeWidth = 1.2;
    canvas.drawLine(
      center + const Offset(-42, 0),
      center + const Offset(42, 0),
      crossPaint,
    );
    canvas.drawLine(
      center + const Offset(0, -42),
      center + const Offset(0, 42),
      crossPaint,
    );

    final thumbCenter = center + Offset(dx * 24.0, dy * 24.0);
    canvas.drawCircle(
      thumbCenter,
      34,
      Paint()
        ..color = pressed ? StudioColors.cyan : const Color(0xFF1F2B3E),
    );
    canvas.drawCircle(
      thumbCenter,
      34,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.0
        ..color = pressed ? Colors.white : const Color(0xFF475C7A),
    );
    _drawLabel(
      canvas,
      tag,
      thumbCenter,
      pressed ? const Color(0xFF04131A) : StudioColors.textSecondary,
      14,
    );
  }

  void _drawLabel(
    Canvas canvas,
    String text,
    Offset center,
    Color color,
    double fontSize, {
    bool cacheable = true,
  }) {
    TextPainter tp;
    if (cacheable) {
      final key = '$text|${color.toARGB32()}|$fontSize';
      tp = _labelCache.putIfAbsent(key, () {
        if (_labelCache.length > 96) {
          _labelCache.clear();
        }
        return TextPainter(
          text: TextSpan(
            text: text,
            style: TextStyle(
              color: color,
              fontSize: fontSize,
              fontWeight: FontWeight.w700,
            ),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
      });
    } else {
      tp = TextPainter(
        text: TextSpan(
          text: text,
          style: TextStyle(
            color: color,
            fontSize: fontSize,
            fontWeight: FontWeight.w700,
          ),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
    }
    tp.paint(canvas, center - Offset(tp.width * 0.5, tp.height * 0.5));
  }

  @override
  bool shouldRepaint(covariant _ControllerHeroPainter old) =>
      old.model != model ||
      old.buttons != buttons ||
      (old.lxRaw - lxRaw).abs() > 2 ||
      (old.lyRaw - lyRaw).abs() > 2 ||
      (old.rxRaw - rxRaw).abs() > 2 ||
      (old.ryRaw - ryRaw).abs() > 2 ||
      old.l2Raw != l2Raw ||
      old.r2Raw != r2Raw ||
      old.touch0 != touch0 ||
      old.touch1 != touch1 ||
      old.hwMuteLatched != hwMuteLatched ||
      old.lightbarColor != lightbarColor ||
      old.muteLedMode != muteLedMode ||
      old.playerLedMask != playerLedMask ||
      old.selectedRegion != selectedRegion ||
      old.hoveredRegion != hoveredRegion;
}
