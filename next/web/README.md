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

## Generated contracts

The page uses the service's generated HTTP request and response decoders
and the shared generated Resume, CommandAnswer, PromptState and StartState.
A command refusal leaves the input available for correction. A successful
write needs a receipt matching both the operation and the session. An
uncertain change remains visible without automatic replay.

The HTTP fixture at c7a25101f1 still supports only prompt-specific Stop.
Queue offers Resume as a separate session command. The fixture rejects it
and the page shows the reason. The page never resubmits stopped text.
The fixture reports ready or unknown starts and waiting, kept or delivered
prompts. The page maps those to shared states, without inferring a pause
or a running turn. Further states need the service's generated HTTP schema
to carry them.

The fixture limits bodies to 8,192 characters and history to 32 entries.
Larger native transcripts need a paged service contract. This page shows the
complete text it receives. It does not persist drafts outside the tab.
