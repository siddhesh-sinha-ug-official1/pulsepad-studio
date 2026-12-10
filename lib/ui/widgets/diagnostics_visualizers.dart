import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:pulsepad_studio/domain/models/controller_models.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';

/// Live dual-stick circularity error analyzer (36 angular sectors, mounted ONLY while Diagnostics is open).
class StickCircularityPlot extends StatefulWidget {
  const StickCircularityPlot({
    super.key,
    required this.telemetry,
    required this.slotIndex,
  });

  final TelemetryNotifier telemetry;
  final int slotIndex;

  @override
  State<StickCircularityPlot> createState() => _StickCircularityPlotState();
}

class _StickCircularityPlotState extends State<StickCircularityPlot> {
  static const int _sectors = 36;
  final List<double> _leftPeaks = List<double>.filled(_sectors, 0.0);
  final List<double> _rightPeaks = List<double>.filled(_sectors, 0.0);

  void _reset() {
    setState(() {
      _leftPeaks.fillRange(0, _sectors, 0.0);
      _rightPeaks.fillRange(0, _sectors, 0.0);
    });
  }

  void _record(List<double> peaks, int rawX, int rawY) {
    final nx = (rawX - 127.5) / 127.5;
    final ny = (rawY - 127.5) / 127.5;
    final r = math.sqrt(nx * nx + ny * ny);
    if (r < 0.72) return;
    final angle = (math.atan2(ny, nx) + math.pi) / (2.0 * math.pi);
    final idx = (angle * _sectors).floor().clamp(0, _sectors - 1);
    if (r > peaks[idx]) {
      peaks[idx] = r.clamp(0.0, 1.45);
    }
  }

  double? _avgErrorPct(List<double> peaks) {
    var sum = 0.0;
    var count = 0;
    for (final p in peaks) {
      if (p > 0.0) {
        sum += (p - 1.0).abs();
        count++;
      }
    }
    if (count < 4) return null;
    return (sum / count) * 100.0;
  }

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: Text(
                'Stick Circularity Test',
                style: Theme.of(context).textTheme.titleSmall,
              ),
            ),
            TextButton.icon(
              style: TextButton.styleFrom(
                visualDensity: VisualDensity.compact,
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
              ),
              onPressed: _reset,
              icon: const Icon(Icons.replay_rounded, size: 14),
              label: const Text('Reset', style: TextStyle(fontSize: 12)),
            ),
          ],
        ),
        const SizedBox(height: 6),
        ExcludeSemantics(
          child: RepaintBoundary(
            child: ListenableBuilder(
              listenable: widget.telemetry,
              builder: (context, _) {
                final snap = widget.telemetry.snapshot;
                ControllerSlotSnapshot? slot;
                if (widget.slotIndex >= 0 &&
                    widget.slotIndex < snap.slots.length &&
                    snap.slots[widget.slotIndex].active) {
                  slot = snap.slots[widget.slotIndex];
                }
                slot ??= snap.slots.where((s) => s.active).firstOrNull;
                final lx = slot?.lx ?? 128;
                final ly = slot?.ly ?? 128;
                final rx = slot?.rx ?? 128;
                final ry = slot?.ry ?? 128;
                if (slot != null) {
                  _record(_leftPeaks, lx, ly);
                  _record(_rightPeaks, rx, ry);
                }
                final lErr = _avgErrorPct(_leftPeaks);
                final rErr = _avgErrorPct(_rightPeaks);

                return Row(
                  children: [
                    Expanded(
                      child: _singlePlot(
                        title: 'Left Stick',
                        errText: lErr == null
                            ? 'Rotate outer rim'
                            : 'Avg Err ${lErr.toStringAsFixed(1)}%',
                        rawX: lx,
                        rawY: ly,
                        peaks: List<double>.of(_leftPeaks),
                      ),
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: _singlePlot(
                        title: 'Right Stick',
                        errText: rErr == null
                            ? 'Rotate outer rim'
                            : 'Avg Err ${rErr.toStringAsFixed(1)}%',
                        rawX: rx,
                        rawY: ry,
                        peaks: List<double>.of(_rightPeaks),
                      ),
                    ),
                  ],
                );
              },
            ),
          ),
        ),
      ],
    );
  }

  Widget _singlePlot({
    required String title,
    required String errText,
    required int rawX,
    required int rawY,
    required List<double> peaks,
  }) {
    return Container(
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: StudioColors.surfaceInput,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: StudioColors.borderSubtle),
      ),
      child: Column(
        children: [
          Text(
            title,
            style: const TextStyle(
              fontSize: 11.5,
              fontWeight: FontWeight.w600,
              color: StudioColors.textPrimary,
            ),
          ),
          const SizedBox(height: 6),
          SizedBox(
            height: 112,
            width: 112,
            child: CustomPaint(
              painter: _CircularityPainter(
                rawX: rawX,
                rawY: rawY,
                peaks: peaks,
              ),
            ),
          ),
          const SizedBox(height: 6),
          Text(
            errText,
            style: const TextStyle(
              fontSize: 11,
              color: StudioColors.cyan,
              fontFeatures: [FontFeature.tabularFigures()],
            ),
          ),
        ],
      ),
    );
  }
}

