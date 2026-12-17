<p align="center"><img src="assets/logo.png" width="128" alt="Skyhand logo"></p>

# Skyhand

Control your Mac by typing what you want. Simple commands run instantly on
your computer; anything else goes, with a screenshot, to the AI model you
choose. It answers in text or with clicks, keys and typing that you approve
first.

A small, fast Rust rewrite of the Opensky desktop app (MIT): one binary, no
Electron, no background services.

## Build

```sh
cargo build --release
./target/release/skyhand --help
```

## Try it

```sh
skyhand open calculator
skyhand scroll down a little
skyhand press cmd+shift+t
skyhand type "Hello there"
skyhand screenshot              # copies the screen to the clipboard
skyhand record 5 seconds        # saves a video in Movies
skyhand -n go back              # only show what would happen
skyhand                         # type commands one per line
```

Saved workflows:

```sh
skyhand 'save workflow web search ["open browser", "press primary+l", "type {{query}}", "press enter"]'
skyhand run workflow web search with rust language
skyhand list workflows
skyhand delete workflow web search
```

## AI connection

Set one key and Skyhand uses it (first found wins): `GEMINI_API_KEY`,
`OPENAI_API_KEY`, `OPENROUTER_API_KEY`, `AI_GATEWAY_API_KEY`,
`DEEPSEEK_API_KEY`, `TRUSTEDROUTER_API_KEY`, or `SKYHAND_CUSTOM_API_KEY` with
`SKYHAND_CUSTOM_BASE_URL`. Use `--provider ollama` for a local model.
Choose a model with `--model`.

## Works on its own, asks when it matters

* **Smart approval (default).** The AI keeps going until the task is done. It
  stops to ask only before risky steps: deleting, sending, buying, paying,
  publishing, sign-outs, security settings, destructive shortcuts like ⌘⌫, or
  terminal commands like `rm` and `sudo`. `--approval all|clicks|never`
  changes this.
* **You're always in charge.** Press **Esc** or move the mouse and it stops at
  once. Type **continue** to pick up where it left off.
* **Shown on screen.** A "working" pill shows while it runs. Questions appear
  as a card on screen; type your answer and it carries on. Labels, boxes and
  arrows point things out for 7 seconds. Clicks pass straight through them.
* **Doesn't get stuck.** If the screen doesn't change, it tries another way.
  If it repeats itself, it pauses.
* **History and notifications.** `skyhand --activity` shows what it did. Long
  tasks end with a notification.

macOS asks once for **Accessibility** (to press keys and click) and **Screen
Recording** (for screenshots) for your terminal app.

## Logo

`assets/logo.svg` and `assets/logo.png` (made with `skyhand --logo file.png`).

## License

MIT. See LICENSE.
