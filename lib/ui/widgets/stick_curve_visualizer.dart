import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/profile_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';

/// Live interactive stick response curve graph showing deadzone, anti-deadzone,
/// outer threshold, chosen curve shape, and real-time physical stick dot.
class StickCurveVisualizer extends StatelessWidget {
  const StickCurveVisualizer({
    super.key,
    required this.tuning,
    required this.telemetry,
    required this.slotIndex,
    required this.isRightStick,
  });

  final StickTuning tuning;
  final TelemetryNotifier telemetry;
  final int slotIndex;
  final bool isRightStick;

  @override
  Widget build(BuildContext context) {
    return ExcludeSemantics(
      child: RepaintBoundary(
        child: Container(
          height: 148,
          decoration: BoxDecoration(
            color: StudioColors.surfaceInput,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: StudioColors.border),
          ),
          padding: const EdgeInsets.all(10),
          child: ListenableBuilder(
            listenable: telemetry,
            builder: (context, _) {
              final snap = telemetry.snapshot;
              final slot = (slotIndex >= 0 && slotIndex < snap.slots.length)
                  ? snap.slots[slotIndex]
                  : null;
              double liveMag = 0.0;
              if (slot != null && slot.active) {
                final nx = ((isRightStick ? slot.rx : slot.lx) - 127.5) / 127.5;
                final ny = ((isRightStick ? slot.ry : slot.ly) - 127.5) / 127.5;
                liveMag = math.sqrt(nx * nx + ny * ny).clamp(0.0, 1.0);
              }
              return CustomPaint(
                size: Size.infinite,
                painter: _StickCurvePainter(tuning: tuning, liveMag: liveMag),
              );
            },
          ),
        ),
      ),
    );
  }
}

class _StickCurvePainter extends CustomPainter {
  const _StickCurvePainter({required this.tuning, required this.liveMag});

  final StickTuning tuning;
  final double liveMag;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width;
    final h = size.height;

    // Subtle 4x4 grid
    final gridPaint = Paint()
      ..color = StudioColors.borderSubtle
      ..strokeWidth = 1;
    for (var i = 1; i < 4; i++) {
      final gx = w * (i / 4.0);
      final gy = h * (i / 4.0);
      canvas.drawLine(Offset(gx, 0), Offset(gx, h), gridPaint);
      canvas.drawLine(Offset(0, gy), Offset(w, gy), gridPaint);
    }

    // Linear 1:1 reference dashed-style diagonal
    canvas.drawLine(
      Offset(0, h),
      Offset(w, 0),
      Paint()
        ..color = StudioColors.textMuted.withValues(alpha: 0.35)
        ..strokeWidth = 1.2,
    );

    // Deadzone shaded band
    final dzW = w * tuning.innerDeadzone.clamp(0.0, 0.45);
    canvas.drawRect(
      Rect.fromLTWH(0, 0, dzW, h),
      Paint()..color = StudioColors.amber.withValues(alpha: 0.12),
    );

    // Response curve polyline
    final path = Path();
    const steps = 60;
    for (var i = 0; i <= steps; i++) {
      final xFrac = i / steps;
      final yFrac = tuning.evaluateMagnitude(xFrac);
      final px = xFrac * w;
      final py = h - yFrac * h;
      if (i == 0) {
        path.moveTo(px, py);
      } else {
        path.lineTo(px, py);
      }
    }
    canvas.drawPath(
      path,
      Paint()
        ..color = StudioColors.cyan
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.4
        ..strokeCap = StrokeCap.round,
    );

    // Live physical stick position dot
    final outMag = tuning.evaluateMagnitude(liveMag);
    final dot = Offset(liveMag * w, h - outMag * h);
    canvas.drawCircle(
      dot,
      9,
      Paint()..color = StudioColors.cyan.withValues(alpha: 0.28),
    );
    canvas.drawCircle(dot, 4.5, Paint()..color = Colors.white);
  }

  @override
  bool shouldRepaint(covariant _StickCurvePainter old) =>
      old.tuning != tuning || (old.liveMag - liveMag).abs() > 0.005;
}
