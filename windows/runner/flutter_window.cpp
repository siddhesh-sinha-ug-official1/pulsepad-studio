#include "flutter_window.h"

#include <commctrl.h>
#include <dbt.h>
#include <flutter_windows.h>
#include <shellapi.h>
#include <windows.h>

#include <cwchar>
#include <optional>

#include "flutter/generated_plugin_registrant.h"

namespace {
constexpr UINT_PTR kA11yShieldSubclassId = 0x50504131;  // 'PPA1'
constexpr int kMinLogicalWidth = 960;
constexpr int kMinLogicalHeight = 640;

// Standard Windows HID, USB Device, and Bluetooth Radio interface class GUIDs so USB Xbox/dongles
// and Bluetooth controllers wake the supervisor immediately on connect/disconnect.
constexpr GUID kGuidDevInterfaceHid = {
    0x4D1E55B2,
    0xF16F,
    0x11CF,
    {0x88, 0xCB, 0x00, 0x11, 0x11, 0x00, 0x00, 0x30},
};
constexpr GUID kGuidDevInterfaceUsbDevice = {
    0xA5DCBF10,
    0x6530,
    0x11D2,
    {0x90, 0x1F, 0x00, 0xC0, 0x4F, 0xB9, 0x51, 0xED},
};
constexpr GUID kGuidBthPortDeviceInterface = {
    0x0850302A,
    0xB344,
    0x4FDA,
    {0x9B, 0xE9, 0x90, 0x57, 0x6B, 0x8D, 0x46, 0xF0},
};

HDEVNOTIFY RegisterDeviceClassNotify(HWND hwnd, const GUID& guid) noexcept {
  DEV_BROADCAST_DEVICEINTERFACE_W filter{};
  filter.dbcc_size = sizeof(filter);
  filter.dbcc_devicetype = DBT_DEVTYP_DEVICEINTERFACE;
  filter.dbcc_classguid = guid;
  return ::RegisterDeviceNotificationW(hwnd, &filter,
                                       DEVICE_NOTIFY_WINDOW_HANDLE);
}

void EmergencyStopPulsePadNativeEngine(unsigned char active) noexcept {
  HMODULE mod = ::GetModuleHandleW(L"pulsepad_engine.dll");
  if (mod == nullptr) {
    return;
  }
  using EStopFn = int(__cdecl*)(unsigned char);
  auto fn = reinterpret_cast<EStopFn>(
      ::GetProcAddress(mod, "pulsepad_emergency_stop_active"));
  if (fn != nullptr) {
    fn(active);
  }
}

void NotifyPulsePadDeviceChange() noexcept {
  HMODULE mod = ::GetModuleHandleW(L"pulsepad_engine.dll");
  if (mod == nullptr) {
    return;
  }
  using NotifyFn = int(__cdecl*)();
  auto fn = reinterpret_cast<NotifyFn>(
      ::GetProcAddress(mod, "pulsepad_notify_device_change_active"));
  if (fn != nullptr) {
    fn();
  }
}

// Deterministic synchronous native teardown before Flutter controller unwinds so
// profiles flush, HID OVERLAPPED IRPs disarm, and HidHide cloaks revert cleanly.
void ShutdownPulsePadNativeEngine() noexcept {
  HMODULE mod = ::GetModuleHandleW(L"pulsepad_engine.dll");
  if (mod == nullptr) {
    return;
  }
  using DestroyFn = int(__cdecl*)();
  auto fn = reinterpret_cast<DestroyFn>(
      ::GetProcAddress(mod, "pulsepad_engine_destroy_active"));
  if (fn != nullptr) {
    fn();
  }
}

bool HasEnableAccessibilityFlag() noexcept {
  const wchar_t* cmd = ::GetCommandLineW();
  if (cmd == nullptr) {
    return false;
  }
  int argc = 0;
  wchar_t** argv = ::CommandLineToArgvW(cmd, &argc);
  if (argv == nullptr) {
    return false;
  }
  bool enabled = false;
  for (int i = 1; i < argc; ++i) {
    if (::wcscmp(argv[i], L"--enable-accessibility") == 0) {
      enabled = true;
      break;
    }
  }
  ::LocalFree(argv);
  return enabled;
}

// Guards strictly the child `FLUTTERVIEW` HWND against the known Flutter 3.50.1
// Windows engine access violation (`accessibility_bridge.cc`, 0xc0000005 null
// AXNode dereference) when Windows 11 background UIA/IME/game-overlay probes
// query client or child automation trees, while preserving top-level non-client
// Snap Layouts / titlebar UIA.
LRESULT CALLBACK FlutterViewA11yShieldProc(HWND hwnd, UINT msg, WPARAM wparam,
                                           LPARAM lparam,
                                           UINT_PTR subclass_id,
                                           DWORD_PTR /*ref_data*/) noexcept {
  if (msg == WM_GETOBJECT) {
    // Block ALL WM_GETOBJECT queries on the child FLUTTERVIEW (OBJID_CLIENT,
    // UiaRootObjectId, OBJID_CARET, and positive child AXNode IDs) whenever
    // --enable-accessibility was not explicitly requested.
    return 0;
  }
  if (msg == WM_NCDESTROY) {
    ::RemoveWindowSubclass(hwnd, FlutterViewA11yShieldProc, subclass_id);
  }
  return ::DefSubclassProc(hwnd, msg, wparam, lparam);
}
}  // namespace

