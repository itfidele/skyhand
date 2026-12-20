# Interactive sessions in Skyhand

These changes are in the source tree. Run `cargo build --locked --workspace` and launch the new `target/debug/skyhand-app` with its matching agent. A busy older agent can finish its current work before Skyhand replaces it. The app keeps existing settings and task data. Live sharing, paid model acceleration and physical pointer animation start off.

## Try a disposable task

Open [the practice editor](guide-practice.html) from your local checkout in an otherwise empty browser window. It has three toggle buttons, a blank note and a simulated Send button. The page makes no network requests. Reloading it resets the counters. Use a blank browser profile if testing remote models. Those providers can receive information from the browser window as described below.

1. In **Brains**, select **Use commands**. Choose **Guide**, enter `Circle Grid then box Outline then draw an arrow to Preview`, and start. Bring the practice window forward within three seconds. The first mark should appear with a step number. You can also try `Underline Grid`.
2. Say `Make the background navy and the text white`, `Next step`, `Previous step` or `Clear annotations` with voice control on. You can enter those commands in **New task** too. Return to the selected window to see the drawing. Check that the counters remain at zero. A click through a mark goes to the underlying app.
3. Try dictation in **New task**. Review the words, cancel or edit, and check that nothing runs before submission. With **Control** selected, try `Focus Practice note`, then `Type blue` as separate commands. Check that the note contains one copy.
4. To test approval, use `Click Send` on the practice page. Verify the window and target in **Task inbox**. Try **Deny**, then repeat and choose **Approve once**. The page counts a click and displays a simulation message. It has no recipient or send mechanism. A changed target requires a new review.
5. With an authorized model selected, try `Type blue into Practice note and turn on Grid`. While it works, say `No, use green instead` and type `Also turn on Outline` in **Follow up**. Check the task ID, history and mode. Move the mouse during a step, then continue after checking the page. Slow models, an approval and manual takeover are useful points to repeat this check. Submitted input cannot be undone by stopping.
6. Use **Exit** on the floating bar or press Escape twice. Check that the mic and guide disappear. Use emergency stop on disposable work to verify that reopening Skyhand still requires **Turn back on**.

These steps are a manual test plan. Automated checks use synthetic speech, simulated controls, in-memory transports and isolated agents. They do not drive your desktop.

## Work in one session

