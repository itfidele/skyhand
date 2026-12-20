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
  <a href="#screenshots">Screenshots</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

Type `Find Search` and Skyhand points to the search control in your active
window. Switch from **Ask** to **Control** and enter `Click Search` to have
Skyhand click it for you.

**Built-in commands work offline.** You can start
without an account, API key, or model download. Add on-device dictation to
speak your commands, or connect a local or cloud model for multi-step tasks.

The current source also includes [interactive sessions](docs/interactive-sessions.md).
Switch between speech and typing, walk through a numbered tutorial or try
optional live guidance. Build from source to try changes awaiting release.

<p align="center">
  <a href="assets/screenshots/new-task.png">
    <img src="assets/screenshots/new-task.png" width="780" alt="Skyhand on macOS with Find Search entered in New task.">
  </a>
</p>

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

Skyhand starts in **Ask**, which only reads the window and answers. **Guide**
highlights where to look. **Control** clicks and types for you. You can change
the mode at any time, also while a task runs.

1. Open an app with a visible control named **Search**. Choose a window
   without sensitive information.
2. Launch Skyhand. In **Permissions**, enable **Accessibility**. Click
   **Check again**, then **Continue** to open **New task**.
3. Select **Guide** and choose `Find Search` from **Examples**.
   If your control has a different name, edit the command to match.
4. Click **Start**. Skyhand continues in the app behind its window. To use a
   different app, switch to it within **three seconds**. Skyhand highlights the
   control. Select **Open task inbox** on the floating
   bar to review the result.

### Built-in commands

Skyhand uses the names that apps expose to accessibility tools. If a button
and a field share a name, try `Find Search button` or `Find Search field`.
If more than one control still matches, Skyhand stops.

| Mode | Try this | Result |
| --- | --- | --- |
| Ask | `What can I click?` | List the controls in the window. |
| Ask | `Where is Search?` | Say where a control is on the screen. |
| Guide | `Find Save` or `Point to Settings` | Highlight a control without clicking. |
| Guide | `Circle Search then box Settings then draw an arrow to Save` | Show a numbered tutorial using three visible controls. |
| Control | `Click Search` | Click a matching control. |
| Control | `Focus Name` | Focus an editable field named Name. |
| Control | `Type quarterly report` | Enter plain text in the focused field. |
| Control | `Scroll down` or `Scroll up one page` | Scroll the active window. |
| Control | `Open Calculator` | Launch a supported app if installed. |
| Control | `Search for events near me` | Open a Google search in your default browser. |

