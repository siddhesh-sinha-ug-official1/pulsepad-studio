/// Immutable domain models for PulsePad Studio's offline-by-default Component Package Manager
/// & Verified In-Place Self-Updater (`components_query`, `components_check_updates`,
/// `components_task_status`, `components_install_or_update`, `components_uninstall`,
/// `components_cancel_task`).
library;

enum ComponentId {
  pulsepadStudio('pulsepad_studio', 'PulsePad Studio'),
  vigembus('vigembus', 'ViGEmBus Virtual Controller Driver'),
  hidhide('hidhide', 'HidHide Double-Input Shield'),
  vcredistX64('vcredist_x64', 'Microsoft Visual C++ x64 Runtime');

  const ComponentId(this.wireName, this.defaultTitle);
  final String wireName;
  final String defaultTitle;

  static ComponentId? fromWire(String? raw) {
    for (final v in values) {
      if (v.wireName == raw) return v;
    }
    return null;
  }
}

enum ComponentInstallMode {
  installed('installed', 'Installed'),
  portable('portable', 'Portable'),
  systemDriver('system_driver', 'System Driver'),
  systemRuntime('system_runtime', 'System Runtime'),
  notInstalled('not_installed', 'Not Installed');

  const ComponentInstallMode(this.wireName, this.label);
  final String wireName;
  final String label;

  static ComponentInstallMode fromWire(String? raw) {
    for (final v in values) {
      if (v.wireName == raw) return v;
    }
    return ComponentInstallMode.notInstalled;
  }
}

enum ComponentUpdateStatus {
  unknown('unknown', 'Not Checked'),
  notInstalled('not_installed', 'Not Installed'),
  upToDate('up_to_date', 'Up to Date'),
  updateAvailable('update_available', 'Update Available'),
  checkFailed('check_failed', 'Check Failed');

  const ComponentUpdateStatus(this.wireName, this.label);
  final String wireName;
  final String label;

  static ComponentUpdateStatus fromWire(String? raw) {
    for (final v in values) {
      if (v.wireName == raw) return v;
    }
    return ComponentUpdateStatus.unknown;
  }
}

enum ComponentTaskState {
  idle('idle'),
  running('running'),
  succeeded('succeeded'),
  failed('failed'),
  cancelled('cancelled');

  const ComponentTaskState(this.wireName);
  final String wireName;

  static ComponentTaskState fromWire(String? raw) {
    for (final v in values) {
      if (v.wireName == raw) return v;
    }
    return ComponentTaskState.idle;
  }
}

enum ComponentTaskPhase {
  idle('idle'),
  checking('checking'),
  downloading('downloading'),
  verifying('verifying'),
  preparingSafety('preparing_safety'),
  runningInstaller('running_installer'),
  applying('applying'),
  complete('complete');

  const ComponentTaskPhase(this.wireName);
  final String wireName;

  static ComponentTaskPhase fromWire(String? raw) {
    for (final v in values) {
      if (v.wireName == raw) return v;
    }
    return ComponentTaskPhase.idle;
  }
}

class ComponentEntryModel {
  const ComponentEntryModel({
    required this.id,
    required this.displayName,
    required this.publisher,
    required this.installed,
    required this.installMode,
    this.installedVersion,
    this.latestVersion,
    required this.updateStatus,
    required this.healthSummary,
    required this.requiresAdmin,
    required this.rebootMayBeRequired,
    required this.canInstallOrUpdate,
    required this.canUninstall,
    required this.releaseUrl,
    this.checkError,
  });

  final ComponentId id;
  final String displayName;
  final String publisher;
  final bool installed;
  final ComponentInstallMode installMode;
  final String? installedVersion;
  final String? latestVersion;
  final ComponentUpdateStatus updateStatus;
  final String healthSummary;
  final bool requiresAdmin;
  final bool rebootMayBeRequired;
  final bool canInstallOrUpdate;
  final bool canUninstall;
  final String releaseUrl;
  final String? checkError;

