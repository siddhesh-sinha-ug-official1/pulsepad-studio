import 'package:flutter/material.dart';

/// Obsidian Peripheral Studio Design System (Logitech G HUB / Corsair iCUE caliber).
abstract final class StudioColors {
  static const Color canvas = Color(0xFF0A0D12);
  static const Color chrome = Color(0xFF0F141C);
  static const Color card = Color(0xFF141B24);
  static const Color elevated = Color(0xFF1A2330);
  static const Color surfaceInput = Color(0xFF0D1219);
  static const Color border = Color(0xFF253244);
  static const Color borderSubtle = Color(0xFF1C2634);

  static const Color cyan = Color(0xFF00C2FF);
  static const Color indigo = Color(0xFF4F7CFF);
  static const Color emerald = Color(0xFF22C55E);
  static const Color amber = Color(0xFFF59E0B);
  static const Color crimson = Color(0xFFEF4444);

  static const Color textPrimary = Color(0xFFF1F5F9);
  static const Color textSecondary = Color(0xFF94A3B8);
  static const Color textMuted = Color(0xFF64748B);
}

ThemeData buildPulsePadTheme() {
  const scheme = ColorScheme.dark(
    primary: StudioColors.cyan,
    secondary: StudioColors.indigo,
    surface: StudioColors.card,
    error: StudioColors.crimson,
    onPrimary: Color(0xFF04131A),
    onSurface: StudioColors.textPrimary,
  );

  return ThemeData(
    useMaterial3: true,
    brightness: Brightness.dark,
    colorScheme: scheme,
    scaffoldBackgroundColor: StudioColors.canvas,
    canvasColor: StudioColors.card,
    cardColor: StudioColors.card,
    dividerColor: StudioColors.borderSubtle,
    fontFamily: 'Segoe UI',
    textTheme: const TextTheme(
      headlineSmall: TextStyle(
        fontSize: 20,
        fontWeight: FontWeight.w600,
        color: StudioColors.textPrimary,
        letterSpacing: -0.3,
      ),
      titleMedium: TextStyle(
        fontSize: 15,
        fontWeight: FontWeight.w600,
        color: StudioColors.textPrimary,
      ),
      titleSmall: TextStyle(
        fontSize: 13,
        fontWeight: FontWeight.w600,
        color: StudioColors.textPrimary,
      ),
      bodyMedium: TextStyle(
        fontSize: 13,
        color: StudioColors.textPrimary,
        height: 1.4,
      ),
      bodySmall: TextStyle(
        fontSize: 12,
        color: StudioColors.textSecondary,
        height: 1.35,
      ),
      labelMedium: TextStyle(
        fontSize: 12,
        fontWeight: FontWeight.w600,
        color: StudioColors.textSecondary,
      ),
      labelSmall: TextStyle(
        fontSize: 11,
        fontWeight: FontWeight.w500,
        color: StudioColors.textMuted,
      ),
    ),
    sliderTheme: SliderThemeData(
      activeTrackColor: StudioColors.cyan,
      inactiveTrackColor: StudioColors.border,
      thumbColor: StudioColors.textPrimary,
      overlayColor: StudioColors.cyan.withValues(alpha: 0.16),
      trackHeight: 3.5,
      thumbShape: const RoundSliderThumbShape(enabledThumbRadius: 7),
    ),
    switchTheme: SwitchThemeData(
      thumbColor: WidgetStateProperty.resolveWith((states) {
        if (states.contains(WidgetState.selected)) {
          return const Color(0xFF04131A);
        }
        return StudioColors.textSecondary;
      }),
      trackColor: WidgetStateProperty.resolveWith((states) {
        if (states.contains(WidgetState.selected)) {
          return StudioColors.cyan;
        }
        return StudioColors.elevated;
      }),
      trackOutlineColor: WidgetStateProperty.all(StudioColors.border),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        backgroundColor: StudioColors.cyan,
        foregroundColor: const Color(0xFF04131A),
        textStyle: const TextStyle(
          fontFamily: 'Segoe UI',
          fontSize: 13,
          fontWeight: FontWeight.w600,
        ),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        foregroundColor: StudioColors.textPrimary,
        side: const BorderSide(color: StudioColors.border),
        textStyle: const TextStyle(
          fontFamily: 'Segoe UI',
          fontSize: 13,
          fontWeight: FontWeight.w500,
        ),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
      ),
    ),
    snackBarTheme: SnackBarThemeData(
      backgroundColor: StudioColors.elevated,
      contentTextStyle: const TextStyle(color: StudioColors.textPrimary),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(10),
        side: const BorderSide(color: StudioColors.border),
      ),
      behavior: SnackBarBehavior.floating,
    ),
  );
}
