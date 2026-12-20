<p align="center">
  <img src="assets/logo.svg" width="96" height="96" alt="">
</p>

<h1 align="center">Skyhand</h1>

<p align="center">
  <strong>An open-source alternative to <a href="https://openai.com/index/meet-skydive/">OpenAI’s Skydive</a> for desktop control</strong><br>
  Control your computer by voice or text on macOS, Windows, and Linux.
</p>

<p align="center">
  <a href="https://github.com/itfidele/skyhand/actions/workflows/release.yml"><img src="https://github.com/itfidele/skyhand/actions/workflows/release.yml/badge.svg?branch=main" alt="Desktop builds and tests"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-afea5c?style=flat" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://skyhand.nexttek.io">Website</a> ·
  <a href="#installation">Install</a> ·
  <a href="#first-task">First task</a> ·
  <a href="docs/interactive-sessions.md">Voice and typing</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

Click the Skyhand symbol at the top of your screen to type, or choose the
microphone to speak. Try `Where is the export button?` to highlight it.
Type `Click Export` to ask Skyhand to click it. The first time a request needs
desktop control, choose **Allow & remember**. Skyhand remembers your choice
across restarts until you turn it off in **More → Permissions**.

If you quit with voice control on, Skyhand resumes listening when you
reopen the app and the microphone is available. Hide the bar to pause
the microphone. Turn it off before quitting to keep it off next time.
Previous requests stay in **More → Activity**. You can start a new command
right away or interrupt work in progress with a follow-up.

**Built-in commands work offline.** Start without an account, API key or model
download. Add on-device dictation to speak your commands, or connect a local
or cloud model for multi-step tasks.

