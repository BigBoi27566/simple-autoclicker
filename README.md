# Simple AutoClicker

A lightweight, single-binary native Windows autoclicker written in Rust using direct Win32 APIs with zero external crate dependencies.

## Features

- **Custom Toggle Hotkey**: Bind any keyboard key or mouse button (except `Left Mouse`) to start and stop automation globally (`F6` by default, `Esc` to cancel binding).
- **Mouse & Keyboard Automation**: Automate `Left Mouse`, `Right Mouse`, `Middle Mouse`, `Mouse X1/X2`, or any keyboard key (including extended navigation/arrow keys).
- **Safety Validation**: Prevents binding the same key for both toggle and target, and disallows `Left Mouse` as the toggle hotkey so the UI remains clickable.
- **5–100 CPS Precision**: Uses `timeBeginPeriod(1)` with a running deadline and sub-millisecond spin-wait for accurate click/key rates from 5 to 100 CPS.
- **Save as Default**: Persists your toggle hotkey, target key, and CPS to `autoclicker.cfg` next to the executable and restores them on launch.
- **Native Dark UI**: Matte-slate and amber Win32 interface with dark title bar, minimize button, `-`/`+` CPS stepper, live status indicator, and custom embedded icon.

## Project Structure

- `src/main.rs` — Win32 UI, `GetAsyncKeyState` toggle watcher, temporary `WH_KEYBOARD_LL`/`WH_MOUSE_LL` key-capture hooks, `SendInput` worker, config persistence, and unit tests.
- `build.rs` & `app.rc` — Compiles `icon.ico` into the Windows executable resource when Windows SDK `rc.exe` is present.
- `icon.ico` — Multi-size (`16×16`, `32×32`, `48×48`, `256×256`) application icon.
- `Cargo.toml` — Zero-dependency package manifest with size-optimized LTO release profile.

## Building & Testing

### Prerequisites
- Rust toolchain (`cargo` / `rustc`) on Windows (`x86_64-pc-windows-msvc`)
- Optional: Windows 10/11 SDK (`rc.exe`) to embed `icon.ico` into the `.exe`

### Commands

```powershell
# Run unit tests
cargo test

# Build single standalone release executable
cargo build --release
```

The release binary is output to `target/release/autoclicker.exe`.

## Notes

- To send clicks or keystrokes into an elevated (Run as Administrator) window, run `autoclicker.exe` as Administrator as well (Windows UIPI restriction).
- **Save as Default** writes `autoclicker.cfg` in the same directory as `autoclicker.exe`, which requires write permission in that folder.
