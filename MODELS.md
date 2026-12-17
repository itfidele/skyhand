# Local inference

Voice input uses the default microphone, mixes to mono and resamples to 16 kHz in memory. Click Voice to start, then click again to end or pause for 1.1 seconds. A level gate ends the recording after speech, with a 30-second maximum. Review the transcript before running. The English speech model runs through whisper-rs and whisper.cpp in the same process.

Choose **Settings → Download model** while local-only is off, or copy [ggml-tiny.en.bin](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-tiny.en.bin) into the app data directory offline. The downloader validates SHA-256 `921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f` before installing this 77.7 MB file. No recordings are saved.

For output see [Kokoro setup](TTS.md). Model weights and optional native libraries are separate downloads. No model was downloaded during development.