class _CircularityPainter extends CustomPainter {
  const _CircularityPainter({
    required this.rawX,
    required this.rawY,
    required this.peaks,
  });

  final int rawX;
  final int rawY;
  final List<double> peaks;

  @override
  void paint(Canvas canvas, Size size) {
    final center = Offset(size.width * 0.5, size.height * 0.5);
    final unitR = math.min(size.width, size.height) * 0.42;

    // Crosshairs + ideal unit circle
    final grid = Paint()
      ..color = StudioColors.borderSubtle
      ..strokeWidth = 1;
    canvas.drawLine(
      center - Offset(unitR, 0),
      center + Offset(unitR, 0),
      grid,
    );
    canvas.drawLine(
      center - Offset(0, unitR),
      center + Offset(0, unitR),
      grid,
    );
    canvas.drawCircle(
      center,
      unitR,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.4
        ..color = StudioColors.border,
    );

    // Recorded outer-rim polygon trace
    final n = peaks.length;
    for (var i = 0; i < n; i++) {
      final p = peaks[i];
      if (p <= 0.0) continue;
      final theta = ((i + 0.5) / n) * 2.0 * math.pi - math.pi;
      final pt = center + Offset(math.cos(theta), math.sin(theta)) * (p * unitR);
      final delta = (p - 1.0).abs();
      final c = delta <= 0.08
          ? StudioColors.emerald
          : (delta <= 0.14 ? StudioColors.amber : StudioColors.crimson);
      canvas.drawCircle(pt, 2.4, Paint()..color = c);
    }

    // Live dot
    final nx = (rawX - 127.5) / 127.5;
    final ny = (rawY - 127.5) / 127.5;
    final livePt = center + Offset(nx * unitR, ny * unitR);
    canvas.drawCircle(
      livePt,
      6,
      Paint()..color = StudioColors.cyan.withValues(alpha: 0.35),
    );
    canvas.drawCircle(livePt, 3.2, Paint()..color = Colors.white);
  }

  @override
  bool shouldRepaint(covariant _CircularityPainter old) =>
      old.rawX != rawX || old.rawY != rawY || !listEquals(old.peaks, peaks);
}

/// Live 2-finger capacitive touchpad visualizer (gated strictly on Sony touchpad models).
class TouchpadLiveCanvas extends StatelessWidget {
  const TouchpadLiveCanvas({
    super.key,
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
          height: 92,
          decoration: BoxDecoration(
            color: StudioColors.surfaceInput,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: StudioColors.borderSubtle),
          ),
          child: ListenableBuilder(
            listenable: telemetry,
            builder: (context, _) {
              final snap = telemetry.snapshot;
              ControllerSlotSnapshot? slot;
              if (slotIndex >= 0 &&
                  slotIndex < snap.slots.length &&
                  snap.slots[slotIndex].active) {
                slot = snap.slots[slotIndex];
              }
              slot ??= snap.slots.where((s) => s.active).firstOrNull;
              final maxX = (slot?.model.touchpadMaxX ?? 1919).clamp(1, 4096);
              final maxY = (slot?.model.touchpadMaxY ?? 1079).clamp(1, 4096);
              final t0 = (slot != null && slot.touches.isNotEmpty)
                  ? slot.touches[0]
                  : const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
              final t1 = (slot != null && slot.touches.length > 1)
                  ? slot.touches[1]
                  : const TouchPoint(active: false, trackingId: 0, x: 0, y: 0);
              final clicked =
                  ((slot?.buttons ?? 0) & ControllerButtons.touchpadClick) != 0;

              return CustomPaint(
                size: Size.infinite,
                painter: _TouchpadPainter(
                  t0: t0,
                  t1: t1,
                  maxX: maxX,
                  maxY: maxY,
                  clicked: clicked,
                ),
              );
            },
          ),
        ),
      ),
    );
  }
}

class _TouchpadPainter extends CustomPainter {
  const _TouchpadPainter({
    required this.t0,
    required this.t1,
    required this.maxX,
    required this.maxY,
    required this.clicked,
  });

  final TouchPoint t0;
  final TouchPoint t1;
  final int maxX;
  final int maxY;
  final bool clicked;

  @override
  void paint(Canvas canvas, Size size) {
    if (clicked) {
      canvas.drawRRect(
        RRect.fromRectXY(Offset.zero & size, 10, 10),
        Paint()..color = StudioColors.cyan.withValues(alpha: 0.14),
      );
    }
    // Center split line
    canvas.drawLine(
      Offset(size.width * 0.5, 6),
      Offset(size.width * 0.5, size.height - 6),
      Paint()
        ..color = StudioColors.borderSubtle
        ..strokeWidth = 1,
    );
    for (var i = 0; i < 2; i++) {
      final t = i == 0 ? t0 : t1;
      if (!t.active) continue;
      final px = (t.x / maxX).clamp(0.0, 1.0) * (size.width - 16) + 8;
      final py = (t.y / maxY).clamp(0.0, 1.0) * (size.height - 16) + 8;
      final c = i == 0 ? StudioColors.cyan : StudioColors.emerald;
      canvas.drawCircle(
        Offset(px, py),
        12,
        Paint()..color = c.withValues(alpha: 0.28),
      );
      canvas.drawCircle(Offset(px, py), 5, Paint()..color = c);
    }
  }

