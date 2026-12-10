#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>

#include "flutter_window.h"
#include "utils.h"

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  // Single-instance Win32 mutex so two app instances (including across UAC elevation boundaries)
  // never collide on a physical Sony HID handle.
  HANDLE single_instance_mutex =
      ::CreateMutexW(nullptr, TRUE, L"Local\\PulsePadStudio_SingleInstance_v2");
  DWORD mutex_err = ::GetLastError();
  bool already_running =
      (single_instance_mutex != nullptr && mutex_err == ERROR_ALREADY_EXISTS) ||
      (single_instance_mutex == nullptr && mutex_err == ERROR_ACCESS_DENIED);
  if (already_running) {
    const UINT show_msg = FlutterWindow::GetSingleInstanceShowMessage();
    if (show_msg != 0) {
      HWND existing = nullptr;
      for (int attempt = 0; attempt < 5; ++attempt) {
        existing = ::FindWindowW(L"PULSEPAD_STUDIO_MAIN_WINDOW", L"PulsePad Studio");
        if (existing != nullptr) {
          break;
        }
        ::Sleep(50);
      }
      if (existing != nullptr) {
        DWORD owner_pid = 0;
        ::GetWindowThreadProcessId(existing, &owner_pid);
        if (owner_pid != 0) {
          ::AllowSetForegroundWindow(owner_pid);
        }
        DWORD_PTR res = 0;
        ::SendMessageTimeoutW(existing, show_msg, 0, 0, SMTO_ABORTIFHUNG, 1000, &res);
      }
    }
    if (single_instance_mutex != nullptr) {
      ::CloseHandle(single_instance_mutex);
    }
    return EXIT_SUCCESS;
  }

  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM STA for Flutter runner; native Rust engine isolates all COM/WASAPI onto dedicated MTA threads.
  HRESULT com_hr = ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  Win32Window::Point origin(60, 60);
  Win32Window::Size size(1360, 840);
  if (!window.Create(L"PulsePad Studio", origin, size)) {
    if (SUCCEEDED(com_hr)) {
      ::CoUninitialize();
    }
    if (single_instance_mutex != nullptr) {
      ::ReleaseMutex(single_instance_mutex);
      ::CloseHandle(single_instance_mutex);
    }
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0) > 0) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  // Explicitly tear down the window (triggering FlutterWindow::OnDestroy ->
  // E-STOP + native engine shutdown + HidHide uncloak) BEFORE CoUninitialize()
  // and BEFORE releasing the single-instance mutex (handles programmatic exitApplication()).
  window.Destroy();

  if (SUCCEEDED(com_hr)) {
    ::CoUninitialize();
  }
  if (single_instance_mutex != nullptr) {
    ::ReleaseMutex(single_instance_mutex);
    ::CloseHandle(single_instance_mutex);
  }
  return EXIT_SUCCESS;
}
