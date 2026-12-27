# Session page

This preview uses the generated service contract. Use only synthetic data.
From the new workspace in its Nix shell, start the in-memory fixture.

```sh
cargo run --locked -p service -- --fake fixture
```

In a second shell, pass its printed port to the page server.

```sh
bun web/serve.ts PORT
```

Open the second address. The page has its own loopback origin and forwards
only same-origin JSON commands to the chosen local fixture. The fixture
assigns one synthetic agent identity. The page supplies no credentials,
caller identity or plugin version. Stop both processes when finished.

Create a session with a first prompt. Send another while the first awaits
approval. Stop the queued item, answer the first request, then check History
and Reasons. Changes from another fixture client appear on the next read.
Ctrl+Enter or Command+Enter sends a prompt. Enter inserts a line break.

The visible page reads the list and selected history every 1.5 seconds and
backs off on a history read failure. Queue and Reasons filter that same
snapshot. Earlier scroll positions are preserved while reading. Drafts and
unconfirmed changes stay in this tab's memory until reload. Changes are
never retried. Check status uses the current service's lookup command.
This preview does not follow links to a previous service.

## Checks

Run from the new workspace with its pinned dependencies present.

```sh
node_modules/.bin/tsc -p web/tsconfig.json
node_modules/.bin/oxlint --type-aware --tsconfig web/tsconfig.json -c oxlint.json web/*.ts
bun build web/app.ts --target browser --outfile target/page/app.js
bun test ./web
```

## Preview contract

The shared schema at 4f430ad949 supports prompt-specific Stop. A stopped
prompt stays in history with its text. Resume applies to a paused session
only and never sends the stopped text. The fixture cannot pause or resume yet.

Until the service generates these fields, `preview.ts` accepts the following
local extensions for synthetic tests. It still validates shared fields with
the generated decoders.

- A summary may include boolean `paused`. When true, Resume sends
  `{tag:"resume", session, operation}` and expects a matching acceptance.
- Starts may have tag `held`, `waiting`, `starting` or `refused` with a
  `reason`. Prompt progress may have tag `sending`, `running` or `ended`
  with a `reason`. A delivered empty reply also means ended without a reply.
- A definite command refusal leaves the input available for correction.
  An uncertain change remains visible without automatic replay.

The fixture limits bodies to 8,192 characters and history to 32 entries.
Larger native transcripts need a paged service contract. This page shows the
complete text it receives. It does not persist drafts outside the tab.
