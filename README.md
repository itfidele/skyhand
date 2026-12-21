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
  <a href="#how-it-works">How it works</a> ·
  <a href="#voice-control-in-a-browser">Browser walkthrough</a> ·
  <a href="#feature-screenshots">Screenshots</a> ·
  <a href="#installation">Install</a> ·
  <a href="#first-task">First task</a> ·
  <a href="docs/interactive-sessions.md">Voice and typing</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

## How it works

**Speak or type.** Leave the app you want to use in front. Choose the
microphone to speak, or click the Skyhand symbol to type. Press **Enter** or
choose the arrow to send. You can say the request directly, without a wake word.
For voice, download the speech model when prompted. Leave the microphone
on to give follow-up instructions.

<p align="center">
  <img src="assets/screenshots/badge.png" width="106" alt="Skyhand badge with the microphone ready">
  <img src="assets/screenshots/listen.png" width="106" alt="Listening badge with a stop button">
  <img src="assets/screenshots/working-badge.png" width="106" alt="Working badge with a stop button">
</p>

**Try switching apps by voice.** Say `Open Calculator`, wait for it to
appear, then say `Switch to Safari` on a Mac. Choose **Allow & remember**
once for computer control. The operating system also needs to grant access.
Say `Stop` to cancel an action or `Stop listening` to turn off the microphone.

### Voice control in a browser

**Goal** — Find a close-up of Phobos for a class presentation and check
the photo credit. Start with `Search Google for pictures of the moons of
Mars`. Ask `Which result is from NASA?` Then ask Skyhand to show the best
match before you tell it to open the link. Comparing results needs a model.