FlutterWindow::FlutterWindow(const flutter::DartProject& project)
    : project_(project) {}

FlutterWindow::~FlutterWindow() {
  Destroy();
}

// static
UINT FlutterWindow::GetSingleInstanceShowMessage() noexcept {
  static const UINT kMsg =
      ::RegisterWindowMessageW(L"PulsePadStudio_ShowWindow_v2");
  return kMsg;
}

void FlutterWindow::UnregisterDeviceNotify() noexcept {
  if (device_notify_hid_ != nullptr) {
    ::UnregisterDeviceNotification(device_notify_hid_);
    device_notify_hid_ = nullptr;
  }
  if (device_notify_usb_ != nullptr) {
    ::UnregisterDeviceNotification(device_notify_usb_);
    device_notify_usb_ = nullptr;
  }
  if (device_notify_bth_ != nullptr) {
    ::UnregisterDeviceNotification(device_notify_bth_);
    device_notify_bth_ = nullptr;
  }
}

void FlutterWindow::RemoveA11yShield() noexcept {
  if (a11y_shield_installed_ && flutter_view_hwnd_ != nullptr) {
    if (::IsWindow(flutter_view_hwnd_)) {
      ::RemoveWindowSubclass(flutter_view_hwnd_, FlutterViewA11yShieldProc,
                             kA11yShieldSubclassId);
    }
    a11y_shield_installed_ = false;
  }
  flutter_view_hwnd_ = nullptr;
}

bool FlutterWindow::OnCreate() {
  if (!Win32Window::OnCreate()) {
    return false;
  }

  RECT frame = GetClientArea();

  flutter_controller_ = std::make_unique<flutter::FlutterViewController>(
      frame.right - frame.left, frame.bottom - frame.top, project_);
  if (!flutter_controller_->engine() || !flutter_controller_->view()) {
    return false;
  }
  RegisterPlugins(flutter_controller_->engine());

  flutter_view_hwnd_ = flutter_controller_->view()->GetNativeWindow();
  if (flutter_view_hwnd_ != nullptr && !HasEnableAccessibilityFlag()) {
    a11y_shield_installed_ =
        ::SetWindowSubclass(flutter_view_hwnd_, FlutterViewA11yShieldProc,
                            kA11yShieldSubclassId, 0) == TRUE;
  }

  // Register HID, USB, and Bluetooth radio interface arrival/removal notifications so the
  // Rust supervisor wakes immediately for Sony HID, Xbox USB/Wireless Adapter, and BT hotplug.
  HWND top_hwnd = GetHandle();
  if (top_hwnd != nullptr) {
    device_notify_hid_ =
        RegisterDeviceClassNotify(top_hwnd, kGuidDevInterfaceHid);
    device_notify_usb_ =
        RegisterDeviceClassNotify(top_hwnd, kGuidDevInterfaceUsbDevice);
    device_notify_bth_ =
        RegisterDeviceClassNotify(top_hwnd, kGuidBthPortDeviceInterface);

    show_message_id_ = GetSingleInstanceShowMessage();
    if (show_message_id_ != 0) {
      CHANGEFILTERSTRUCT cfs{};
      cfs.cbSize = sizeof(cfs);
      ::ChangeWindowMessageFilterEx(top_hwnd, show_message_id_, MSGFLT_ALLOW,
                                    &cfs);
    }
  }

  SetChildContent(flutter_view_hwnd_);

  flutter_controller_->engine()->SetNextFrameCallback([&]() {
    this->Show();
  });

  flutter_controller_->ForceRedraw();

  return true;
}