These instructions describe the current source. If your release has a
different interface, [build from source](#build-from-source) to try the
floating bar and [voice commands](docs/interactive-sessions.md).

## Installation

[Download Skyhand](https://github.com/itfidele/skyhand/releases) for your
computer. Match the end of the filename to your system, or
[build from source](#build-from-source).

| System | File ending | How to install |
| --- | --- | --- |
| macOS 14+ · Apple silicon | `macos-aarch64.dmg` | Open the disk image and drag **Skyhand** to **Applications**. |
| macOS 14+ · Intel | `macos-x86_64.dmg` | Open the disk image and drag **Skyhand** to **Applications**. |
| Windows 11 or Windows 10 version 2004+ · x64 | `windows-x86_64-setup.exe` | Run the installer and open **Skyhand** from the Start menu. |
| Ubuntu 22.04+ or Debian 12+ · x64 | `linux-x86_64.deb` | In the download folder, run `sudo apt install ./Skyhand-*-linux-x86_64.deb`. |
| Other compatible Linux distributions · x64 | `linux-x86_64.tar.gz` | Extract the archive, keep its folders together, and run `bin/skyhand-app`. |

**Linux desktop control requires a local X11/Xorg session** with AT-SPI2
accessibility enabled. Wayland, Xwayland, and remote displays are unsupported.
The portable archive uses the [system libraries](CONTRIBUTING.md#linux).

<details>
<summary>Verify a download</summary>

Compare your file's SHA-256 hash with the matching entry in `SHA256SUMS`.
Replace `<file>` with the downloaded filename.

| System | Command |
| --- | --- |
| macOS | `shasum -a 256 <file>` |
| Windows PowerShell | `Get-FileHash <file> -Algorithm SHA256` |
| Linux | `sha256sum <file>` |

Some builds are unsigned. Check your operating system's publisher prompt
before opening the installer.

</details>

## First task

1. Open an app with a visible control named **Search**, or open the
   [practice editor](docs/guide-practice.html) from a local checkout. Choose a
   window without private information and keep it in front.
2. Launch Skyhand. Click the small Skyhand symbol or press **Ctrl Shift Space**.
   Type `Find Search` or, in the practice editor, `Find Grid`. Press **Enter**
   or choose **Send**. Standard tasks start without a countdown.
3. Follow the permission prompt if Skyhand needs access to the window.
   Skyhand highlights the control without clicking. If the name differs,
   use the exact label in your app.
4. To try input in the practice editor, type `Click Grid`. The first time, review the request and choose **Allow & remember**. Follow any system prompts. The Grid button should toggle
   once. Open **More → Activity** to check the result.

Watch for **Magic Mouse**, Skyhand’s temporary pointer. It moves in a
gentle curve, slows near the target, then fades. Your clicks pass through
to the app. The system pointer has its own movement setting.

A short answer can appear as text beside the relevant content. Skyhand can
outline, circle, underline or point to a control while you read. The text
and marks let clicks through. When there is no clear space, a temporary
reader replaces the badge. Click the symbol to ask a follow-up or open
**More → Activity** to read an earlier answer. See [on-screen answers](docs/interactive-sessions.md#on-screen-answers).

Skyhand infers the kind of help you want from your words. Questions such as
`Explain this document` are read-only. `Teach me Photoshop` asks for a
walkthrough. `Make the background blue` requests a change. These examples
can require a [model](#connect-a-model). If a request is unclear, answer
the question in the bar. You can also select **Draw frame** and drag around a
single control in the active window before asking `What is this?` or
`Click this`. [Frame limits and examples](docs/interactive-sessions.md#draw-a-frame).

### Built-in commands

Skyhand uses the names that apps expose to accessibility tools. If a button
and a field share a name, try `Find Search button` or `Find Search field`.
The local parser requires a unique match.

| Try this | Result |
| --- | --- |
| `What can I click?` | List named controls in the window. |
| `Where is Search?` or `Point to Settings` | Highlight a control. |
| `Circle Search then box Settings then draw an arrow to Save` | Show a numbered tutorial over visible controls. |
| `Click Search` | Click a matching control. |
| `Focus Name` | Focus an editable field named Name. |
| `Type quarterly report` | Enter plain text in the focused field. |
| `Scroll down` or `Scroll up one page` | Scroll the active window. |
| `Open Calculator` | Bring the app forward or launch it if installed. |
| `Open Facebook` | Open the Facebook homepage in your default browser. |
| `Open Google News in Chrome` | Open Google News directly in Google Chrome. |
| `Open Google in any browser` | Use your default browser. |
| `Search for events near me` | Open a Google search in your default browser. |

`Open` and `Search for` work without another app open. A search needs an
internet connection and sends its words to Google. Direct requests for
Facebook, Google, Google News, Wikipedia, YouTube or a supported browser
need no model. Skyhand uses fixed homepage addresses for these sites.
When an app is missing, the local model can suggest a web search or ask
what you meant. Review the suggested lookup before the name leaves your Mac.
The fixed sites and browsers can use macOS Launch Services with your Control
consent even without Accessibility or Input Monitoring. They cannot type
or click. Desktop input still requires the input monitor.

> [!IMPORTANT]
> After you allow control, Skyhand can click ordinary buttons and links or
> press keys without asking again. Try it in a disposable document first.
> Review the app, window and proposed action before choosing **Approve once**
> or **Deny**. Sending, deleting, paying, installing, sharing or granting access
> can trigger this separate approval. Labels can be misleading and checks
> can miss sensitive actions, especially in languages other than English.
> Supervise each task. Use **More → Permissions** to review system access.

### Set up computer control

Choose **Allow & remember** to let Skyhand click and type across apps for
your interactive requests. This choice persists across restarts. Turn it off
in **More → Permissions → Remember computer control**. Choose **Not now**
to leave control off.

On macOS, grant **Accessibility** and **Input Monitoring** to the copy of
Skyhand you are running. For interactive use, Skyhand runs the controller
inside the open app. Quitting the app stops that controller. If you use
a separate background agent for login or schedules, Skyhand also checks
its permissions and tries one idle restart if they differ. Choose **Reconnect** in
**More → Permissions**. Return to the original window to continue a
pending request. Failed commands are never replayed. If macOS requires
a restart, reopen Skyhand and repeat the request. Screen Recording,
microphone access, sharing with models and individual sensitive actions
have separate permissions.

### Stop or take over

- Move the mouse to pause desktop input. Once you release the buttons and
  leave the mouse idle for two seconds, Skyhand rechecks the target before
  continuing. A key press, a changed target or an explicit pause requires
  you to review the window and choose **Continue**. Typing in the bar while
  a model works pauses the task and ties the draft to it. Ask a side question
  to get a read-only answer, then choose **Continue** to resume the task.
- Choose **More → Stop and hide** to stop interactive work, guides, voice and
  Live. Scheduled work stays separate. **Ctrl Shift Space** opens or folds the
  typing bar. Press **Escape twice** within half a second to stop and hide
  Skyhand during a request. Change the shortcut in **More → Settings**.
  The listener requires permission to observe keys. The foreground app can
  also handle these shortcuts.
- Use **Stop** on the bar to cancel active and pending work, including queued
  scheduled runs and pending approvals. Stop cannot undo input already sent
  to the operating system. Remove a rule under **More → Settings → Manage schedules**
  to prevent future runs.

The **emergency stop** also refuses new work across restarts until you choose
**Turn back on**. Say “Emergency stop” with voice control on or use your
platform shortcut. The shortcut works once a task has run since the controller
started. On macOS it also needs Input Monitoring.

| macOS | Windows | Linux |
| --- | --- | --- |
| <kbd>Option</kbd> + <kbd>Esc</kbd> | <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Esc</kbd> | <kbd>Alt</kbd> + <kbd>Esc</kbd> |

## Optional features

### Voice input

Skyhand recognizes English locally with Whisper. In **More → Settings**,
find **Voice input** and choose **Download model** (about 61 MB). You can
also choose a microphone and adjust sensitivity there.

Choose **Microphone** on the badge or typing bar to start voice control.
It keeps listening between commands and while you type. Choose the white
stop button beside **Listening** to turn it off. While a request is running,
**Stop** cancels work too.
Allow Microphone access when prompted. Desktop control still needs your
permission. Speak naturally or type the same request. “Computer” is optional.
While listening, nearby conversations and speaker audio can be interpreted
as requests. Turn the microphone off when you do not want voice control.

| Say | Result |
| --- | --- |
| “Open Safari”, “Switch to Finder” | Open or switch to an app. |
| “Scroll down”, “Page up”, “Scroll to top” | Move through the window. |
| “Click Settings”, “Find Search” | Click a control by its name, or highlight it. |
| “Type hello”, “Press Escape” | Enter text or press a key. |
| “Go back”, “New tab”, “Next tab”, “Copy”, “Paste”, “Undo” | Use a common shortcut. |
| “Search for events near me” | Search the web. |
| “Type in the field and search for Google News” | Use the indicated search field, check the typed value, then submit the search. |
| “Explain this document” | Ask a question using an available model. |
| “What can I click?” | List the controls in the window. |
| “Next step”, “Previous step”, “Clear annotations” | Navigate or dismiss a tutorial. |
| “Make the background navy and the text white” | Restyle tutorial captions. |
| “Wait”, “Continue” | Pause the current task, or go on with it. |
| “No, open Safari instead” | Replace a built-in command with another one. |
| “Use the other one”, “Don't send it” | Correct a task that a model works on. |
| “Stop”, “Never mind” | Cancel active and pending tasks and end Live. Voice control stays on. |
| “Emergency stop” | Cancel everything until you turn Skyhand back on by hand. |
| “Stop listening” | Turn voice control off. |

Speaking during a task can pause input. If recognition is uncertain, check
the draft and task state before continuing. A correction to a model task
keeps completed steps and invalidates the old approval. Give a complete
replacement command for a single-step built-in task.

**Only approve actions on screen.** Voice control hears any voice in the room,
including sound from your speakers. Turn it off when you are finished.
For spoken results, follow the [Kokoro setup guide](TTS.md). Results of voice
commands are never read aloud.

### Connect a model

Open **More → Connections**. Automatic selection prefers available local
vision models, then compatible local text models, then remote connections
you have allowed. Existing pins, custom order and permissions carry over. Use **Detect again** after changing a
connection. **Pin** selects a specific model and **Use commands** limits
requests to the single-step parser.

| Connection | Setup |
| --- | --- |
| Local server | Start Ollama, LM Studio, llama.cpp, vLLM, or Jan with a compatible model. Text-only models receive accessible controls without screenshots. |
| Built-in vision model | On Apple silicon, choose **Download & use** for Qwen3-VL (about 2.3 GB). Skyhand shows progress for each file and verifies it before use. Inference runs offline through a private local socket. Existing SmolVLM installations still work until you choose to upgrade. |
| Codex or Claude Code | Use an existing authenticated CLI installation. |
| Anthropic, OpenAI, Gemini, or OpenRouter | Select a provider, enter its API key, and choose **Save key**. Skyhand stores the key in the operating system's credential store. |

**Allow screen** lets a provider receive task text, visible controls, marked
screenshots, and the [skills and server results](#skills-and-mcp-servers) that a
task uses. Skyhand can try another authorized provider
if one fails. Check each provider's billing and data retention terms.

**Local only** excludes cloud connections and blocks model downloads.
Download any models you need before enabling it. Check that your local
server also runs inference locally, since some servers forward requests.

**Gemini Live** is optional, read-only guidance. To share a window or voice
audio, pin Gemini and review the separate switches under **More → Settings**.
Only **Start Live** starts sharing. Voice audio includes background sound
while voice control is on. **End Live** stops sharing. Both Live and
**OpenAI Fast mode** can incur API charges and are off by default.
See [permissions, usage and speed settings](docs/interactive-sessions.md).

### Skills and MCP servers

With a model connected, Skyhand can use what you already set up for other
assistants. Open **More → Extensions** and turn on what you want. Everything is off at
first, except what you add there yourself.

| | Found automatically | Add your own |
| --- | --- | --- |
| **Skills** tell a model how to do something. | Claude Code with its plugins, Codex, and `~/.agents/skills` | A GitHub link, `owner/repo`, an `npx skills add` command, or a folder |
| **MCP servers** give a model tools, so it does not need the screen. | Claude Code, Claude Desktop, Codex, and Cursor | A web address, or a command such as `npx -y package` |

- Skyhand reads skills as text and never runs their scripts. A skill that needs
  a terminal may not work.
- A tool runs on its own only if its server marks it as read-only, or if it has
  a name such as `get_…` or `list_…` and the server says nothing. Any other tool
  needs **Control** and your approval. So does a web address that is not in your
  task.
- A server's results count as untrusted, but a server can still describe its own
  tools wrongly. Turn on only servers you trust.
- Servers that need a sign-in in the browser do not work yet. A key in the
  server's setup does.
- **Local only** turns off MCP servers and blocks downloading skills.

### Schedules

Type `Every Monday at 9 AM open Calendar` for a draft, or `Do this every
Monday` to reuse the previous goal. Review the task and local time before
confirming. The default time is **8 AM** when omitted. A temporary frame
cannot be saved as a schedule. For custom triggers and removal, open
**More → Settings → Manage schedules**.

Schedules allow unattended desktop control. The background agent can run
work while the bar is closed. On macOS, if you add your first schedule
while using the in-app controller, reopen Skyhand to start the separate
agent. Allow background activity for unattended work. Review results in
**More → Activity**. Enable
**Start at login** in **Settings** if you want the agent to start with your
computer.

| When | Trigger |
| --- | --- |
| `0 8 * * 1-5` | Weekdays at 8 AM local time. This is the default if left blank. |
| `time:08:00` | Every morning at 8 AM. |
| `app:Finder` | Finder becomes the active app on macOS. |
| `folder:~/Downloads` | Skyhand detects new files in Downloads. |

## Privacy and safety

- Built-in commands use the active window's accessible controls. **Screen
  Recording** allows screenshots when a task needs visual context.
- Skyhand blocks known protected apps and password fields. Pixel capture
  requires a complete control scan before and after capture. Add more blocked
  apps in **Settings**. Keep passwords, recovery codes, and payment details
  out of tasks and visible documents.
- Skyhand stores task text, approvals, schedules, activity, and settings in
  `tasks.sqlite3`. Run `skyhand doctor --local-only` to find the data directory.
  Skyhand processes screenshots and microphone samples in memory.
- Connect only trusted Model Context Protocol (MCP) clients. They can inspect
  the active window even when desktop input is disabled.

## Keyboard shortcuts

These shortcuts work while Skyhand has focus.

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| New request | `⌘ N` | `Ctrl N` |
| Send a request | `Enter` or `⌘ Enter` | `Enter` or `Ctrl Enter` |
| Stop active and pending work | `⌘ .` | `Ctrl .` |
| Activity, Schedules, Connections, Permissions, Extensions | `⌘ 2` through `⌘ 6` | `Ctrl 2` through `Ctrl 6` |
| Settings | `⌘ ,` | `Ctrl ,` |
| Turn voice control on or off | `⌘ Shift V` | `Ctrl Shift V` |
| Dictate a task | `⌘ Shift D` | `Ctrl Shift D` |
| Toggle the typing bar | `⌘ Shift F` | `Ctrl Shift F` |
| Quit | `⌘ Q` | `Ctrl Q` |

## Build from source

Skyhand is a Rust workspace with a native GPUI interface. Install
[rustup](https://rustup.rs/), CMake, Clang, and the
[platform dependencies](CONTRIBUTING.md#prerequisites). Rustup reads the
pinned toolchain from [rust-toolchain.toml](rust-toolchain.toml).

```sh
git clone https://github.com/itfidele/skyhand.git
cd skyhand
cargo run --locked
```

This opens the desktop app. To build the optimized app, CLI, and background
agent together, run `cargo build --workspace --release --locked`. Cargo
writes the executables to `target/release/`.

## Command line

Use `skyhand --help` to list commands. If the CLI is outside your `PATH`,
use its full path.

After downloading the built-in model, run `skyhand doctor --test-local-model`
to check it with a synthetic prompt. This check reads no screen content and
sends no input to other apps.

| Installation | CLI location |
| --- | --- |
| macOS | `/Applications/Skyhand.app/Contents/MacOS/skyhand` |
| Windows | `%LOCALAPPDATA%\Programs\Skyhand\skyhand.exe` |
| Debian package | `/usr/bin/skyhand` |
| Portable Linux archive | `bin/skyhand` inside the extracted folder |

```sh
skyhand --version
skyhand doctor --local-only
skyhand run "Find Search" --brain commands
skyhand brains
skyhand mcp
```

`run` defaults to Guide. Add `--ask` for an answer or `--control` to allow input.
In an interactive terminal, switch to your target window within three seconds. Scripts should focus the window before calling
`run`. Use the desktop app for tasks that need interactive approval.

`skyhand mcp` starts a server over standard input and output with desktop
input disabled by default.

## Troubleshooting

| Problem | What to try |
| --- | --- |
| macOS keeps asking for permission after reopening | Quit Skyhand. Eject old installers and keep backup apps compressed as ZIP files. Open `/Applications/Skyhand.app` and check **More → Permissions**. A different locally signed build can require new grants. |
| Skyhand cannot find a control | Check Accessibility, switch to the target window, and use the exact control name. Add `button` or `field` to distinguish similar names. |
| Control pauses immediately | Check Input Monitoring. Return to the target window, review the task and choose **Continue**. |
| A model is missing | Start its server and choose **Detect again** in **More → Connections**. You can keep using built-in commands. |
| The window stays black in a Linux virtual machine | On Ubuntu 22.04 or Debian 12, try launching with `VK_ICD_FILENAMES=/none skyhand-app`. |
| An upgrade cannot replace the agent | Finish active tasks, quit Skyhand from the tray, and retry. If the old agent is still running, restart the computer. |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the workspace layout, tests, and
pull request checklist. When [reporting a bug](https://github.com/itfidele/skyhand/issues),
include your operating system, Skyhand version, and steps to reproduce it.
Remove credentials, private window titles, and personal task history first.

## License

Skyhand is an independent project distributed under the [MIT License](LICENSE).
Packaged builds include third-party notices. Skyhand has no affiliation with
OpenAI.
