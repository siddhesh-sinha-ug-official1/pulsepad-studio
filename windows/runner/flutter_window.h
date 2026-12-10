#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>

#include <memory>

#include "win32_window.h"

// A window that does nothing but host a Flutter view.
class FlutterWindow : public Win32Window {
 public:
  // Creates a new FlutterWindow hosting a Flutter view running |project|.
  explicit FlutterWindow(const flutter::DartProject& project);
  virtual ~FlutterWindow();

  // Registered Win32 message used to restore the single active app window across launches.
  static UINT GetSingleInstanceShowMessage() noexcept;

 protected:
  // Win32Window:
  bool OnCreate() override;
  void OnDestroy() override;
  LRESULT MessageHandler(HWND window, UINT const message, WPARAM const wparam,
                         LPARAM const lparam) noexcept override;

 private:
  void UnregisterDeviceNotify() noexcept;
  void RemoveA11yShield() noexcept;

  // The project to run.
  flutter::DartProject project_;

  // The Flutter instance hosted by this window.
  std::unique_ptr<flutter::FlutterViewController> flutter_controller_;

  // Child FLUTTERVIEW HWND and opt-out state for the Flutter 3.50.1
  // AccessibilityBridge WM_GETOBJECT crash-shield.
  HWND flutter_view_hwnd_ = nullptr;
  bool a11y_shield_installed_ = false;
  HDEVNOTIFY device_notify_hid_ = nullptr;
  HDEVNOTIFY device_notify_usb_ = nullptr;
  HDEVNOTIFY device_notify_bth_ = nullptr;
  UINT show_message_id_ = 0;
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
