# Contributing to Skyhand

Skyhand is a Rust workspace with a native GPUI interface. The desktop app is
the default Cargo target. A clean profile starts in built-in command mode.
Development and automated tests require no provider credentials.

## Prerequisites

Install Git, [rustup](https://rustup.rs/), CMake and Clang with libclang.
Rustup reads the compiler and component versions from
[rust-toolchain.toml](rust-toolchain.toml).

### macOS

Install Xcode Command Line Tools with `xcode-select --install`. Install CMake
with `brew install cmake` if you use Homebrew. The supported deployment target
is macOS 14 or later.

To test a local copy with its own permissions and data, package an isolated
preview. For repeat testing, first set `SKYHAND_PREVIEW_SIGN_IDENTITY` to
the 40-character fingerprint of an Apple Development identity from
`security find-identity -v -p codesigning`. Use the same identity for each
update. Without it, the package uses ad hoc
signing and [macOS can require fresh privacy grants after each build](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).
This option only works for isolated local previews. It cannot sign releases.

```sh
version=0.2.7-preview.4
SKYHAND_ISOLATED_PREVIEW=1 SKYHAND_VERSION="$version" MACOSX_DEPLOYMENT_TARGET=14.0 \
  cargo build --release --workspace --locked
python3 scripts/notices.py "$(rustc -vV | awk '/^host:/ {print $2}')" > target/release/THIRD_PARTY_NOTICES.txt
SKYHAND_DIST_DIR=dist/preview bash scripts/package-macos.sh "$version" 4
```

Before replacing a Mac installation, compare both signed bundles. The
check validates the app and both helpers against each other's macOS
[designated requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).
It never launches either copy or changes privacy settings.

```sh
bash scripts/check-macos-update.sh /Applications/Skyhand.app /Volumes/Skyhand/Skyhand.app
```

Set `SKYHAND_PREVIOUS_APP` to the old bundle path when packaging to fail
the build on a mismatch. Without that variable, local packaging warns if
an installed copy in Applications has an incompatible identity. Matching
signatures cannot restore a revoked grant. Use the same Apple Development
identity for previews and the same Developer ID team for releases.
Run `bash scripts/test-macos-update.sh` for disposable test bundles.

### Windows

Use the x64 MSVC Rust toolchain. Install Visual Studio Build Tools with the
Desktop development with C++ workload, the Windows SDK, LLVM and CMake. If
bindgen cannot find libclang, set `LIBCLANG_PATH` to the folder containing
`libclang.dll`, typically `C:\Program Files\LLVM\bin`.

### Linux

On Ubuntu or Debian, install the native build dependencies and X11 runtime.

```sh
sudo apt update
sudo apt install build-essential cmake clang libclang-dev pkg-config \
  libasound2-dev libdbus-1-dev libfontconfig1-dev libfreetype6-dev \
  libxkbcommon-x11-dev libxcb1-dev libwayland-dev libx11-dev libssl-dev \
  at-spi2-core libvulkan1 mesa-vulkan-drivers
```

Use a local Xorg session, a window manager that exposes the active window and
applications that expose controls through AT-SPI2. Use the first keyboard
layout with Caps Lock off for simulated typing. Storing optional API keys
requires a running Secret Service provider.

## Development

```sh
cargo run --locked
cargo run --locked -p skyhand-cli -- --help
cargo build --locked --workspace
```

Set `SKYHAND_HOME` to a fresh private directory for test data. On Unix it must
be owned by your user with mode `0700`. This isolates the database and worker
socket. It does **not** isolate real desktop input, operating system credentials
or files in Downloads. Use disposable windows and data for live checks.

| Crate | Responsibility |
| --- | --- |
| [app](crates/app) | GPUI windows, task entry, tray and permissions |
| [core](crates/core) | Task state, safety policy, schedules and SQLite storage |
| [perception](crates/perception), [actuation](crates/actuation), [overlay](crates/overlay) | Native desktop observation, input and visual guidance |
| [brains](crates/brains), [inference](crates/inference) | Built-in commands, model integrations and local speech |
| [skills](crates/skills) | Skills and MCP servers from other assistants, and installing new ones |
| [daemon](crates/daemon) | Background execution, approvals and local IPC |
| [session](crates/session) | Task execution, session states, modes and the emergency stop |
| [cli](crates/cli), [mcp](crates/mcp) | Commands and the MCP protocol |

## Checks

Run the Rust checks on your development platform. Tests use local sockets and
mock providers. One optional Vision test needs a working macOS Vision runtime.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

On Linux, the integration test launches a disposable GTK form in Xvfb with
its own D-Bus session. It checks observation, text entry, clicks, scrolling,
input takeover, approval holds and password-field protection.

```sh
sudo apt install dbus-x11 xvfb xauth openbox xdotool python3-gi gir1.2-gtk-3.0 fonts-dejavu-core
cargo build --locked --workspace
/usr/bin/python3 scripts/test-linux-desktop.py target/debug/skyhand
```

### Checking local models on macOS

On Apple silicon, install the current build in Applications. Download
the speech files and Qwen3-VL, pin the built-in model, then turn on
**Local only**. With Rust dependencies already cached, run

```sh
python3 scripts/test-macos-local.py
```

The script uses the installed Skyhand command and builds the matching
workspace tests offline. It checks that macOS blocks IP connections
before running inference. The models use a private Unix socket. Test
processes inherit no API keys or developer CLI paths. The checks use the
Samantha voice, synthetic controls, and the saved NASA photo page. They
never open the microphone, capture the desktop or send input to apps.
Run the [live checklist](docs/browser-verification.md#try-a-hands-free-run)
separately to verify microphone access and control permissions.

## Pull requests

- Describe the user-visible change, the operating systems tested and any gaps.
- Include a regression test for changes to approval, input or task recovery.
- Keep Ask and Guide free of input and route Control changes through the shared
  policy. Report new steps to the session `Controller`, so that Stop reaches them.
- Remove credentials, task history, personal screenshots and window titles from
  logs and examples. Use a minimal reproduction with synthetic data.