  factory ComponentEntryModel.fromJson(Map<String, dynamic> j) {
    final id = ComponentId.fromWire(j['id'] as String?) ?? ComponentId.pulsepadStudio;
    return ComponentEntryModel(
      id: id,
      displayName: (j['display_name'] as String?) ?? id.defaultTitle,
      publisher: (j['publisher'] as String?) ?? '',
      installed: j['installed'] == true,
      installMode: ComponentInstallMode.fromWire(j['install_mode'] as String?),
      installedVersion: j['installed_version'] as String?,
      latestVersion: j['latest_version'] as String?,
      updateStatus: ComponentUpdateStatus.fromWire(j['update_status'] as String?),
      healthSummary: (j['health_summary'] as String?) ?? '',
      requiresAdmin: j['requires_admin'] == true,
      rebootMayBeRequired: j['reboot_may_be_required'] == true,
      canInstallOrUpdate: j['can_install_or_update'] != false,
      canUninstall: j['can_uninstall'] == true,
      releaseUrl: (j['release_url'] as String?) ?? '',
      checkError: j['check_error'] as String?,
    );
  }
}

class ComponentInventoryModel {
  const ComponentInventoryModel({
    this.appVersion = '2.3.0',
    this.installMode = ComponentInstallMode.portable,
    this.installDir = '',
    this.lastCheckedUnixS,
    this.lastUpdateError,
    this.entries = const [],
  });

  static const empty = ComponentInventoryModel();

  final String appVersion;
  final ComponentInstallMode installMode;
  final String installDir;
  final int? lastCheckedUnixS;
  final String? lastUpdateError;
  final List<ComponentEntryModel> entries;

  ComponentEntryModel? entryById(ComponentId id) {
    for (final e in entries) {
      if (e.id == id) return e;
    }
    return null;
  }

  bool get appUpdateAvailable =>
      entryById(ComponentId.pulsepadStudio)?.updateStatus ==
      ComponentUpdateStatus.updateAvailable;

  String? get appLatestVersion =>
      entryById(ComponentId.pulsepadStudio)?.latestVersion;

  int get availableUpdateCount => entries
      .where((e) => e.updateStatus == ComponentUpdateStatus.updateAvailable)
      .length;

  factory ComponentInventoryModel.fromJson(Map<String, dynamic> j) {
    final rawEntries = (j['entries'] as List<dynamic>?) ?? const [];
    return ComponentInventoryModel(
      appVersion: (j['app_version'] as String?) ?? '2.3.0',
      installMode: ComponentInstallMode.fromWire(j['install_mode'] as String?),
      installDir: (j['install_dir'] as String?) ?? '',
      lastCheckedUnixS: (j['last_checked_unix_s'] as num?)?.toInt(),
      lastUpdateError: j['last_update_error'] as String?,
      entries: rawEntries
          .whereType<Map<String, dynamic>>()
          .map(ComponentEntryModel.fromJson)
          .toList(growable: false),
    );
  }
}

class ComponentTaskStatusModel {
  const ComponentTaskStatusModel({
    this.state = ComponentTaskState.idle,
    this.phase = ComponentTaskPhase.idle,
    this.component,
    this.action = '',
    this.message = '',
    this.bytesDone = 0,
    this.bytesTotal = 0,
    this.cancellable = false,
    this.requiresAppExit = false,
    this.rebootRecommended = false,
    this.error,
  });

  static const idle = ComponentTaskStatusModel();

  final ComponentTaskState state;
  final ComponentTaskPhase phase;
  final ComponentId? component;
  final String action;
  final String message;
  final int bytesDone;
  final int bytesTotal;
  final bool cancellable;
  final bool requiresAppExit;
  final bool rebootRecommended;
  final String? error;

  bool get isRunning => state == ComponentTaskState.running;

  bool get isTerminal =>
      state == ComponentTaskState.succeeded ||
      state == ComponentTaskState.failed ||
      state == ComponentTaskState.cancelled;

  double? get progressFraction {
    if (phase == ComponentTaskPhase.downloading && bytesTotal > 0) {
      return (bytesDone / bytesTotal).clamp(0.0, 1.0);
    }
    return null;
  }

  factory ComponentTaskStatusModel.fromJson(Map<String, dynamic> j) {
    return ComponentTaskStatusModel(
      state: ComponentTaskState.fromWire(j['state'] as String?),
      phase: ComponentTaskPhase.fromWire(j['phase'] as String?),
      component: ComponentId.fromWire(j['component'] as String?),
      action: (j['action'] as String?) ?? '',
      message: (j['message'] as String?) ?? '',
      bytesDone: (j['bytes_done'] as num?)?.toInt() ?? 0,
      bytesTotal: (j['bytes_total'] as num?)?.toInt() ?? 0,
      cancellable: j['cancellable'] == true,
      requiresAppExit: j['requires_app_exit'] == true,
      rebootRecommended: j['reboot_recommended'] == true,
      error: j['error'] as String?,
    );
  }
}
