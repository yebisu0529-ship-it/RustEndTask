# RustEndTask (`ret`) v0.1.2

**English** | [日本語](README.ja.md)

Right-click any running app icon on the Windows 10 or Windows 11 taskbar and click **End task** immediately to force-kill its process tree without opening Task Manager.

- **One-command PowerShell install** with SHA-256 verification against `SHA256SUMS.txt`.
- **Works on Windows 10 and Windows 11** without DLL injection or `explorer.exe` restarts.
- **Native Jump List stays intact:** `ret-host.exe` docks a Fluent-styled, dark/light-theme-aware **End task** bar right beside or above Windows's native right-click menu.
- **Automatic Windows UI language detection:** displays **タスクを終了** on Japanese Windows, **End task** on English Windows, **结束任务** / **結束工作** on Chinese, **작업 끝내기** on Korean, and 25+ other Task Manager localizations automatically.
- **Safe process-tree termination:** kills the target app and its child workers (`TerminateProcess`), shields critical Windows processes (`explorer.exe`, `dwm.exe`, `csrss.exe`, `winlogon.exe`, etc.), and prompts UAC (`runas`) only when killing an elevated process hits `ERROR_ACCESS_DENIED`.

---

## Quick Install (PowerShell One-Liner)

Run in PowerShell:

```powershell
irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/install.ps1 | iex
```

This downloads the latest release ZIP from GitHub Releases, verifies its SHA-256 checksum against `SHA256SUMS.txt`, installs `ret.exe` and `ret-host.exe` to `%LOCALAPPDATA%\RustEndTask\bin`, adds it to your user `PATH`, registers startup (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), and starts `ret-host.exe`.

### Install Options

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/install.ps1))) -NoStartup
```

- `-NoStartup`: skip registering Windows startup autorun
- `-NoPath`: skip adding `%LOCALAPPDATA%\RustEndTask\bin` to user `PATH`
- `-NoStart`: install files without starting `ret-host.exe`
- `-Version v0.1.2`: install a specific release tag
- `-InstallDir <Path>`: override install location (default `%LOCALAPPDATA%\RustEndTask`)

### Uninstall

```powershell
ret uninstall
```

Or via PowerShell:

```powershell
irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/uninstall.ps1 | iex
```

---

## Build from Source

Requires Rust (MSVC toolchain) on Windows:

```powershell
git clone https://github.com/yebisu0529-ship-it/RustEndTask.git
cd RustEndTask
cargo build --release --workspace
.\target\release\ret.exe install
```

---

## CLI Reference

```text
ret install [--no-startup] [--no-path] [--no-start]
ret uninstall
ret start | stop | status [--json]
ret run
ret kill --pid <PID>... [--tree] [--no-uac] [--silent] [--json]
ret i18n [--lang <TAG>] [--json]
ret doctor [--json]
ret logs [--lines N]
ret probe-taskbar [--json]
```

## How It Works

1. A zero-allocation `WH_MOUSE_LL` hook passes `WM_MOUSEMOVE` straight through and posts `WM_RBUTTONDOWN` / `WM_RBUTTONUP` coordinates to the hidden host window.
2. When a right-click lands on `Shell_TrayWnd` or `Shell_SecondaryTrayWnd`, a dedicated `COINIT_MULTITHREADED` UI Automation worker inspects the clicked taskbar button on press (with a Windows 11 XAML descendant hit-test fallback) and matches it across 5 tiers (`AUMID`, full `.exe` path, executable stem / package token, exact title / `FileDescription`, substring fallback), unwrapping `ApplicationFrameHost.exe` for UWP/Store apps.
3. Non-running pinned shortcuts, Start/Search/Widgets/System Tray icons, and protected shell processes (including `explorer.exe`) are ignored so the action bar only appears for killable running apps.
4. While the native Jump List opens, `ret-host.exe` measures monitor DPI and dark/light personalization settings and docks a `WS_EX_NOACTIVATE` Fluent bar directly above or beside the Jump List without stealing focus.
5. Clicking the bar dismisses the Jump List cleanly and terminates the matched process tree children-first with process-creation-time guards against PID reuse.

## Footprint

Built with `--release` (`lto = "fat"`, `codegen-units = 1`, `opt-level = 3`, `strip = true`):

- `ret-host.exe` (resident tray & hook daemon): `438,272 bytes` (`~428 KiB`)
- `ret.exe` (CLI & installer): `1,156,608 bytes` (`~1.10 MiB`)

## License

[MIT](LICENSE)
