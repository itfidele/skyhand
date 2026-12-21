# Testing Skyhand by voice on macOS

The goal is to switch apps, find a source, choose a photo and control a
video without touching the keyboard or mouse after setup. The December 20,
2026 test verified individual steps. A complete live microphone run across
apps is still pending.

## Try a hands-free run

Use a blank TextEdit document and a browser window without private content.
Open Skyhand, allow control and enable **Accessibility**, **Input Monitoring**
and **Microphone** for the installed copy. Choose a local model for screen
questions and allow screen capture if prompted. Turn on the microphone and
check for **Listening**. Give one instruction at a time. The wording below
is an example.

| Say | Check before continuing |
| --- | --- |
| “Open Calculator.” Then “Switch to TextEdit.” | Each app comes forward in turn. The blank document has focus. |
| “Type meeting notes for Friday.” Then “Undo.” | Only the blank document changes. Undo removes the edit. |
| “Search Google for pictures of the moons of Mars in Chrome.” | Chrome shows the query. A verification page means the hands-free run stops here. |
| “Which result is from NASA?” Then “Show me the best match.” | The answer refers to a visible result. The Skyhand pointer identifies the intended link without opening it. |
| “Open the NASA result.” Then “How many moons does Mars have?” | Check the website and compare the answer with the page. |
| “Search YouTube for NASA Mars helicopter in Safari.” | Safari comes forward with the right results. Choose a video by title and ask Skyhand to open it. |
| “Full screen.” Then “Pause the video.” | The player expands and playback stops. Check that **Play** is available. |
| “Resume the video.” Then “Exit full screen.” | Playback resumes and the page returns to its regular layout. |
| “Click Settings.” Then “Click Playback speed.” Then “Speed up the video.” | On a player with an accessible increase button, the displayed speed goes up one step. |
| “Close tab.” Then “Stop listening.” | Only the video tab closes. The listening indicator disappears. |

Record a step as assisted if you need to type, click, correct focus or
choose a result by hand. If the target changes, say “Stop.” For an emergency,
say “Emergency stop.” That locks control until you choose **Turn back on**.

## What ran on the installed builds

### 0.2.10-local.2

