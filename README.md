<p align="center">
  <img src="assets/logo.svg" width="96" height="96" alt="">
</p>
<h1 align="center">Skyhand</h1>
<p align="center">
  A native desktop assistant that can show you where to click or take the next step for you.
</p>
<p align="center">
  <a href="https://github.com/itfidele/skyhand/actions/workflows/release.yml"><img src="https://github.com/itfidele/skyhand/actions/workflows/release.yml/badge.svg?branch=main" alt="Desktop builds and tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-afea5c?style=flat" alt="MIT license"></a>
</p>
<p align="center">
  <a href="https://skyhand.nexttek.io">Website</a> ·
  <a href="https://github.com/itfidele/skyhand/releases">Downloads</a> ·
  <a href="#first-task">First task</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

**Start without an account.** Skyhand runs built-in commands on your computer
without signing in, entering an API key or downloading a model. Type the name
of a control to find it, or give one instruction at a time. Voice input and
AI models are optional.

<p align="center">
  <a href="assets/screenshots/new-task.png">
    <img src="assets/screenshots/new-task.png" width="780" alt="Skyhand on macOS with Find Search entered in New task and Point selected.">
  </a>
</p>

| Mode | Try this | What happens |
| --- | --- | --- |
| **Point** | `Find Search` | An on-screen pointer highlights the matching control without clicking it. |
| **Act** | `Click Search` | Skyhand clicks the named control if it can identify it. Sensitive actions pause for approval. |

> [!IMPORTANT]
> Start with **Point** in a window that contains no sensitive information.
> Supervise **Act**. Models can choose the wrong control, and automatic checks
> can miss sensitive content or risky actions.

## Installation

