# Antigravity remote mode freeze

Owner decision, 2026-12-05.

Antigravity remote sessions (`antigravity:remote`, with the runtime on Studio)
keep Matrix background commands and subagents. Remote mode receives bug
and security fixes only. Keep Swarm and Workflows off and add no new
compensating capabilities.

Revisit this decision only when Antigravity ships native remote execution
comparable to Claude Mods or Codex exec-server. Once Antigravity native mode
ships, it becomes the permanent mode and inherits the native-first Service
defaults automatically. Native sessions must launch without an execution
binding to receive those defaults. If native Antigravity requires a binding,
extend `RunMode::of` in the Controller's capability policy to distinguish it.

[Service defaults](configuration.md#session-capability-defaults)