The photo we found was [Phobos from 5,800 Kilometers](https://images.nasa.gov/details/PIA10367).
Credit NASA/JPL-Caltech/University of Arizona.

<p align="center">
  <img src="assets/screenshots/nasa-photo.png" width="800" alt="NASA image library detail page for the close-up of Phobos, image PIA10367">
</p>

These are real Chrome screenshots. In this test Google asked for human
verification. We opened NASA directly and helped with field focus, text
entry and the final link. We tested speech separately. The
[test notes](docs/browser-verification.md) explain which actions Skyhand completed.

<details>
<summary><strong>Search Google and ask follow-up questions on NASA pages</strong></summary>

<img src="assets/screenshots/google-query.png" width="800" alt="Google search box with NASA Mars moons entered before submission">

Skyhand submitted the search. If Google asks for verification, take over
and finish the check yourself before giving another instruction.

On [NASA’s Mars page](https://science.nasa.gov/mars/moons/), ask
`How many moons does Mars have?` Skyhand answered “Mars has two moons,
Phobos and Deimos.”

<img src="assets/screenshots/chrome-mars.png" width="800" alt="NASA’s Mars Moons page in Chrome">

Try `What about Venus?` With [NASA’s Venus facts](https://science.nasa.gov/venus/venus-facts/)
open, Skyhand answered “Venus has zero moons.”

<img src="assets/screenshots/chrome-venus.png" width="800" alt="NASA’s Venus facts in the same Chrome test window">

</details>

<details>
<summary><strong>Filter photos, scroll and compare the results</strong></summary>

In the [NASA Image and Video Library](https://images.nasa.gov/), search
for Phobos with only **Images** selected. Skyhand toggled off video and
audio after the browser test focused each checkbox.

<img src="assets/screenshots/nasa-search.png" width="800" alt="Phobos entered in the NASA library with only Images selected">

Say `Scroll down` to bring more results into view.

<img src="assets/screenshots/nasa-results.png" width="800" alt="NASA image search results for Phobos before scrolling">

Ask `Which photo shows the closer view of Phobos?` Skyhand picked the
5,800 km view over the 6,800 km view. A highlight lets you check the
suggestion before asking for a click.

<img src="assets/screenshots/nasa-scroll.png" width="800" alt="Phobos image results after Skyhand scrolled the NASA page">

</details>

<details>
<summary><strong>Search YouTube and control playback</strong></summary>

Say `Search YouTube for NASA Mars helicopter in Chrome`. Substitute an
installed browser such as Safari, Firefox or Edge. Ask to open the video
by its visible title.

<img src="assets/screenshots/youtube-results.png" width="800" alt="Live YouTube results for NASA Mars helicopter in Chrome">

Try `Full screen`, `Pause the video`, `Resume the video` and
`Exit full screen`. Saying just `Pause` pauses Skyhand.

<img src="assets/screenshots/youtube-paused.png" width="800" alt="YouTube video paused in full screen around the 30 second mark">

With **Settings → Playback speed** open and the increase button visible,
say `Speed up the video`. In this player one step raised the speed to
1.05×. Say `Close tab` once you have checked that the video tab is active.

<img src="assets/screenshots/youtube-speed.png" width="800" alt="YouTube playback speed control at 1.05 times normal speed">

</details>

### Practice controls

Open [the practice editor](docs/guide-practice.html) from your local
checkout. It keeps changes in memory and simulates sending. Built-in
pointing, clicking, typing and scrolling work without a planning model.

<p align="center">
  <img src="assets/screenshots/typed.png" width="620" alt="Typing Where is the Grid button? in the floating bar">
</p>

**1. See where Skyhand is looking.** Try `Where is the Grid button?` in the
practice editor. Magic Mouse points to Grid and fades. With a model connected,
ask `What does Preview do?` for an explanation beside the button.

<p align="center">
  <img src="assets/screenshots/magic-point.png" width="356" alt="Skyhand pointing at Grid in the practice editor">
</p>
<p align="center">
  <img src="assets/screenshots/answer.png" width="702" alt="An outline around Preview with the answer Preview shows a copy of your note">
</p>

**2. Ask for an action.** Try `Click Preview`. When you first choose
**Allow & remember**, Skyhand saves your control preference. Your operating
system may also ask for access. You can take over with your mouse, interrupt
by speaking or typing, or choose **Stop**.

<p align="center">
  <img src="assets/screenshots/magic-mouse.png" width="356" alt="Magic Mouse showing the click on Preview">
</p>

**3. Follow up.** If Skyhand needs more information, reply by voice, type in
the bar or draw a frame around the item. You can also correct a request
while Skyhand works.

<p align="center">
  <img src="assets/screenshots/question.png" width="620" alt="Skyhand asks which view to use and the user replies Use Grid, please">
</p>

### Feature screenshots

These screenshots use the current macOS interface with sample requests,
settings and progress. Open a section to see each step.

<details>
<summary><strong>Voice, typing and dictation</strong></summary>

Press **Ctrl Shift Space** to open or fold the typing bar. The frame icon
selects part of the window. The three dots open **More**.

<img src="assets/screenshots/new-task.png" width="620" alt="Empty command bar with frame, collapse, More and microphone controls">

Choose the microphone to give spoken instructions. The transcript shows
what Skyhand heard. Turn the mic off to stop listening. If you quit with
voice control on, it resumes when you reopen the app with microphone access.

<img src="assets/screenshots/voice.png" width="620" alt="Voice control transcribing Open Facebook in Chrome">

Use **Dictate** to put speech into the draft for review before sending.

<img src="assets/screenshots/dictation.png" width="620" alt="Dictating indicator below the draft field">

</details>

<details>
<summary><strong>Open a website, search the web or use a field</strong></summary>

Say `Open Facebook` to visit the homepage directly. Say `Search for Facebook`
to open Google results in your default browser. Skyhand handles both directly without
reading the current page or calling a model. Say `Search YouTube for jazz in Safari`
to send the search directly to YouTube instead.

<img src="assets/screenshots/opening.png" width="144" alt="Opening indicator">

<img src="assets/screenshots/search.png" width="620" alt="The complete request Search for Facebook ready to send">

To search inside an app, point at the search field and name it in the
request. With the local model, Skyhand can identify the field, focus it,
enter the search terms and check the value before submitting.

<img src="assets/screenshots/type-search.png" width="620" alt="A request to search this field for Google News">

In the practice editor, try `Focus Practice note`, then
`Type “Meet at the trailhead at 9 on Saturday.”` Next, say `Click Grid`.
The counter records one edit and one click. Reload to start over.

<img src="assets/screenshots/typed-note.png" width="608" alt="Practice note with the requested sentence, Skyhand’s typing pointer and one edit recorded">
<img src="assets/screenshots/grid-on.png" width="608" alt="Grid enabled, showing ruled lines behind the same note and one recorded click">

</details>

<details>
<summary><strong>Draw a frame and answer a question</strong></summary>

Choose **Draw frame** and drag around the whole control in the active window.
Release to select, or press **Escape** to cancel.

<img src="assets/screenshots/picker.png" width="736" alt="Drawing an 82 by 60 frame around the Grid button while the rest of the practice editor is shaded">

Ask `What is this?` or `Click this`. The frame limits what Skyhand can
act on. Remove the frame with **×** before typing, scrolling or opening an app.

<img src="assets/screenshots/frame.png" width="620" alt="What is this? with a selected frame and a remove button">

If Skyhand asks which view you mean, draw around the button and choose
**Use frame as answer**. You can also say or type the button name.

<img src="assets/screenshots/answer-question.png" width="702" alt="A follow-up question beside the visible controls asks which view to open">
<img src="assets/screenshots/reply-frame.png" width="620" alt="Use frame as answer button for a question about Grid or Outline">

</details>

<details>
<summary><strong>On-screen answers, arrows and guided steps</strong></summary>

Skyhand looks for space beside the relevant item. If the answer would
cover something important, it can appear in a temporary reader. Use
`Hide answer` to clear it, or **More → Activity** to read it again.

<img src="assets/screenshots/answer-arrow.png" width="702" alt="An arrow points to Preview with a short explanation beside it">
<img src="assets/screenshots/reader.png" width="620" alt="Temporary reader explaining Grid, with Ask Skyhand and Microphone buttons">

Try `Circle Grid then box Outline then draw an arrow to Preview`. Say
`Next step` or `Previous step` to move through the guide. The marks let
clicks pass through to the app.

<p>
  <img src="assets/screenshots/tutorial-circle.png" width="236" alt="Step 1 of 3 circles Grid">
  <img src="assets/screenshots/tutorial-box.png" width="236" alt="Step 2 of 3 boxes Outline">
  <img src="assets/screenshots/tutorial-arrow.png" width="236" alt="Step 3 of 3 points to Preview">
</p>

You can also say `Underline Grid`, change a caption’s color or say
`Clear annotations`.

<p>
  <img src="assets/screenshots/tutorial-underline.png" width="300" alt="An underlined Grid button">
  <img src="assets/screenshots/tutorial-style.png" width="300" alt="The first tutorial step with a blue caption and white lettering">
</p>

</details>

<details>
<summary><strong>Interrupt, take over and continue</strong></summary>

Open the badge to see what Skyhand is doing. Choose **Pause** to stop
temporarily. Typing a correction pauses a running model request and keeps
your reply with that request.

<img src="assets/screenshots/working.png" width="620" alt="Working status with Pause and Stop available">
<img src="assets/screenshots/interrupt.png" width="620" alt="Paused request with the draft correction Actually, use Outline">

Move your mouse to take over. After two idle seconds Skyhand checks the
target again and resumes if it still matches. For a keyboard takeover,
manual pause or side question, review the window and choose **Continue**.

<img src="assets/screenshots/mouse-badge.png" width="144" alt="Mouse busy badge">

<img src="assets/screenshots/mouse-busy.png" width="620" alt="Mouse in use, resuming when idle">
<img src="assets/screenshots/paused.png" width="620" alt="Answer about Grid and Outline with Continue available">

</details>

<details>
<summary><strong>Control approval, permissions and safety stops</strong></summary>

**Allow & remember** covers ordinary control across restarts. Review or
turn off that choice in **More → Permissions**. The operating system
manages its own switches.

<img src="assets/screenshots/allow.png" width="620" alt="First control request for Click Grid with Allow and remember or Not now">
<img src="assets/screenshots/permissions.png" width="620" alt="Saved computer control preference and macOS access for screen, accessibility, input, microphone and notifications">

Sensitive actions can still require **Approve once** or **Deny**. In the
practice editor, Send is a simulation. Check the named app and button.

<img src="assets/screenshots/approval.png" width="620" alt="One-time review for clicking Send in the practice editor">

Complete human verification yourself. If a page appears to give Skyhand
instructions, switch to a trusted window before trying again. Use
**Emergency stop** to lock control until you choose **Turn back on**.

<img src="assets/screenshots/challenge.png" width="620" alt="Skyhand stops for possible human verification">
<img src="assets/screenshots/unsafe.png" width="620" alt="Skyhand stops after detecting a possible instruction in page text">
<img src="assets/screenshots/emergency.png" width="620" alt="Emergency stop has paused control, with a Turn back on button">

</details>

<details>
<summary><strong>More, Activity and earlier replies</strong></summary>

Choose **… → Activity** to find an earlier request, inspect its steps,
review an approval or follow up. **Stop and hide** ends interactive work
and turns off the microphone.

<img src="assets/screenshots/more.png" width="500" alt="More menu with Activity, Connections, Extensions, Permissions, Settings and Stop and hide">
<img src="assets/screenshots/inbox.png" width="620" alt="Activity showing completed requests, a pending Send approval and the Follow up button">

</details>

<details>
<summary><strong>Local speech, model downloads and connections</strong></summary>

Voice recognition and the optional local vision model download separately.
The progress bar shows the current file, transferred bytes and a percentage
when the total is known. Choose **Cancel** to stop a transfer.

<img src="assets/screenshots/voice-setup.png" width="620" alt="One-time local speech model download prompt">
<img src="assets/screenshots/model-setup.png" width="620" alt="Choice to download a local model or open Connections">
<img src="assets/screenshots/download.png" width="620" alt="Language model download showing file 2 of 3, 64 percent complete and a Cancel button">

In **More → Connections**, select an installed model or choose automatic
selection. **Local only** prevents cloud requests and downloads. A cloud
provider needs separate screen-sharing consent.

<img src="assets/screenshots/connections.png" width="620" alt="Connections with Qwen3-VL pinned, an optional cloud provider and the Local only switch">

</details>

<details>
<summary><strong>Voice, pointer, shortcuts and Live guidance settings</strong></summary>

**More → Settings** lets you choose a microphone, adjust sensitivity, set
cursor speed or change the shortcut. The **Move the system pointer** option
is separate from Skyhand’s temporary Magic Mouse.

<img src="assets/screenshots/settings.png" width="620" alt="General and pointer settings with cursor speed and scheduled idle time">
<img src="assets/screenshots/voice-settings.png" width="620" alt="Local speech recognition, sensitivity, spoken results and microphone selection">
<img src="assets/screenshots/control-settings.png" width="620" alt="Command shortcut, execution profile, system pointer movement and pause between steps">

Optional **Gemini Live** provides read-only advice. Review screen and audio
sharing before choosing **Start Live**. Select the window during the countdown.
Choose **End Live** to stop sharing.

<img src="assets/screenshots/live-settings.png" width="620" alt="Live guidance settings for screen sharing, other windows, audio and additional blocked apps">
<img src="assets/screenshots/live.png" width="620" alt="Select window countdown with End Live available">

</details>

<details>
<summary><strong>Skills, MCP servers and schedules</strong></summary>

**More → Extensions** lists skills and MCP servers. Enable only the ones
you trust. They stay out of the main bar.

<img src="assets/screenshots/extensions.png" width="620" alt="Extensions showing an enabled sample proofreading skill and a disabled practice MCP server">

Try `Every weekday at 8 AM open Google News`. Check the proposed time and
request before choosing **Add schedule**. Use **More → Settings → Manage
schedules** to view or remove a recurring request.

<img src="assets/screenshots/schedule.png" width="620" alt="Confirmation for opening Google News at 8 AM on weekdays">
<img src="assets/screenshots/schedules.png" width="620" alt="Schedule editor with a new Calendar request, a saved weekday rule and optional PDF sorting">

</details>

These examples show the current source. Some releases have an earlier
interface. See [build from source](#build-from-source) and the
[voice and typing guide](docs/interactive-sessions.md).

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
| `Search for Facebook` | Open a web search without consulting the current page. |
| `Open Google News in Chrome` | Open Google News directly in Google Chrome. |
| `Open Google in any browser` | Use your default browser. |
| `Search for events near me` | Open a Google search in your default browser. |
| `Search Google for Mars moons in Firefox` | Open the results in Firefox. |
| `Search YouTube for jazz in Edge` | Search directly on YouTube in Edge. |
| `Pause the video` or `Resume the video` | Use a matching player button when it is visible and unique. |
| `Full screen` or `Exit full screen` | Use the corresponding visible player control. |

`Open` and `Search for` work without another app open. A search needs an
internet connection and sends its words to Google or, for a YouTube search,
to YouTube. Direct requests for
Facebook, Google, Google News, Wikipedia, YouTube or a supported browser
need no model. Skyhand uses fixed website and search addresses.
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
Skyhand you are running. Skyhand remembers which of these prompts it has
already shown. It still checks macOS for access before acting. If you
dismissed a prompt, use **More → Permissions → Open settings** to enable it.

For interactive use, Skyhand runs the controller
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

For a fully on-device setup on Apple silicon, install the speech files and
Qwen3-VL first. In **More → Connections**, check that Qwen3-VL is **Pinned**,
then turn on **Local only**. You can leave Codex and Claude closed and skip
API keys. If Qwen is unavailable, the pin prevents switching to another
provider. Web searches still send the query to the website you choose.
See the [offline model check](CONTRIBUTING.md#checking-local-models-on-macos).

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
| macOS shows a switch as on but Skyhand still reports it off | Quit Skyhand, eject old installers, and reopen `/Applications/Skyhand.app`. Check **More → Permissions**. If this started after an update, remove only the stale Skyhand entry in the affected privacy pane and add the installed copy. Locally signed builds can require new grants. |
| Skyhand couldn't confirm a click or edit | Check the target app before repeating anything. Skyhand stops if the input may have arrived but the result is unclear. |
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
