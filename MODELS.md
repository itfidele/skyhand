# Local inference

Voice input uses the default microphone, mixes to mono and resamples to 16 kHz in memory. Click Voice to start, then click again to end or pause for 1.1 seconds. A level gate ends the recording after speech, with a 30-second maximum. Review the transcript before running. The English speech model runs through whisper-rs and whisper.cpp in the same process.

Choose **Settings → Download model** while local-only is off, or copy [ggml-tiny.en.bin](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-tiny.en.bin) into the app data directory offline. The downloader validates SHA-256 `921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f` before installing this 77.7 MB file. No recordings are saved.

For output see [Kokoro setup](TTS.md). Model weights and optional native libraries are separate downloads. No model was downloaded during development.

## Optional vision fallback on Apple Silicon

When the brain list is empty, choose **Download fallback model** with local-only mode off. This installs approximately 563 MB. You can then turn local-only mode back on. For offline installation, copy all three files unchanged into the app data directory. Detection only checks file presence. Installation and first runtime initialization verify the SHA-256 values below.

| File | SHA-256 |
|---|---|
| [SmolVLM-500M-Instruct-Q8_0.gguf](https://huggingface.co/ggml-org/SmolVLM-500M-Instruct-GGUF/blob/72e986006ef53e37cdd3f6d4241c90b0f01df376/SmolVLM-500M-Instruct-Q8_0.gguf) | `9d4612de6a42214499e301494a3ecc2be0abdd9de44e663bda63f1152fad1bf4` |
| [mmproj-SmolVLM-500M-Instruct-Q8_0.gguf](https://huggingface.co/ggml-org/SmolVLM-500M-Instruct-GGUF/blob/72e986006ef53e37cdd3f6d4241c90b0f01df376/mmproj-SmolVLM-500M-Instruct-Q8_0.gguf) | `d1eb8b6b23979205fdf63703ed10f788131a3f812c7b1f72e0119d5d81295150` |
| [llama-b13414-bin-macos-arm64.tar.gz](https://github.com/ggml-org/llama.cpp/releases/expanded_assets/b13414) | `59ab463eb8f8689673c3911c7ed8604a014131d947b7630b70f24caf12856fea` |

The in-process adapter loads the [llama.cpp C API](https://github.com/ggml-org/llama.cpp/blob/b13414/include/llama.h) and [multimodal library](https://github.com/ggml-org/llama.cpp/blob/b13414/tools/mtmd/mtmd.h) from this release. It uses the [model chat template](https://huggingface.co/HuggingFaceTB/SmolVLM-500M-Instruct/blob/main/chat_template.json), a bounded text observation, and an optional in-memory image. The runtime requests GPU offload. Weights and model contexts are reopened each step, which may increase latency. This small model may return invalid actions or misidentify controls.

Runtime loading, Metal compatibility, library validation in a signed app, output quality and latency still require a live installation test. Other architectures can use a separately installed local vision server. Do not substitute a different llama.cpp build without updating the FFI layout and release checksums together.
