# Side questions in DeepSeek releases

Matrix negotiates BTW through `agentCapabilities._meta["cowboy/sideQuestion"]`
on ACP v1. Keep the feature unavailable when the adapter omits that capability.

| Plugin | Adapter | Source builder that applies the delta |
| --- | --- | --- |
| claude-deepseek | claude-agent-acp 0.117.1 | plugins/claude-code/runtime/build.ts |
| codex-deepseek | codex-acp 2.15.0 | plugins/codex/runtime/build.ts |

Both DeepSeek plugins currently use `mode: "registry"` in the corresponding
`third_party/<adapter>/upstream.json`. Their `provider.json` dependencies bind
the unmodified npm tarballs by URL and integrity. The shared `lock.json`
selects a `node_npm` recipe for each adapter. `build.ts` installs
`packages/<adapter>/package-lock.json` and runs the package's launcher against
the registry distribution. This path never applies `cowboy-side-question`.
Changing the consumer declaration alone would leave those binaries unchanged.

For a source release, reuse the adapter preparation and build steps from the
listed builders, including `tools/third-party.ts prepare` and upstream tests.
Package the patched distribution with each variant's own launcher, CLI and
isolated home and environment. Keep the standard provider's mutable state out
of both variants. Switch the consumer mode to `source` with that build change,
bind the source series and builder to the release inputs, and issue new signed
plugin versions. Verify the packaged adapters negotiate the capability and
complete, cancel and discard a side conversation with each variant's backend.