We pinned Qwen3-VL-2B-Instruct, enabled **Local only** and checked that
the saved list of remote model permissions was empty. The packaged model
answered a test prompt while macOS blocked IP connections. The
[five offline checks](../CONTRIBUTING.md#checking-local-models-on-macos)
also passed against the downloaded models. They use the macOS Samantha
voice, Silero and Whisper. None opens a microphone or sends input to apps.

| Check | Result |
| --- | --- |
| Four requests in one listening loop | Recognized opening Calculator, switching to Safari, scrolling down and emergency stop in sequence. |
| Spoken question and field request | Answered 7 × 9 with 63. For “Type in the field and search for Google News,” proposed entering only “google news” in the simulated search field and submitting it. |
| Spoken question about a saved page | Read “Phobos from 5,800 Kilometers” from the [NASA screenshot](../assets/screenshots/nasa-photo.png) without a page title or accessibility text. |
| Browser planning | Picked the page search field over the address bar, distinguished a general web search and suggested a service after a failed app launch. |
| Image input | Returned a JSON object for a synthetic image. |

The model also proposed submitting plain dictation in a separate planning
example. Skyhand checks intent independently before pressing Enter. The
regression test rejected submission for “Put the words summer vacation here.”

On the previous build, a reviewed lookup failed after the screen changed.
Another paused with an approval still pending. The new tests check that a
label update in the same window can leave a literal lookup valid, while
changing the query, window or page title invalidates it. A pending
approval still needs an explicit choice. These checks do not demonstrate
a live web search or a full hands-free run.

### 0.2.10-local.1

The installed app retained Accessibility, Input Monitoring, its saved
control choice and Local only across a quit and reopen. A typed “Open
Calculator” reached its first action in 321 ms using the built-in command.
Replacing this locally signed build changed its signature. macOS rejected
the earlier privacy entries even though Skyhand retained its settings.

### 0.2.8-local.7

Skyhand kept its saved control choice. macOS reported Accessibility and
Input Monitoring unavailable after the local signature changed. We ran the
browser launch tests with the microphone off. After reopening the app, we
also verified the **Listening** state. A direct browser launch can still work
without desktop control because it sends a fixed website address to macOS.

The installed app opened real YouTube search results for “NASA Mars
helicopter” in four installed browsers. We checked the window titles.

| Browser | Input to Skyhand | Time to first action |
| --- | --- | ---: |
| Chrome | Recognized audio sample submitted as a spoken request | 93 ms |
| Safari | Text request | 59 ms |
| Firefox | Text request | 268 ms |
| Edge | Text request | 291 ms |

These are single measurements starting **after** recognition. They exclude
audio capture, transcription and page loading. The first action took 101 ms
for a Google search for a close-up of Phobos in Chrome. We verified
the search title only. The new browser typing checks, link preview and player
phrases still need a live run with both macOS control permissions enabled.

### Speech recognition

We generated three sets of 12 English clips with the macOS Samantha voice
at 155 or 165 words per minute. A local test harness fed 16 kHz mono audio
through Skyhand’s voice detector, Whisper and request router. It decoded
each complete phrase once. **33 of 36** matched after ignoring punctuation
and capitalization. All 12 native-app samples matched, including switching
to Finder, opening TextEdit, typing, undo, pause and emergency stop.

| Spoken | Heard | Effect |
| --- | --- | --- |
| “Which photo shows the closer view of Phobos?” | “…of Fovos?” | Routed as a question with the wrong name. |
| “And Venus?” | “Envenus.” | Skyhand requested clarification. “What about Venus?” worked in a separate clip. |
| “…in Firefox.” | “…and Firefox.” | Lost the explicit browser choice. |

Only the Chrome YouTube sample went from this audio test to the installed
app. The other clips tested transcription and routing only. This sample
cannot predict recognition accuracy for other voices or a noisy room.

### Repeat the listening test

With Skyhand’s speech models already installed on macOS, run this from
the repository root.

```sh
cargo test --offline --locked -p skyhand-inference --features voice --lib macos_consecutive_voice_requests -- --ignored
```

This separate test passed with four requests in a single listening loop.
It checks “Open Calculator,” “Switch to Safari,” “Scroll down” and
“Emergency stop” in order. It uses locally generated audio, activates no
microphone and sends no commands to your desktop.

### 0.2.8-local.6

The [walkthrough screenshots](../README.md#voice-control-in-a-browser)
come from the installed Google Chrome using an isolated test profile and
live websites. Requests went to Skyhand's desktop controller as text.

| Site | Skyhand completed | Browser test assistance or limitation |
| --- | --- | --- |
| Google | Submitted “NASA Mars moons” with Enter. | The test entered the query. Google requested human verification, so we stopped the Google flow and opened NASA directly. |
| NASA Science | Answered two page-specific questions with the local vision model. The [Mars answer](https://science.nasa.gov/mars/moons/) took 6.28 s and the [Venus answer](https://science.nasa.gov/venus/venus-facts/) took 5.56 s. | The test opened each source and brought the relevant text into view. |
| NASA Image and Video Library | Toggled off audio and video, submitted the form, scrolled 240 pixels, compared the 5,800 km and 6,800 km photos and pointed to the closer one. | The test filled the search field and focused controls. Skyhand paused on click attempts. The test opened the selected link. |
| [YouTube](https://www.youtube.com/watch?v=wMnOo2zcjXA) | Submitted the search, clicked full screen, resumed and paused playback with Space, increased speed from 1× to 1.05× and closed the test tab. | The test entered the query, selected the video, focused the player and opened the speed menu. Speed was checked after reloading. |

The [NASA catalog record](https://images.nasa.gov/details/PIA10367)
identifies the selected photo as *Phobos from 5,800 Kilometers*, credited
to NASA/JPL-Caltech/University of Arizona. We checked the
[original JPEG](https://images-assets.nasa.gov/image/PIA10367/PIA10367~orig.jpg)
separately. It measures 3,963 × 3,360 pixels.