Choose the file ending shown below from [Downloads](https://github.com/itfidele/skyhand/releases).
Each filename starts with `Skyhand-<version>-`. If a build is unavailable or
your system requires a signed installer, you can [build from source](#build-from-source).

| Platform | Download ending | How to start |
| --- | --- | --- |
| macOS 14+ · Apple silicon | `macos-aarch64.dmg` | Open the disk image and drag **Skyhand** to **Applications**. |
| macOS 14+ · Intel | `macos-x86_64.dmg` | Open the disk image and drag **Skyhand** to **Applications**. |
| Windows 11 or Windows 10 version 2004+ · x64 | `windows-x86_64-setup.exe` | Run the per-user installer and open **Skyhand** from Start. |
| Ubuntu 22.04+ or Debian 12+ · x64 | `linux-x86_64.deb` | From the download folder, run `sudo apt install ./Skyhand-*-linux-x86_64.deb`. |
| Other compatible Linux distributions · x64 | `linux-x86_64.tar.gz` | Extract the archive, keep its folders together and run `bin/skyhand-app`. |

**Linux requires a local X11/Xorg session** with accessibility enabled through
AT-SPI2. Wayland, Xwayland and remote displays do not support desktop control.
The portable archive uses the host's shared libraries. See the
[Linux dependencies](CONTRIBUTING.md#linux).

Each release includes `SHA256SUMS`. Compare the entry for your download with
`shasum -a 256 <file>` on macOS, `Get-FileHash <file>` in PowerShell or
`sha256sum <file>` on Linux. Some builds may be unsigned. Check your operating system's publisher
prompt before opening a download.

## First task

1. Open a window with one control named **Search**. If the control has a
   different name, substitute that name in the command below.
2. Launch Skyhand. In **Permissions**, enable **Accessibility** for finding
   controls. **Screen Recording** lets Skyhand use screenshots when needed.
   **Input Monitoring** is required for Act. Click **Check again** after changes.
3. Click **New task**. Leave **Point** selected and enter `Find Search`.
4. Click **Start**, then switch to that window within **three seconds**.
   Look for the pointer and caption. Click **Open task inbox** on the floating
   bar to see the result.

### Built-in commands

Use the exact name that the app exposes to accessibility tools. If several
controls match, specify the role, such as `Search button` or `Search field`.
Skyhand stops if it cannot identify a unique match.

| Mode | Example | Use it to |
| --- | --- | --- |
| Point | `Find Save` or `Point to Settings` | Locate a visible control. |
| Act | `Focus Name` | Place focus in an editable field called Name. |
| Act | `Type quarterly report` | Enter plain text into the focused field. |
| Act | `Scroll down` or `Scroll up one page` | Scroll within the active window. |
| Act | `Open Calculator` | Open a supported app if available on the computer. |

Try Act in a disposable document first. Read the proposed action and target
before choosing **Approve once** or **Deny**. If the window changes, Skyhand
may ask you to start again.

### Stop or take over

Mouse or keyboard input pauses Act. A paused task can resume after you go idle.
Use **Stop** on the floating bar to cancel work, or use **Stop all** in the
tray menu to clear pending work. With input monitoring active, the keyboard
shortcut stops the active task.

| macOS | Windows | Linux |
| --- | --- | --- |
| <kbd>Option</kbd> + <kbd>Esc</kbd> | <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Esc</kbd> | <kbd>Alt</kbd> + <kbd>Esc</kbd> |

### Keyboard shortcuts

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| New task | <kbd>⌘</kbd> + <kbd>N</kbd> | <kbd>Ctrl</kbd> + <kbd>N</kbd> |
| Task inbox, Schedules, Brains, Permissions | <kbd>⌘</kbd> + <kbd>2</kbd> to <kbd>5</kbd> | <kbd>Ctrl</kbd> + <kbd>2</kbd> to <kbd>5</kbd> |
| Settings | <kbd>⌘</kbd> + <kbd>,</kbd> | <kbd>Ctrl</kbd> + <kbd>,</kbd> |
| Dictate a task | <kbd>⌘</kbd> + <kbd>Shift</kbd> + <kbd>D</kbd> | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>D</kbd> |
| Show the floating bar | <kbd>⌘</kbd> + <kbd>Shift</kbd> + <kbd>F</kbd> | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>F</kbd> |
| Quit | <kbd>⌘</kbd> + <kbd>Q</kbd> | <kbd>Ctrl</kbd> + <kbd>Q</kbd> |

Closing the main window can leave the background agent running. Remove a
recurring rule in **Schedules** to prevent future runs.

## Screenshots

These macOS screenshots use example tasks and permissions. Select an image
to view it at full size.

| Permissions | Task inbox | Schedules |
| :---: | :---: | :---: |
| [![Setup with Accessibility and Input Monitoring enabled](assets/screenshots/permissions.png)](assets/screenshots/permissions.png) | [![Review a request to click Send in Mail, then approve once or deny](assets/screenshots/inbox.png)](assets/screenshots/inbox.png) | [![A draft weekday schedule for sorting PDFs from Downloads](assets/screenshots/schedules.png)](assets/screenshots/schedules.png) |
| Choose which controls to enable. | Check the target before approving an action. | Set a time or trigger for recurring tasks. |

## Optional features

### Connect a model

For multi-step requests, open **Brains**. Start your preferred model server or
configure a provider, click **Detect again**, then **Pin** the connection you
want to use. Choose **Use commands** to switch back to offline commands.

| Connection | Setup |
| --- | --- |
| Local vision server | Load a vision-capable model in Ollama, LM Studio, llama.cpp, vLLM or Jan. |
| Built-in vision model | On Apple silicon, download the optional local model when no compatible model is detected. |
| Codex or Claude Code | Skyhand can use an existing authenticated CLI installation. |
| Anthropic, OpenAI, Gemini or OpenRouter | Select the provider, paste its API key and choose **Save key**. Keys go into the operating system's credential store. |

**Allow screen** permits that provider to receive task text, visible controls
and, when needed, marked screenshots. Skyhand can try another authorized
provider if one fails. **Local only** excludes cloud connections and blocks
model downloads. Download any required models first and check that your local
server uses local weights. A server configured to forward requests can still
send data elsewhere.

### Voice and schedules

- **Voice input** uses local Whisper transcription. In **Settings**, download
  the speech model (about 78 MB), allow microphone access and click the microphone in **New task**.
  Review the text before submitting a new task. For spoken results, see
  [Kokoro setup](TTS.md).
- **Schedules** runs Act tasks through the background agent. Use a five-field
  cron expression such as `0 8 * * 1-5` for weekdays at 8 AM local time,
  `time:08:00` for every morning, `app:Finder` for a focus change or
  `folder:~/Downloads` for newly detected files. Review background activity in
  **Task inbox**. **Start at login** is optional.

## Privacy and safety

Skyhand filters known protected apps and password fields. You can block more
apps in **Settings**. Avoid entering passwords, recovery codes or payment
details in a task. Visible documents and ordinary text fields can contain private
information even when no password field is present.

- Task text, settings, approval details, schedules and activity are stored locally
  in `tasks.sqlite3`. Run `skyhand doctor --local-only` to find the data directory.
- Captured window images and microphone samples are processed in memory. A cloud
  provider's own retention and billing terms apply after you grant access.
- Only connect trusted MCP clients. They can inspect the active window. An
  action already dispatched to the operating system cannot be undone by Stop.

## Build from source

Install [Rust with rustup](https://rustup.rs/), CMake, Clang and the
[platform dependencies](CONTRIBUTING.md#prerequisites). The repository
selects the Rust version in [rust-toolchain.toml](rust-toolchain.toml).

```sh
git clone https://github.com/itfidele/skyhand.git
cd skyhand
cargo run --locked
```

`cargo run` opens the desktop app. To build the optimized desktop app, CLI and
background agent together, run `cargo build --workspace --release --locked`.
The executables are in `target/release/`.

## Command line

The CLI is named `skyhand`. It is bundled in
`/Applications/Skyhand.app/Contents/MacOS/` on macOS and installed under
`%LOCALAPPDATA%\Programs\Skyhand` by default on Windows. The Debian package
adds it to `/usr/bin`. Use its full path if it is outside your `PATH`.

```sh
skyhand --version
skyhand doctor --local-only
skyhand brains
skyhand run "Show me the search field" --brain commands
skyhand mcp
```

`run` defaults to Point. In an interactive terminal, you have three seconds
to focus the target window. Scripts should focus the window before calling
`run`. Use the desktop app for tasks that need interactive approvals.
`skyhand mcp` starts a stdio server with input disabled by default. Run
`skyhand --help` for the complete command list.

## Troubleshooting

| Symptom | Try this |
| --- | --- |
| An optional model is missing | Start its server and choose **Detect again**. Built-in commands work on their own. |
| The target window is blocked | Switch away from the terminal or protected app. Check **Permissions** and confirm the target exposes accessible controls. |
| Act pauses immediately | Check Input Monitoring. Switch to the target during the countdown, then leave the mouse and keyboard idle. |
| The window stays black on Ubuntu 22.04 or Debian 12 | This happens without a graphics card, for example in a virtual machine. Start Skyhand with `VK_ICD_FILENAMES=/none skyhand-app`. |
| An upgrade cannot replace the agent | Finish active tasks, quit Skyhand from the tray, then retry. If an older background process is still active, restart the computer. |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the workspace layout, local tests
and pull request checklist. Report reproducible bugs in
[Issues](https://github.com/itfidele/skyhand/issues) with your OS and Skyhand
version. Remove private window titles, task text and credentials first.

## License

Skyhand is open source under the [MIT License](LICENSE). Packaged builds
include third-party notices.
