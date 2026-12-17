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

## Agent hosts

Discovery checks for executables in absolute PATH directories and common application locations. Unless local-only is active, it runs `codex login status` and `claude auth status --json` concurrently with five-second timeouts. Only successful exit statuses count. Both output streams are discarded. The CLIs retain responsibility for account selection, billing and login. The app removes ambient API key overrides from child environments and never reads CLI credential files. A successful status cannot establish available quota or prove plan entitlement.

The following options were cross-checked against upstream references and the installed CLIs on 2026-12-17.

- Codex CLI 0.177.3 supports [noninteractive JSONL](https://developers.openai.com/codex/noninteractive/) via `codex exec --json --ephemeral --ignore-user-config --skip-git-repo-check --sandbox read-only -`. The adapter uses [configuration overrides](https://developers.openai.com/codex/config-reference/) for developer instructions, disables shell, plugin, hook, web search and other unrelated capabilities, and registers an [HTTP MCP server](https://developers.openai.com/codex/mcp/) with explicit tools and a bearer environment variable. It reads the last completed agent message and rejects failed turns.
- Claude Code 2.1.341 supports [noninteractive stream JSON](https://code.claude.com/docs/en/cli-reference) via `claude -p --output-format stream-json --verbose --restricted --no-session-persistence --strict-mcp-config`. Built-in tools and slash commands are disabled. The allowed tools list names individual session tools. Unlisted requests requiring permission are denied. The [MCP configuration](https://code.claude.com/docs/en/mcp) in a temporary directory contains a loopback URL and an environment variable reference. The adapter requires a successful final result event.

Both commands receive the task through stdin and the common guard in a higher-priority instruction. The ephemeral endpoint is task-scoped. The adapter polls for incoming requests and cancellation every 10 ms while waiting. A host is killed on a polling error. The CLI chooses its default model, which may change between invocations. The picker reports plan usage, with no per-token invoice estimate. Older CLI releases may reject these options. No host invocation saves a resumable CLI session. Vendor-side retention and system-level logging are separate from application storage.

The mock tests use temporary executable fixtures for both hosts on Unix. They check command flags, isolation, cancellation, sign-in failure and final result parsing. No live subscription was exercised.

## Additional direct providers

The default API key order is `anthropic`, `openai`, `gemini`, `openrouter`. Keys use the same OS store and per-provider consent as the Responses adapter. These defaults were checked against official references on 2026-12-17. Estimated USD costs use the published standard input and output rates per million tokens, rounded only for display. The runtime receives actual usage after a response. A final request or a charge with no response can exceed a configured budget.

| ID | Model | Interface | Input / output USD |
|---|---|---|---|
| anthropic | [claude-sonnet-4-6](https://platform.claude.com/docs/en/models/overview) | [Messages and computer tool](https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool) | 3 / 15 |
| gemini | [gemini-3.1-flash-lite](https://ai.google.dev/gemini-api/docs/pricing#gemini-3.1-flash-lite) | [generateContent](https://ai.google.dev/api/generate-content) with JSON output and inline images | 0.25 / 1.50 |
| openrouter | [openai/gpt-5.4-mini](https://openrouter.ai/openai/gpt-5.4-mini) | [Chat Completions](https://openrouter.ai/docs/api-reference/overview) with a fixed model ID | 0.75 / 4.50 |

The Anthropic adapter exposes `computer_20251124` with the `computer-use-2025-11-24` beta header on image turns. For a click or movement proposal, image coordinates must resolve to a single non-protected observation element. The adapter translates it into a click or point using that element's ID. It also translates screenshot, typing and key requests. Unsupported commands, multiple proposals and ambiguous targets trigger schema retries. The general JSON action path remains available. Each turn starts from the latest observation and task checkpoint. No adapter has an input driver.

Gemini includes thinking tokens in output costs. OpenRouter routes to an upstream provider, which also processes the selected window. All three adapters have local HTTP fixture tests for authentication headers, multimodal request shapes, action parsing and cost. No live API key or provider latency was tested.

The built-in provider is registered after local servers when its model runtime reports ready. It requests no API key and has no remote fallback of its own.
