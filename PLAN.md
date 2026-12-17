# Skyhand by Nexttek implementation plan

The workspace starts from an existing Rust CLI. Preserve that baseline in Git, then replace the executable path with a shared, policy-enforcing runtime. Keep native calls at the edges. Model output, screen text and external tool calls are untrusted. Share one driver, cancellation token and policy across callers. Separate the passive display layer from the app UI.

## Components
- skyhand-core owns validated requests, task transitions, guards, input arbitration and durable state.
- skyhand-perception returns compact, marked observations from native desktop APIs.
- skyhand-actuation resolves and performs accessibility and input actions.
- skyhand-overlay renders non-interactive native guidance.
- skyhand-brains detects, selects and calls installed hosts, APIs and local engines.
- skyhand-mcp exposes the guarded operations over stdio and loopback HTTP.
- skyhand-cli assembles interactive commands and diagnostics.
- skyhand-inference isolates local voice and optional model runtimes.
- skyhand-app presents GPUI controls and task state.
- skyhand-daemon runs the persistent queue, schedules and local IPC.

## Milestones and gates
1. Build the observation/action interfaces, macOS capture and guidance, local and API direct adapters, POINT CLI and MCP. Test without driving the live desktop.
2. Add host adapters, ordering, failover, ACT, approvals, stop and input ownership. Exercise with fake hosts and observations.
3. Read upstream GPUI guidance before UI work. Add the app, setup, provider controls and voice. Check UI state changes and build native code.
4. Add persistent execution, resume, schedules, triggers, inbox, remaining providers and optional inference. Test recovery and unattended safety.
5. Implement Windows backends under the same interfaces. Cross-check where the toolchain permits.
6. Package, document, measure and report. Keep signing and live user-account checks separate from tests.

Build, test and commit each gate. Record unavailable dependencies, permissions and hardware in BLOCKERS.md, and tradeoffs in DECISIONS.md. Final checks include workspace tests, strict Clippy and a manual acceptance checklist.

The user clarified that the product should be a UI. The early CLI is an integration harness. The default Cargo target and packaged entry point will be the GPUI app. All normal interactions must be reachable from the UI.
