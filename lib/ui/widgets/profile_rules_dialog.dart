import 'package:flutter/material.dart';
import 'package:pulsepad_studio/ui/theme/studio_theme.dart';
import 'package:pulsepad_studio/ui/view_models/studio_view_model.dart';
import 'package:pulsepad_studio/ui/widgets/studio_primitives.dart';

/// Dialog for creating custom profiles and linking `.exe` game rules for automatic profile switching.
class ProfileRulesDialog extends StatefulWidget {
  const ProfileRulesDialog({super.key, required this.vm});

  final StudioViewModel vm;

  @override
  State<ProfileRulesDialog> createState() => _ProfileRulesDialogState();
}

class _ProfileRulesDialogState extends State<ProfileRulesDialog> {
  final _newNameCtrl = TextEditingController();
  final _newExeCtrl = TextEditingController();

  @override
  void dispose() {
    _newNameCtrl.dispose();
    _newExeCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.vm,
      builder: (context, _) {
        final vm = widget.vm;
        final profile = vm.currentProfile;

        return Dialog(
          backgroundColor: StudioColors.card,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(14),
            side: const BorderSide(color: StudioColors.border),
          ),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 560, maxHeight: 580),
            child: Padding(
              padding: const EdgeInsets.all(20),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Row(
                    children: [
                      const Icon(Icons.layers_rounded, color: StudioColors.cyan),
                      const SizedBox(width: 10),
                      Expanded(
                        child: Text(
                          'Profiles & Auto-Switch Game Rules',
                          style: Theme.of(context).textTheme.headlineSmall,
                        ),
                      ),
                      IconButton(
                        onPressed: () => Navigator.of(context).pop(),
                        icon: const Icon(Icons.close_rounded),
                      ),
                    ],
                  ),
                  const SizedBox(height: 6),
                  Flexible(
                    child: SingleChildScrollView(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            'Link game executables (like cod.exe or r5apex.exe) to "${profile.name}" so PulsePad switches automatically when your game window takes focus.',
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                          const SizedBox(height: 16),

                          // Auto-switch master toggle
                          Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 14,
                              vertical: 8,
                            ),
                            decoration: BoxDecoration(
                              color: StudioColors.surfaceInput,
                              borderRadius: BorderRadius.circular(10),
                              border: Border.all(color: StudioColors.border),
                            ),
                            child: Row(
                              children: [
                                Expanded(
                                  child: Column(
                                    crossAxisAlignment: CrossAxisAlignment.start,
                                    children: [
                                      Text(
                                        'Automatic Game Switching',
                                        style: Theme.of(
                                          context,
                                        ).textTheme.titleSmall,
                                      ),
                                      Text(
                                        vm.snapshot.foregroundExe.isNotEmpty
                                            ? 'Last active app: ${vm.snapshot.foregroundExe}'
                                            : 'Watches active Windows foreground app',
                                        style: Theme.of(
                                          context,
                                        ).textTheme.labelSmall,
                                      ),
                                    ],
                                  ),
                                ),
                                Switch(
                                  value: vm.profileStore.autoSwitchEnabled,
                                  onChanged: (v) => vm.setAutoSwitch(v),
                                ),
                              ],
                            ),
                          ),
                          const SizedBox(height: 16),

                          // Linked executables for current profile
                          Text(
                            'Games Linked to "${profile.name}"',
                            style: Theme.of(context).textTheme.titleSmall,
                          ),
                          const SizedBox(height: 8),
                          Row(
                            children: [
                              Expanded(
                                child: TextField(
                                  controller: _newExeCtrl,
                                  decoration: InputDecoration(
                                    hintText: 'e.g. cod.exe, eldenring.exe',
                                    isDense: true,
                                    filled: true,
                                    fillColor: StudioColors.surfaceInput,
                                    border: OutlineInputBorder(
                                      borderRadius: BorderRadius.circular(10),
                                      borderSide: const BorderSide(
                                        color: StudioColors.border,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                              const SizedBox(width: 8),
                              FilledButton(
                                onPressed: () {
                                  final exe = _newExeCtrl.text
                                      .trim()
                                      .toLowerCase();
                                  if (exe.isEmpty) return;
                                  final normalized = exe.endsWith('.exe')
                                      ? exe
                                      : '$exe.exe';
                                  if (!profile.linkedExecutables.contains(
                                    normalized,
                                  )) {
                                    vm.saveProfileEdits(
                                      profile.copyWith(
                                        linkedExecutables: [
                                          ...profile.linkedExecutables,
                                          normalized,
                                        ],
                                      ),
                                      flushNow: true,
                                    );
                                  }
                                  _newExeCtrl.clear();
                                },
                                child: const Text('Add Game'),
                              ),
                            ],
                          ),
                          const SizedBox(height: 10),
                          if (profile.linkedExecutables.isEmpty)
                            Text(
                              'No games linked yet - this profile activates when selected manually.',
                              style: Theme.of(context).textTheme.labelSmall,
                            )
                          else
                            ConstrainedBox(
                              constraints: const BoxConstraints(maxHeight: 104),
                              child: SingleChildScrollView(
                                child: Wrap(
                                  spacing: 8,
                                  runSpacing: 8,
                                  children: [
                                    for (final exe in profile.linkedExecutables)
                                      InputChip(
                                        label: Text(exe),
                                        backgroundColor: StudioColors.elevated,
                                        side: const BorderSide(
                                          color: StudioColors.border,
                                        ),
                                        onDeleted: () {
                                          vm.saveProfileEdits(
                                            profile.copyWith(
                                              linkedExecutables: profile
                                                  .linkedExecutables
                                                  .where((e) => e != exe)
                                                  .toList(),
                                            ),
                                            flushNow: true,
                                          );
                                        },
                                      ),
                                  ],
                                ),
                              ),
                            ),
                          const Divider(height: 24),

                          // Duplicate current profile into a brand-new custom profile
                          Text(
                            'Create New Custom Profile',
                            style: Theme.of(context).textTheme.titleSmall,
                          ),
                          const SizedBox(height: 8),
                          Row(
                            children: [
                              Expanded(
                                child: TextField(
                                  controller: _newNameCtrl,
                                  decoration: InputDecoration(
                                    hintText:
                                        'Profile name (e.g. Warzone Ranked)',
                                    isDense: true,
                                    filled: true,
                                    fillColor: StudioColors.surfaceInput,
                                    border: OutlineInputBorder(
                                      borderRadius: BorderRadius.circular(10),
                                      borderSide: const BorderSide(
                                        color: StudioColors.border,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                              const SizedBox(width: 8),
                              FilledButton.icon(
                                onPressed: () async {
                                  final name = _newNameCtrl.text.trim();
                                  if (name.isEmpty) return;
                                  await vm.createCustomProfile(name, profile);
                                  _newNameCtrl.clear();
                                },
                                icon: const Icon(Icons.add_rounded, size: 17),
                                label: const Text('Create'),
                              ),
                            ],
                          ),
                          if (!profile.builtIn) ...[
                            const SizedBox(height: 12),
                            Align(
                              alignment: Alignment.centerRight,
                              child: TextButton.icon(
                                style: TextButton.styleFrom(
                                  foregroundColor: StudioColors.crimson,
                                ),
                                onPressed: () =>
                                    vm.deleteCustomProfile(profile.id),
                                icon: const Icon(
                                  Icons.delete_outline_rounded,
                                  size: 17,
                                ),
                                label: Text('Delete "${profile.name}"'),
                              ),
                            ),
                          ],
                          const SizedBox(height: 10),
                          const Align(
                            alignment: Alignment.centerRight,
                            child: StatusBadge(
                              label: 'Profiles save automatically on this PC',
                              color: StudioColors.textSecondary,
                              icon: Icons.save_outlined,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}