| Control | Behavior |
| --- | --- |
| Dock, tray or app | Bring Skyhand forward. Start a task or enable voice control. |
| Ctrl Shift Space | Open Skyhand or exit interactive work when a session is active. In Settings choose Ctrl Shift H, Ctrl Shift J or Off instead. |
| Double Escape | Two separate unmodified presses within 500 ms exit an active session. The Off setting disables the configurable chord. Double Escape remains available while the listener works. |
| Exit | End interactive tasks, pending approvals for those tasks, guides, voice and Live. Scheduled work remains available. |
| Stop all | Stop active and pending work including queued scheduled runs. Future schedules remain configured. The bar button also closes the mic. A spoken Stop leaves local voice control listening. |
| Emergency stop | Stop and lock new work across restarts until an explicit unlock. See [platform shortcuts](../README.md#stop-or-take-over). |

Global shortcuts require the app to be running and permission to observe keys. The listener is passive. Your foreground app can also handle the keys. On macOS, check Input Monitoring. X11 support requires a local session. Use the on-screen buttons if shortcuts conflict.

**Ask** reads and answers. **Guide** can point or draw. **Control** can perform permitted actions. Starting voice control or dictation preserves the chosen mode. A completed voice command can change mode explicitly. Local speech uses Whisper. For partial commands such as `Find Grid`, Skyhand may check accessible control names locally and display a temporary match. It discards that preview when the words change. Final actions resolve targets independently. An uncertain recognition can pause or stop work.

**Follow up** pauses work for a correction. It binds the draft to a task and revision. If it goes stale, review the latest task in the inbox before applying it. Corrections preserve completed steps and mode, retire the previous plan and invalidate old approvals. Active model tasks are eligible. For paused, approval or completed model tasks, the follow-up window is ten minutes. Select a completed task in the inbox explicitly. Built-in actions require a complete new command. Unattended tasks and named rules are excluded.

A tutorial supports 1–12 visible accessibility controls, with one caption and shape per step. Models can also supply bounded paths relative to a control. OCR-only targets cannot anchor a persistent guide. Try moving the whole practice window on one display. The overlay can follow when the display, window, control and relative geometry are all verified. It hides on lost focus, an ambiguous target, a resize or an unverified move. X11 movement tracking requires RandR 1.5 monitor data.

Steps expire after ten minutes without a guide update. The shared control file holds an index, count, generation and colors. It contains no images, captions or target names.

## Live guidance and privacy

Use **Settings → Gemini Live** if you want continuous remote guidance. The app requires an unlocked connected agent, a saved Gemini key, Gemini pinned in **Brains**, Local only off, and a positive API budget. The service must accept the [Gemini Live WebSocket setup](https://aistudio.google.com/docs/live-api/get-started-websocket). Each connection requires **Start Live**. Your sharing switches persist between launches.

- **Share screen** also needs **Allow screen** for Gemini, Accessibility and screen capture permission. Choose the window by bringing it forward during the three-second countdown. Skyhand sends at most one verified, marked image per second. It pauses images when it cannot identify the foreground window, including when Skyhand is in front. Switching to a different identified window ends a single-window session.
- **Include other windows** on macOS 14.2+ includes eligible visible regular windows on the main display at selection time. It excludes unverified windows and does not add newly opened windows. Losing a selected window, a failed recheck or a focus change during capture can end the session. Check all visible windows first.
- **Share voice audio** enables a separate stream while **Voice control** is on. Install local speech first. Audio includes ambient sound and silence. Dictation never feeds this stream. Ask a question with `Ask Live …` by voice or in **New task**. Ordinary local voice commands still work, including desktop input in Control. Choose Ask or Guide for a read-only session.
- The bar and main window show sharing state and estimated cost. Use **End Live**, `Stop Live` or **Exit** to disconnect. Hiding or closing the indicator window ends sharing when the OS reports it hidden. Some window managers still report covered windows as visible. Revoking access, changing the provider or budget, emergency lock, transport loss or a ten-minute timeout also ends sharing. Reconnect manually. A request already transmitted can still be processed or billed.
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

- **Standard** checks for changes at 90 ms intervals. **Fast** checks at 35 ms and can reuse HTTP connections within a model task. Both require two matching changed observations to finish the wait early and use the same 1.5 second wait limit. More frequent checks can increase CPU use.
- **Cursor speed** controls the visible pointer animation. On macOS, **Move the system pointer** also paces a verified mouse fallback when native accessibility press is unsupported. Keyboard input, native presses and other platforms do not simulate this motion. **Pause before input** adds 0, 250 or 750 ms before each desktop action. Stop or takeover interrupts the delay.
- **OpenAI Fast mode** is a separate paid choice. Skyhand requests it for interactive GPT-5.4 mini tasks with direct OpenAI pinned. The estimate accounts for cached input and the returned tier when available. See [Fast mode](https://developers.openai.com/api/docs/guides/fast-mode) and [OpenAI pricing](https://developers.openai.com/api/docs/pricing).
- **Task inbox** shows active time, time to first useful step, available phase timings, provider, tokens and estimated charges. Approval time and focus countdown are distinct from active work. Model-host durations can include tool processing, so the categories need not add up to active time. Unknown charges are labeled accordingly.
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

The Vision check is macOS-specific. Local IPC tests need socket access. The baseline at `4e94e0a` passed 166 regular workspace tests. The updated checkout passed 221 regular tests, including the isolated agent and installer checks. The separately run synthetic Vision test passed in both versions. Formatting, strict Clippy, the workspace debug build, the app check without default features and both release-script tests passed. Windows checks covered selected cross-compiled modules. The Linux checks used isolated harnesses on macOS. Neither constitutes a full native platform test.

The benchmark ran in a debug build on an Apple M1 Max, macOS 27.2.1, arm64. It alternated Standard and Fast across 24 matched pairs. Each task waited for a simulated control to appear, resolved it using real command and policy code, hit-tested the coordinates in memory and waited for a verified change. Six target positions and render delays of 8, 28, 54, 76, 105 and 140 ms exercised both polling profiles.

| Elapsed time in milliseconds | Standard median | Standard p95 | Fast median | Fast p95 |
| --- | ---: | ---: | ---: | ---: |
| Request to first simulated click | 190.14 | 285.44 | 120.03 | 199.02 |
| Visible target to correct simulated click | 147.62 | 179.95 | 52.10 | 70.18 |
| Simulated click to verified change | 189.75 | 285.25 | 119.61 | 197.41 |
| Request to verified result | 465.30 | 567.02 | 253.82 | 349.16 |

Both profiles verified 24/24 tasks with zero wrong or missed clicks. Twelve policy cases repeated 100 times produced 1,200 expected decisions, including 400 expected approval requests, zero unexpected approvals and zero incorrect allows. The in-process stop test rejected 100/100 late workers, with median 0.0059 ms and p95 0.0079 ms from interruption to rejection. No remote provider or API spend was involved.

These are synthetic polling and control-loop measurements. Standalone built-in commands skip the two model-task waits. The harness excludes real applications, OS input delivery, physical microphone and cursor latency, model calls, network and startup countdown. It cannot establish end-to-end real desktop performance or speed relative to another product. No configured OSWorld 2.1 environment was present.

## Source map

| Area | Main files |
| --- | --- |
| Sessions, shortcuts and live controls | [App](../crates/app/src/main.rs), [views](../crates/app/src/views.rs), [experience](../crates/app/src/experience.rs), [shortcuts](../crates/app/src/shortcuts.rs), [daemon](../crates/daemon/src/lib.rs) |
| Safety, capture and permissions | [Response filtering](../crates/core/src/response.rs), [policy](../crates/core/src/safety.rs), [settings](../crates/core/src/store.rs), [perception](../crates/perception/src/lib.rs), [desktop selection](../crates/perception/src/macos/desktop.rs) |
| Tutorials and input | [Commands](../crates/brains/src/commands.rs), [annotations](../crates/core/src/annotation.rs), [overlay](../crates/overlay/src/tutorial.rs), [mouse movement](../crates/actuation/src/mac.rs), [MCP](../crates/mcp/src/lib.rs) |
| Speech and live transport | [Voice](../crates/inference/src/voice.rs), [Gemini Live](../crates/brains/src/live.rs), [transport tests](../crates/brains/src/live/tests.rs) |
| Speed, provider usage and benchmark | [Session](../crates/session/src/lib.rs), [providers](../crates/brains/src/lib.rs), [latency example](../crates/session/examples/latency.rs) |