void FlutterWindow::OnDestroy() {
  UnregisterDeviceNotify();
  RemoveA11yShield();

  // Order invariant: disarm & shut down native engine FIRST (flushing profiles
  // and uncloaking HidHide) before resetting FlutterViewController.
  EmergencyStopPulsePadNativeEngine(1);
  ShutdownPulsePadNativeEngine();

  if (flutter_controller_) {
    flutter_controller_.reset();
  }

  Win32Window::OnDestroy();
}

LRESULT
FlutterWindow::MessageHandler(HWND hwnd, UINT const message,
                              WPARAM const wparam,
                              LPARAM const lparam) noexcept {
  if (show_message_id_ != 0 && message == show_message_id_) {
    if (::IsIconic(hwnd)) {
      ::ShowWindow(hwnd, SW_RESTORE);
    } else {
      ::ShowWindow(hwnd, SW_SHOW);
    }
    ::SetForegroundWindow(hwnd);
    return 0;
  }

  if (message == WM_GETMINMAXINFO && lparam != 0) {
    auto* mmi = reinterpret_cast<MINMAXINFO*>(lparam);
    HMONITOR mon = ::MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    UINT dpi = FlutterDesktopGetDpiForMonitor(mon);
    if (dpi == 0) {
      dpi = 96;
    }
    const double scale = static_cast<double>(dpi) / 96.0;
    mmi->ptMinTrackSize.x = static_cast<LONG>(kMinLogicalWidth * scale);
    mmi->ptMinTrackSize.y = static_cast<LONG>(kMinLogicalHeight * scale);
    return 0;
  }

  if (message == WM_DEVICECHANGE) {
    if (wparam == DBT_DEVICEARRIVAL || wparam == DBT_DEVICEREMOVECOMPLETE ||
        wparam == DBT_DEVNODES_CHANGED) {
      NotifyPulsePadDeviceChange();
    }
  }

  if (message == WM_QUERYENDSESSION) {
    return TRUE;
  }

  if (message == WM_ENDSESSION) {
    if (wparam == TRUE) {
      EmergencyStopPulsePadNativeEngine(1);
      UnregisterDeviceNotify();
      RemoveA11yShield();
      ShutdownPulsePadNativeEngine();
      flutter_controller_.reset();
      ::PostQuitMessage(0);
    }
    return 0;
  }

  // Never forward top-level WM_GETOBJECT into Flutter's Windows embedder while
  // the accessibility shield is active; DefWindowProc still serves non-client
  // titlebar / Snap Layouts UIA cleanly without awakening accessibility_bridge.cc.
  if (flutter_controller_ &&
      !(a11y_shield_installed_ && message == WM_GETOBJECT)) {
    std::optional<LRESULT> result =
        flutter_controller_->HandleTopLevelWindowProc(hwnd, message, wparam,
                                                      lparam);
    if (result) {
      return *result;
    }
  }

  switch (message) {
    case WM_FONTCHANGE:
      if (flutter_controller_ && flutter_controller_->engine()) {
        flutter_controller_->engine()->ReloadSystemFonts();
      }
      break;
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
