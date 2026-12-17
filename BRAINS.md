# Brain adapters

Adapter review on 2026-12-17 used the linked upstream documentation. Tests replay synthetic responses against local HTTP servers. The build does not need a live account, charge a subscription, fetch new models or transmit a screen.

## Direct mode

Each turn sends the task, a JSON accessibility snapshot and, when available, a marked PNG encoded in memory. The guard from `skyhand-core` is a separate instruction. The agent runtime validates the returned action. Provider errors omit response bodies. A 75-second request timeout bounds stalled inference.

- [OpenAI Responses](https://developers.openai.com/api/docs/guides/images-vision) uses `POST /v1/responses`, [gpt-5.4-mini](https://developers.openai.com/api/docs/models/gpt-5.4-mini), JSON object mode, reasoning effort `none`, and `store: false`. Cost estimates use $0.75 per million input tokens and $4.50 per million output tokens. Cache discounts, taxes and special billing tiers can change the invoice. API keys are kept under `com.nexttek.skyhand.api` in the native credential store. The provider list contains no tokens or keys.
- [Ollama](https://docs.ollama.com/api/openai-compatibility) uses port 11434. Discovery queries [tags](https://docs.ollama.com/api/tags) and [model metadata](https://github.com/ollama/ollama/blob/main/api/types.go). Models marked remote or named cloud are excluded, including aliases reporting an upstream host.
- [LM Studio](https://lmstudio.ai/docs/developer/rest/list) uses port 1234. Discovery checks `GET /api/v1/models` for the model key and vision capability, with `/v1/models` as a compatibility fallback.
- [llama.cpp](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md), [vLLM](https://docs.vllm.ai/en/stable/serving/openai_compatible_server/) and [Jan](https://jan.ai/docs/desktop/api-server) use ports 8080, 8000 and 1337, respectively. Discovery checks `GET /v1/models`. Servers that require authentication for discovery or inference are unsupported.

Local inference sends OpenAI-compatible image and text parts to `POST /v1/chat/completions`. Discovery prefers grounding models and uses model-name hints only when vision capabilities are absent. This can miss custom aliases or include incompatible variants. Selectors include the model tag, e.g. `ollama:qwen3-vl:8b`. Token usage defaults to zero when omitted by the server.

Local-only discovery skips cloud credentials. Local transport is fixed to numeric IPv4 loopback, ignores proxy environment variables and refuses redirects. The local server itself is a trust boundary. A forwarding server can route traffic independently. Use locally installed weights and disable forwarding in [Ollama](https://docs.ollama.com/cloud) or Jan.