  @override
  bool shouldRepaint(covariant _TouchpadPainter old) =>
      old.t0 != t0 ||
      old.t1 != t1 ||
      old.maxX != maxX ||
      old.maxY != maxY ||
      old.clicked != clicked;
}

/// Calibrated 6-axis IMU artificial tilt horizon + live gyro deg/s readout.
class ImuHorizonWidget extends StatelessWidget {
  const ImuHorizonWidget({
    super.key,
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
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(
            color: StudioColors.surfaceInput,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: StudioColors.borderSubtle),
          ),
          child: ListenableBuilder(
            listenable: telemetry,
            builder: (context, _) {
              final snap = telemetry.snapshot;
              ControllerSlotSnapshot? slot;
              if (slotIndex >= 0 &&
                  slotIndex < snap.slots.length &&
                  snap.slots[slotIndex].active) {
                slot = snap.slots[slotIndex];
              }
              slot ??= snap.slots.where((s) => s.active).firstOrNull;
              final ax = (slot != null && slot.accelG.length >= 3)
                  ? slot.accelG[0]
                  : 0.0;
              final ay = (slot != null && slot.accelG.length >= 3)
                  ? slot.accelG[1]
                  : 1.0;
              final az = (slot != null && slot.accelG.length >= 3)
                  ? slot.accelG[2]
                  : 0.0;
              final gx = (slot != null && slot.gyroDps.length >= 3)
                  ? slot.gyroDps[0]
                  : 0.0;
              final gy = (slot != null && slot.gyroDps.length >= 3)
                  ? slot.gyroDps[1]
                  : 0.0;
              final gz = (slot != null && slot.gyroDps.length >= 3)
                  ? slot.gyroDps[2]
                  : 0.0;

              final rollRad = math.atan2(ax, ay == 0 && az == 0 ? 1.0 : ay);
              final pitchRad = math.atan2(az, math.sqrt(ax * ax + ay * ay));

              return Row(
                children: [
                  SizedBox(
                    width: 84,
                    height: 84,
                    child: CustomPaint(
                      painter: _ImuHorizonPainter(
                        rollRad: rollRad,
                        pitchRad: pitchRad,
                      ),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Gyro (deg/s): ${gx.toStringAsFixed(0)}, ${gy.toStringAsFixed(0)}, ${gz.toStringAsFixed(0)}',
                          style: const TextStyle(
                            fontSize: 11.5,
                            color: StudioColors.cyan,
                            fontFeatures: [FontFeature.tabularFigures()],
                          ),
                        ),
                        const SizedBox(height: 4),
                        Text(
                          'Accel (g): ${ax.toStringAsFixed(2)}, ${ay.toStringAsFixed(2)}, ${az.toStringAsFixed(2)}',
                          style: const TextStyle(
                            fontSize: 11.5,
                            color: StudioColors.textSecondary,
                            fontFeatures: [FontFeature.tabularFigures()],
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}

class _ImuHorizonPainter extends CustomPainter {
  const _ImuHorizonPainter({required this.rollRad, required this.pitchRad});

  final double rollRad;
  final double pitchRad;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width * 0.5, size.height * 0.5);
    final r = math.min(size.width, size.height) * 0.46;

    canvas.save();
    canvas.clipPath(Path()..addOval(Rect.fromCircle(center: c, radius: r)));
    canvas.translate(c.dx, c.dy);
    canvas.rotate(rollRad.clamp(-1.4, 1.4));
    final pitchPx = (pitchRad.clamp(-1.0, 1.0) / 1.0) * r * 0.65;

    // Sky / ground split
    canvas.drawRect(
      Rect.fromLTRB(-r * 2, -r * 2, r * 2, pitchPx),
      Paint()..color = StudioColors.indigo.withValues(alpha: 0.25),
    );
    canvas.drawRect(
      Rect.fromLTRB(-r * 2, pitchPx, r * 2, r * 2),
      Paint()..color = StudioColors.card,
    );
    canvas.drawLine(
      Offset(-r * 1.5, pitchPx),
      Offset(r * 1.5, pitchPx),
      Paint()
        ..color = StudioColors.cyan
        ..strokeWidth = 2,
    );
    canvas.restore();

    // Fixed center reticle + outer ring
    canvas.drawCircle(
      c,
      r,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.5
        ..color = StudioColors.border,
    );
    canvas.drawCircle(c, 3, Paint()..color = Colors.white);
  }

  @override
  bool shouldRepaint(covariant _ImuHorizonPainter old) =>
      (old.rollRad - rollRad).abs() > 0.01 ||
      (old.pitchRad - pitchRad).abs() > 0.01;
}
