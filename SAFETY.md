# Safety review

Treat this build as a supervised preview. Try POINT on an isolated desktop first. Never use live accounts or valuable files for acceptance tests.

## Boundaries

Model responses enter the same typed action parser as MCP calls. Only the UI can release a held task. An action is bound to a visible mark or the focused field. Unknown fields and arbitrary coordinates are rejected. POINT cannot perform mutations. The model guard treats window contents as data, and the observation filter suppresses several direct instruction patterns. This is a heuristic, not a guarantee against visual prompt injection.

Secure text fields, known credential and banking apps, recognizable challenges and command surfaces are blocked. Use an explicit app allowlist for sensitive machines. A denylist cannot identify every custom app, translation, spoofed control, website, payment page or malicious local service. Never type secrets into a task. An ordinary text field may contain private text. A model can see it when you give it access.

Unknown buttons, actions that look irreversible and most keyboard shortcuts require one-time approval. Inspect the exact proposed action, application, window and target. A changed observation invalidates approval. There is no global approval switch. Treat ambiguous state after a crash as requiring verification before retrying.

## Driver and privacy

The macOS event tap is passive. It compares event source and tag, detects other drivers, and issues cancellation on Option-Escape. It retains no keystrokes. A file lock serializes mutations between processes. Cancellation invalidates existing work before the next input boundary. A dispatched OS action cannot be recalled. During a blocking model request the network call can outlive cancellation.

Observations are transient. SQLite contains task text, status, action summaries, approval details and settings. These may include document names and sensitive content. Disk encryption and a dedicated OS account are recommended. Cloud approval shares the active window and task history with the selected provider. Provider-side logging and independently configured proxies, local servers or host applications are outside the app's control. Local-only restricts inference to loopback and installed local models.

External MCP clients have access to observations. Use only trusted clients. HTTP binds IPv4 loopback with a per-session bearer token and rejects browser origins. Stop the server when finished. Never expose the socket or token externally.
