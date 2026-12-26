# Antigravity in-turn subagents

Use `Subagent` for work within the current turn. Supply a prompt to start a
child in the current workspace. If the wait ends while the child is still
running, pass its `subagent_id` to wait again. Use `StopSubagent` to stop
one child. For work that should survive the turn, use [calls or delegated
sessions](agent-api.md).

Swarm uses its own coordinator to start isolated workers. It retains the
child session, turn and notice tables for those workers.
