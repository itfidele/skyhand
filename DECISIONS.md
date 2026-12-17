# Engineering decisions

- **UI first.** Ship the GPUI app as the entry point. The optional CLI shares the same runtime for automation and testing. The prior single executable and its scripts are preserved in the initial Git commit. Reusing them would allow input and disk capture outside the new policy.
- **Upstream conventions.** Reviewed GPUI main AGENTS.md and all five agent skills (test, benchmark, benchmark contributions, review, merge) before UI code. Use the released 0.3.0 platform crate, deterministic GPUI tests, background work and independent native overlay. No upstream changes.
- **Input targets.** Resolve IDs against freshly observed elements. Reject arbitrary model-supplied coordinates and shell commands because neither conveys the target needed for safety review.
- **Scope.** Start with the frontmost app. Filter capture by owner and protect private windows. Prefer reduced coverage to sending a desktop with unrelated windows to a model.