`Open` and `Search for` work without another app open. A search needs an
internet connection and sends its words to Google. Other questions in **Ask**
need a [model](#connect-a-model).

> [!IMPORTANT]
> **Control** requires **Input Monitoring**. Try it in a disposable document
> first. Skyhand clicks ordinary buttons and links, and presses Enter, without
> asking. It waits for approval before it sends, deletes, pays, installs or
> shares something, gives an app more access, or uses a control that it cannot
> read. Check the app, window, and proposed action in **Task inbox** before
> choosing **Approve once** or **Deny**. Supervise each task. Skyhand judges
> controls by their names, so these checks can miss risky actions, above all in
> languages other than English.

### Stop or take over

With Skyhand running, **Ctrl Shift Space** opens a session. Press it again,
press **Escape twice** within half a second, or choose **Exit** to
end interactive work and close the microphone, live sharing and guides.
Scheduled work stays separate. Change the shortcut in **Settings → Interactive
sessions**. Global shortcuts need a working keyboard listener and also reach
the foreground app.

Moving the mouse or pressing a key pauses Control. A paused task can resume
when you go idle. **Stop all** on the floating bar or in the tray
cancel active and pending work, including tasks awaiting approval. Stop does not
wait for a slow model. It cannot undo an action already sent to the operating
system. To prevent future runs, remove the rule in **Schedules**.

The **emergency stop** goes further. It cancels everything and refuses new work,
also after a restart, until you choose **Turn back on** in Skyhand. Say
“Emergency stop” or use the shortcut for your system. The shortcut works once
any task has run since Skyhand's background agent started. On macOS, it also
needs Input Monitoring.

| macOS | Windows | Linux |
| --- | --- | --- |
| <kbd>Option</kbd> + <kbd>Esc</kbd> | <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Esc</kbd> | <kbd>Alt</kbd> + <kbd>Esc</kbd> |

## Screenshots

Select a screenshot to see the full macOS window with example data.

| Permissions | Task inbox | Schedules |
| :---: | :---: | :---: |
| [![Accessibility and Input Monitoring enabled](assets/screenshots/permissions.png)](assets/screenshots/permissions.png) | [![A request to click Send in Mail awaits approval](assets/screenshots/inbox.png)](assets/screenshots/inbox.png) | [![A draft weekday schedule for sorting PDFs from Downloads](assets/screenshots/schedules.png)](assets/screenshots/schedules.png) |
| Choose what Skyhand can access. | Review a proposed action. | Set up a recurring task. |

## Optional features

### Voice input

Skyhand recognizes English on your computer with Whisper. In **Settings**,
find **Voice input** and choose **Download model** (about 61 MB). You can also
choose a microphone there, and how easily it picks up your voice.

**Voice control** runs each command as you say it, in the app you are using.
Turn it on in **New task** or with the microphone on the floating bar. It uses
**Accessibility** and **Microphone** access. **Control** also needs **Input
Monitoring**. Turning voice control on or off keeps your chosen mode. Select
**Control** explicitly for commands that change the desktop.

| Say | Result |
| --- | --- |
| “Open Safari”, “Switch to Finder” | Open or switch to an app. |
| “Scroll down”, “Page up”, “Scroll to top” | Move through the window. |
| “Click Settings”, “Find Search” | Click a control by its name, or highlight it. |
| “Type hello”, “Press Escape” | Enter text or press a key. |
| “Go back”, “New tab”, “Next tab”, “Copy”, “Paste”, “Undo” | Use a common shortcut. |
| “Search for events near me” | Search the web. |
| “Computer, …” | Send any other request to the model you chose in **Brains**. |
| “Open Safari and find flights to Kigali” | Go to the same model, because it takes several steps. |
| “What can I click?” | List the controls in the window. |
| “Guide mode”, “Ask mode”, “Control mode” | Change what Skyhand may do. |
| “Just show me how” | Switch to **Guide**. |
| “Next step”, “Previous step”, “Clear annotations” | Navigate or dismiss a tutorial. |
| “Make the background navy and the text white” | Restyle tutorial captions. |
| “Wait”, “Continue” | Pause the current task, or go on with it. |
| “No, open Safari instead” | Replace a built-in command with another one. |
| “Use the other one”, “Don't send it” | Correct a task that a model works on. |
| “Stop”, “Never mind” | Cancel active and pending tasks and end Live. Voice control stays on. |
| “Emergency stop” | Cancel everything until you turn Skyhand back on by hand. |
| “Stop listening” | Turn voice control off. |

Skyhand tries its built-in commands first, because they are faster. If they
cannot do what you asked, your model takes over in the current mode. If you
selected built-in commands in **Brains**, everything stays on your computer.

You can talk over a task at any time. Skyhand stops clicking and typing as soon
as it hears you, even in the middle of a sentence it is typing, and then does
what you said. If it cannot tell what you meant, it stays paused until you say
“Continue” or choose **Continue** on the bar. After 10 minutes it cancels the
task.

Naming a control is enough to click it, unless it looks sensitive. Skyhand still
waits for you to approve actions such as **Send** or **Delete** on the screen, and
Enter where it would send a message or submit a form. Voice control hears any
voice in the room, including sound from your speakers. Turn it off when you are
not using it.

To dictate a task for review, click the microphone in **New task**. Dictation
fills an editable draft. Submit it when ready. To change a model task, choose
**Follow up** on the bar or in **Task inbox**. A correction keeps completed
steps and permissions. A built-in action needs a complete replacement command.
For spoken results, follow the [Kokoro setup guide](TTS.md). Results of voice
commands are never read aloud.

### Connect a model

For a request such as `Where do I turn on dark mode?`, connect a vision model
and try **Guide** first. Open **Brains**, set up a connection below, choose
**Detect again**, and select **Pin** beside the model. Choose **Use commands**
to return to built-in commands.

| Connection | Setup |
| --- | --- |
| Local server | Load a vision model in Ollama, LM Studio, llama.cpp, vLLM, or Jan. |
| Built-in vision model | On Apple silicon, choose **Download local model** when Skyhand detects no compatible model. |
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
audio, pin Gemini and review the separate switches under **Settings**.
Only **Start Live** starts sharing. Voice audio includes background sound
while voice control is on. **End Live** stops sharing. Both Live and
**OpenAI Fast mode** can incur API charges and are off by default.
See [permissions, usage and speed settings](docs/interactive-sessions.md).

### Skills and MCP servers

With a model connected, Skyhand can use what you already set up for other
assistants. Open **Skills** and turn on what you want. Everything is off at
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

In **Schedules**, enter a Control task and a trigger, then choose **Add schedule**.
The background agent can run tasks while the main window is closed. Review
results in **Task inbox** and enable **Start at login** in **Settings** if
you want the agent to start with your computer.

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
| New task | `⌘ N` | `Ctrl N` |
| Start a task | `⌘ Enter` | `Ctrl Enter` |
| Stop active and pending work | `⌘ .` | `Ctrl .` |
| Task inbox, Schedules, Brains, Permissions, Skills | `⌘ 2` through `⌘ 6` | `Ctrl 2` through `Ctrl 6` |
| Settings | `⌘ ,` | `Ctrl ,` |
| Turn voice control on or off | `⌘ Shift V` | `Ctrl Shift V` |
| Dictate a task | `⌘ Shift D` | `Ctrl Shift D` |
| Show the floating bar | `⌘ Shift F` | `Ctrl Shift F` |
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
| Skyhand cannot find a control | Check Accessibility, switch to the target window, and use the exact control name. Add `button` or `field` to distinguish similar names. |
| Control pauses immediately | Check Input Monitoring. Switch windows during the countdown, then leave the mouse and keyboard idle. |
| A model is missing | Start its server and choose **Detect again** in **Brains**. You can keep using built-in commands. |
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
