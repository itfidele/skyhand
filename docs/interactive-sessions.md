# Voice and typing in Skyhand

These changes are in the source tree. Run `cargo build --locked --workspace` and launch the new `target/debug/skyhand-app` with its matching agent. A busy older agent can finish its current work before Skyhand replaces it. The app keeps existing settings and task data. Live sharing, paid model acceleration and physical pointer animation start off.

[See the screenshots in How it works](../README.md#how-it-works) for the floating bar, on-screen guidance, controls and setup.

[Try a voice-only test across apps](browser-verification.md) to check switching windows, editing a blank document, comparing search results and controlling a video.

## Use the floating bar

Launch Skyhand with the app you want to use in front. Choose the microphone on the small badge at the top of the screen to speak. Click the symbol or its label to type. **Ctrl Shift Space** also opens the typing bar. Drag the logo in the expanded bar to move it.

When you quit with voice control on, Skyhand remembers to listen again on the next visible launch. Closing or hiding the window stops recording until you reopen it. The **Listening** indicator and stop button show when the microphone is on. Turning it off, using emergency stop, or revoking microphone access keeps it off. Dictation, Live sharing, and previous requests never restart with voice control.

On reopening, speak a new command directly. Older questions and approvals stay in **Activity**. You can still interrupt an action in progress to ask a question or correct it.

Submitting a request folds the bar into a status badge. The badge stays above ordinary windows on macOS, Windows and supported X11 desktops. Wayland controls its own window placement. Watch for **Listening**, **Looking**, **Opening**, **Thinking**, **Working** and **Mouse busy**. The white stop button beside **Listening** turns off voice control. During work, **Stop** cancels the request and turns off the microphone. A small microphone next to a different status means voice is still on. Permission prompts, action approvals and Live sharing keep their controls visible.

| On the bar | What to do |
| --- | --- |
| Text field | Type a request and press **Enter** or choose **Send**. |
| Collapse | Fold the bar and keep the draft. Escape also folds it when no prompt requires attention. |
| Draw frame | Drag around an item in the active window to limit a task to that area. |
| Microphone | Start or stop voice control. The mic can keep listening while you type. |
| More | Open Activity, Connections, Extensions, Settings or Permissions. Choose **Stop and hide** to turn off the mic and stop interactive work. |
| Stop | Cancel active and pending work, including queued scheduled runs. |

The bar chooses how to help from your words. `Explain this document` asks for a read-only answer. `Where is the export button?` requests a highlight. `Open Safari` or `Make the background blue` requests desktop control. Review the first control request. Choose **Allow & remember** once to keep control enabled across restarts, or **Not now** to leave it off. Change this choice in **More → Permissions**.

On macOS, enable Accessibility and Input Monitoring when asked, then return to the original app window. Skyhand remembers each automatic prompt across restarts. The operating system decides whether access is currently allowed. If you dismissed a prompt, use **More → Permissions → Open settings**.

Skyhand waits up to five minutes for the grants and the original window. Cancelling, changing the draft, restarting the microphone for a spoken request or quitting the app discards the pending request. Once the wait expires, return to the right window and ask again. A separate setup check with no waiting request still permits an already authorized direct browser launch on macOS. Sensitive actions require their own review.

Built-in commands handle simple instructions locally. Explanations and multi-step work can require a model. Automatic selection checks for local models first. Text-only models use the accessibility tree without screenshots. On Apple silicon, **Download & use** installs an optional local vision model. Both speech and vision downloads show the current file, transferred bytes, a percentage when the size is known, and **Cancel**. Local-only mode blocks downloads. Check **More → Connections** to choose a provider, limit Skyhand to built-in commands or review access. See [model setup](../README.md#connect-a-model).

Try `Open Facebook` to visit the homepage or `Search Facebook` to look it up on the web. For a specific browser, try `Open Google News in Chrome`. If a native app is missing, the local model can ask what you meant or suggest a search for you to review. A browser correction during a pending launch keeps the destination. Skyhand can bring an already running app forward. For tasks that need typing, Skyhand checks the intended app, waits briefly for a selected field to gain focus and stops if the field is ambiguous, protected or has changed. If an action might already have gone through, check the result before retrying.

## On-screen answers

Ask a question such as `What does the Export button do?` Skyhand looks for an open spot in the same window, preferably beside the item. A short answer appears in white text with a shadow. A mint outline, circle, arrow or underline can identify the relevant control. When space allows, the Skyhand pointer stays beside the highlight until the answer clears. You can click through the text and marks. These marks give you information without clicking or typing in the app.

Skyhand checks the foreground window and its accessibility information before showing the answer. Placement uses the controls that the app exposes and needs no extra screenshot. Apps can omit content from this information. A changing page, a protected field or a moved window can prevent an overlay. If no gap fits, a temporary reader can replace the badge without taking keyboard focus. Open **More → Activity** to read a previous reply. A question awaiting your input stays available through **Reply**. Type, speak or draw a frame to answer. The question clears when you send your answer and the task can continue.

The answer clears after 12 to 30 seconds, when you switch windows, or when you start the next request. Say or type `Hide answer` to clear it sooner. Each answer is shown automatically only for the current interactive request. Opening Skyhand again or running a schedule does not replay it.

## Try a disposable task

Open [the practice editor](guide-practice.html) from your local checkout in an otherwise empty browser window. It has three toggle buttons, a blank note and a simulated Send button. The page makes no network requests. Reloading resets the counters. Use a blank browser profile if testing remote models. Those providers can receive information from the browser window as described below.

1. Enter `Circle Grid then box Outline then draw an arrow to Preview`. The first mark should appear with a step number. You can also try `Underline Grid`.
2. Try `Next step`, `Previous step` and `Clear annotations`. With a tutorial visible, try `Make the background navy and the text white` to change the caption colors. Check that the counters stay at zero. Clicking through a mark still reaches the underlying app.
3. Try **Draw frame** around the whole Grid button. Enter `What is this?`. For a separate test, frame Grid again and try `Click this`. Allow control only if the selected window and intended click are correct.
4. With no frame selected, enter `Focus Practice note`, then `Type blue` as separate requests. Check that the note contains one copy.
5. Enter `Click Send` and review the target on screen. Choose **Deny**, then repeat and choose **Approve once**. Only the approved click should increment the page counter. The page has no recipient or send mechanism. A changed target requires a new review.
6. With a model connected, try `Turn on Outline and add blue to Practice note`. While it works, ask `What have you done so far?`. Check the answer before choosing **Continue**. Try a correction such as `Wait, keep the original text` while a model task runs. Check the task history in **More → Activity**.
7. Move the mouse during an interactive action. Check for **Mouse busy**. Release any held buttons and wait two seconds. Skyhand resumes if the original target still matches. A keyboard interruption, explicit pause or changed target requires manual review. Choose **More → Stop and hide** or press Escape twice. Check that voice, Live and guides stop. Use emergency stop only on disposable work. Reopening Skyhand should still require **Turn back on**.

These are manual checks. The automated examples use synthetic speech, simulated controls, in-memory transports and isolated agents.

## Draw a frame

Keep the entire target window on the primary display. End Live sharing before selecting a frame. When you draw during interactive work, Skyhand first pauses it. Select **Draw frame**, drag inside the window and release. Press Escape once to cancel. Include the complete control. A tight frame can resolve `Explain this` or `Click this` without naming it. If several controls match, draw a smaller frame or type the exact label. Without a frame the local parser also requires a unique target for `Click this`.

- Skyhand checks the complete window locally for protected content. The picker itself does not request a screenshot. When a framed task needs pixels, the capture path masks the area outside the selection before passing an image to the model. A frame cannot make a blocked window eligible.
- A framed task can answer questions, highlight or click verified controls fully inside the rectangle. It cannot type, press keys, scroll, open apps, search the web or use external tools. Text recognized from pixels alone cannot be clicked. A click inside a frame can still affect the rest of the app.
- Keep the selected document, window position, size and display unchanged. If verification fails, select a new frame. A follow-up can narrow an existing frame. The task stores the selection and window identity for rechecks. The selection does not constrain separate scheduled work or a Live sharing session.

## Speak, type and follow up

Choose **More → Settings → Voice input** to install local English recognition. Choose **Microphone** on the bar to start listening. Try `Find Grid`. Speak or type your request in your own words, for example “Explain this document”. “Computer” is optional. The mic can hear other people and your speakers. Turn it off when you are done. A partial phrase may show a temporary local match. The final command resolves its target again. Uncertain recognition can pause or stop work.

Opening the typing bar during a running model task pauses it and ties your reply to that exact request. If the task changes before you send the draft, review it in **Activity**. A correction keeps the completed steps and permissions, replaces the pending plan and invalidates its approval. A side question is read-only. The original task stays paused after the answer until you choose **Continue**. If Skyhand asks a clarifying question, type or say your reply. You can also draw a frame and choose **Use frame as answer**, or include the frame with your typed reply. A reply or a spoken “yes” cannot approve a sensitive action. Review the exact action on screen and choose **Approve once** or **Deny**.

Model tasks support follow-ups while running and for ten minutes after pausing, requesting approval or completing. You can follow up after the on-screen text disappears. Choose older conversations explicitly in **Activity**. A question about a finished task does not restart it. Most built-in commands require a complete replacement command. A pending browser launch can also take a browser correction. Unattended tasks and named rules cannot receive follow-ups.

Type `Do this every Monday` to draft a recurrence for the last goal, or include a goal and time, such as `Every Monday at 9 AM open Calendar`. Review the goal and local time before confirming. Omitting the time uses 8 AM. A temporary frame cannot be scheduled. Schedules run as unattended Control tasks. Open **More → Settings → Manage schedules** to review or remove saved rules.

## Pause or stop

| Control | Behavior |
| --- | --- |
| Mouse takeover | Pauses input while you move, scroll or hold a button. After two seconds of idle time, Skyhand checks the target before resuming. A step already sent to the operating system cannot be undone by stopping. |
| Keyboard takeover or explicit pause | Inspect the active window, then choose **Continue**. |
| Ctrl Shift Space | Opens or folds the typing bar and keeps your draft. In Settings choose Ctrl Shift H, Ctrl Shift J or Off instead. |
| Double Escape | Two separate unmodified presses within 500 ms stop interactive work and hide the bar. The Off setting disables the configurable chord. Double Escape remains available while the listener works. |
| More → Stop and hide | Ends interactive tasks, their pending approvals, guides, voice and Live. Scheduled work stays separate. |
| Stop | Stops active and pending work. Future schedules remain configured. The bar button closes the mic. A spoken Stop leaves local voice control listening. |
| Emergency stop | Stops work and locks Skyhand across restarts until you choose **Turn back on**. See [platform shortcuts](../README.md#stop-or-take-over). |

Global shortcuts require the app to be running and permission to observe keys. The listener is passive. Your foreground app can also handle the keys. On macOS, check Input Monitoring. X11 support requires a local session. Use the on-screen buttons if shortcuts conflict.

On macOS the controller runs inside the open app for ordinary use. A separate background agent is available for login and schedules. If its permissions differ from the app’s, Skyhand tries to reconnect the idle agent once. You can retry in **More → Permissions → Reconnect**. Failed commands stay stopped. To close the frontmost System Settings window, ask “Close Settings” again and review the action. Skyhand will leave dialogs alone.

## Magic Mouse and tutorials

When Skyhand points to a control or clicks it, its **Magic Mouse** pointer moves over the target and fades. This visual overlay lets clicks pass through to the underlying app. The system pointer can stay in place. See [performance and cost](#performance-and-cost) for the separate macOS pointer movement option. A mark shows the intended target. Check the app itself to confirm what changed.

A tutorial supports 1–12 visible accessibility controls, with one caption and shape per step. Models can also supply bounded paths relative to a control. OCR-only targets cannot anchor a persistent guide. Try moving the whole practice window on one display. The overlay can follow when the display, window, control and relative geometry are all verified. It hides on lost focus, an ambiguous target, a resize or an unverified move. X11 movement tracking requires RandR 1.5 monitor data.

Steps expire after ten minutes without a guide update. The shared control file holds an index, count, generation and colors. It contains no images, captions or target names.

## Live guidance and privacy

Use **More → Settings → Gemini Live** if you want continuous remote guidance. The app requires an unlocked connected agent, a saved Gemini key, Gemini pinned in **Connections**, Local only off, and a positive API budget. The service must accept the [Gemini Live WebSocket setup](https://aistudio.google.com/docs/live-api/get-started-websocket). Each connection requires **Start Live**. Your sharing switches persist between launches.

- **Share screen** also needs **Allow screen** for Gemini, Accessibility and screen capture permission. Choose the window by bringing it forward during the three-second countdown. Skyhand sends at most one verified, marked image per second. It pauses images when it cannot identify the foreground window, including when Skyhand is in front. Switching to a different identified window ends a single-window session.
- **Include other windows** on macOS 14.2+ includes eligible visible regular windows on the main display at selection time. It excludes unverified windows and does not add newly opened windows. Losing a selected window, a failed recheck or a focus change during capture can end the session. Check all visible windows first.
- **Share voice audio** enables a separate stream while **Voice control** is on. Install local speech first. Audio includes ambient sound and silence. Dictation never feeds this stream. Say or type `Ask Live …` in the bar for a question about the shared content. Ordinary local voice commands still work, including desktop input if you allow control.
- Check the sharing indicator and estimated cost. Use **End Live**, `Stop Live` or **More → Stop and hide** to disconnect. Hiding or closing the indicator window ends sharing when the OS reports it hidden. Some window managers still report covered windows as visible. Revoking access, changing the provider or budget, emergency lock, transport loss or a ten-minute timeout also ends sharing. Reconnect manually. A request already transmitted can still be processed or billed.
- Live supplies checked captions and has no desktop tools. Screen and voice data can continue during a normal task. The task uses its own approval and observation loop. The Live connection never switches providers. Standard model tasks can use other providers you have authorized.

| Destination | Data |
| --- | --- |
| Local SQLite database | Settings, tasks and corrections, approvals, steps, summaries, activity, schedules, timing and usage. Tool results may persist while work is paused or awaiting approval. Text can contain sensitive content. |
| Local speech and screen processing | Audio samples and screenshot bytes are processed in memory. Live buffers hold at most one pending frame and eight audio packets. Frames older than one second and audio older than 300 ms are dropped before dispatch. |
| Local model or authorized snapshot provider | Task text, history and permitted skills or tool results, accessible controls and marked images as needed. Check the configuration of local model servers and CLI hosts. |
| Gemini Live | The guidance instruction, explicit questions and the selected image and audio streams. Completed captions are filtered for display. The app does not write Live media or captions to task history. |
| External tools | Enabled MCP clients and servers may receive observations, arguments or results according to the permitted calls. |

Keep private material out of selected windows. Protected-app checks, pre- and post-capture accessibility checks, output filtering and action-risk rules are safeguards with limits. They cannot identify every secret, inaccessible field, deceptive label or transient prompt. Third parties control their own retention and billing. Google lists [data use and Live rates by tier](https://aistudio.google.com/docs/pricing#gemini-live-1). Free-tier requests may be used for product improvement.

## Performance and cost

For interactive requests, a command-line provider has 30 seconds to start.
After it starts, each screen read or completed step renews a 75-second limit
on waiting for the next response. Direct model requests also have a
75-second limit. User interruptions can extend the wait. The overall task
budget still applies. After a timeout or an unconfirmed click, check what
changed in the app before repeating a request.

- **Standard** checks for changes at 90 ms intervals. **Fast** checks at 35 ms and can reuse HTTP connections within a model task. Both require two matching changed observations to finish the wait early and use the same 1.5 second wait limit. More frequent checks can increase CPU use.
- **Cursor speed** controls the visible pointer animation. On macOS, **Move the system pointer** also paces a verified mouse fallback when native accessibility press is unsupported. Keyboard input, native presses and other platforms do not simulate this motion. **Pause between steps** sets a minimum gap of 0, 250 or 750 ms between interactive actions. The first starts immediately. Time spent reading the screen counts toward the gap. Scheduled and hosted actions still wait before each input. Stop or takeover interrupts the delay.
- **OpenAI Fast mode** is a separate paid choice. Skyhand requests it for interactive GPT-5.4 mini tasks with direct OpenAI pinned. The estimate accounts for cached input and the returned tier when available. See [Fast mode](https://developers.openai.com/api/docs/guides/fast-mode) and [OpenAI pricing](https://developers.openai.com/api/docs/pricing).
- **Activity** shows active time, time to first useful step, available phase timings, provider, tokens and estimated charges. Waiting for approval is separate from active work. Model-host durations can include tool processing, so the categories need not add up to active time. Unknown charges are labeled accordingly.
- The Live meter shows session duration, frame count, microphone seconds, reported tokens and estimated cost. It counts input between server reports and includes billed audio output even though Skyhand only displays captions. Each ordinary task and Live connection uses its own estimate against the configured budget. A delayed usage report or response can cross the limit. Use provider controls for account-wide limits.

## Reproducible checks

Run from the workspace root with dependencies cached.

```sh
cargo fmt --all -- --check
cargo clippy --offline --locked --workspace --all-targets -- -D warnings
cargo build --offline --workspace --locked
cargo test --offline --workspace --locked --no-fail-fast
cargo test --offline --locked -p skyhand-perception --lib -- --ignored --exact macos::vision::tests::recognize_synthetic_blank_image
cargo run --offline --locked -p skyhand-session --example latency
python3 scripts/test-release.py
```

The Vision check is macOS-specific. Local IPC tests need socket access. For the earlier polling benchmark, the baseline at `4e94e0a` passed 166 regular workspace tests. The benchmark revision passed 221 regular tests, including the isolated agent and installer checks. The separately run synthetic Vision test passed in both versions. Formatting, strict Clippy, the workspace debug build, the app check without default features and both release-script tests passed. Windows checks covered selected cross-compiled modules. The Linux checks used isolated harnesses on macOS. Neither constitutes a full native platform test.

The benchmark ran in a debug build on an Apple M1 Max, macOS 27.2.1, arm64. It alternated Standard and Fast across 24 matched pairs. Each task waited for a simulated control to appear, resolved it using real command and policy code, hit-tested the coordinates in memory and waited for a verified change. Six target positions and render delays of 8, 28, 54, 76, 105 and 140 ms exercised both polling profiles.

| Elapsed time in milliseconds | Standard median | Standard p95 | Fast median | Fast p95 |
| --- | ---: | ---: | ---: | ---: |
| Request to first simulated click | 190.14 | 285.44 | 120.03 | 199.02 |
| Visible target to correct simulated click | 147.62 | 179.95 | 52.10 | 70.18 |
| Simulated click to verified change | 189.75 | 285.25 | 119.61 | 197.41 |
| Request to verified result | 465.30 | 567.02 | 253.82 | 349.16 |

Both profiles verified 24/24 tasks with zero wrong or missed clicks. Twelve policy cases repeated 100 times produced 1,200 expected decisions, including 400 expected approval requests, zero unexpected approvals and zero incorrect allows. The in-process stop test rejected 100/100 late workers, with median 0.0059 ms and p95 0.0079 ms from interruption to rejection. No remote provider or API spend was involved.

These are synthetic polling and control-loop measurements. Standalone built-in commands skip the two model-task waits. The harness excludes real applications, OS input delivery, physical microphone and cursor latency, model calls, network and startup time. It cannot establish end-to-end real desktop performance or speed relative to another product. No configured OSWorld 2.1 environment was present.

## Source map

| Area | Main files |
| --- | --- |
| Sessions, shortcuts and live controls | [App](../crates/app/src/main.rs), [views](../crates/app/src/views.rs), [experience](../crates/app/src/experience.rs), [shortcuts](../crates/app/src/shortcuts.rs), [daemon](../crates/daemon/src/lib.rs) |
| Request interpretation | [Routing](../crates/brains/src/commands/routing.rs), [schedule drafts](../crates/brains/src/commands/schedule.rs), [frame picker](../crates/app/src/selection.rs), [selection checks](../crates/core/src/region.rs) |
| Safety, capture and permissions | [Response filtering](../crates/core/src/response.rs), [policy](../crates/core/src/safety.rs), [settings](../crates/core/src/store.rs), [perception](../crates/perception/src/lib.rs), [desktop selection](../crates/perception/src/macos/desktop.rs) |
| Tutorials and input | [Commands](../crates/brains/src/commands.rs), [annotations](../crates/core/src/annotation.rs), [overlay](../crates/overlay/src/tutorial.rs), [mouse movement](../crates/actuation/src/mac.rs), [MCP](../crates/mcp/src/lib.rs) |
| Speech and live transport | [Voice](../crates/inference/src/voice.rs), [Gemini Live](../crates/brains/src/live.rs), [transport tests](../crates/brains/src/live/tests.rs) |
| Speed, provider usage and benchmark | [Session](../crates/session/src/lib.rs), [providers](../crates/brains/src/lib.rs), [latency example](../crates/session/examples/latency.rs) |
