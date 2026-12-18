# Local speech playback

The app synthesizes English task summaries with Kokoro ONNX, voice 0 at normal speed. The runtime is loaded into the app process on demand. The mono waveform stays in memory, is converted to the default output device's sample rate and is copied to each speaker channel. No speech service or intermediate audio file is used.

## Install the optional runtime

1. Choose the trusted CPU shared-library release for the machine from [sherpa-onnx v1.12.14](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.14). The Rust adapter checks this exact [C API version](https://github.com/k2-fsa/sherpa-onnx/blob/v1.12.14/sherpa-onnx/c-api/c-api.h#L926-L1052) before passing any configuration. Other releases have different structure layouts.
2. Obtain [kokoro-en-v0_19](https://k2-fsa.github.io/sherpa/onnx/tts/pretrained_models/kokoro.html#kokoro-en-v0-19-english-11-speakers). Extract the contents directly into the app's `kokoro` directory. Place the runtime's C API library there too and retain its dependent native libraries, including ONNX Runtime, with their original names. Use the release's loader paths for dependencies.
3. Enable spoken summaries in Settings and use the default audio output device. Missing files or an incompatible runtime result in an error. The app never downloads or updates these files automatically.

Run `skyhand doctor --local-only` to see the active data directory. Place the files in its `kokoro` subdirectory. Existing installations keep their original directory. A configured `SKYHAND_HOME` overrides the data directory.

| Platform | Default directory for new installations |
| --- | --- |
| macOS | `~/Library/Application Support/com.nexttek.skyhand/kokoro` |
| Windows | `%LOCALAPPDATA%\com.nexttek.skyhand\kokoro` |
| Linux | `$XDG_DATA_HOME/com.nexttek.skyhand/kokoro` or `~/.local/share/com.nexttek.skyhand/kokoro` |

```text
kokoro/
  model.onnx
  voices.bin
  tokens.txt
  espeak-ng-data/
  libsherpa-onnx-c-api.dylib   (macOS)
  sherpa-onnx-c-api.dll        (Windows)
  libsherpa-onnx-c-api.so      (Linux)
  ... matching native runtime dependencies
```

Only install trusted native libraries, since they execute as the current user. Distribution builds with library validation may need compatible signing for the runtime and dependencies. Tests cover configuration layout and sample interpolation. Listening quality and live synthesis require installed assets and an audio device.
