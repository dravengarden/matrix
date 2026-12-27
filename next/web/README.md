# Session page

This preview uses the generated service contract. Use only synthetic data.
From the new workspace in its Nix shell, start the in-memory fixture.

```sh
cargo run --locked -p service -- --fake-person fixture
```

In a second shell, pass its printed port to the page server.

```sh
bun web/serve.ts PORT
```

Open the second address. The page has its own loopback origin and forwards
only same-origin JSON commands to the chosen local fixture. The fixture
assigns one synthetic person identity. The page supplies no credentials,
caller identity or plugin version. Stop both processes when finished.

Create a session with a first prompt. Send another while the first awaits
approval. Stop the queued item, check that the first is held, choose Resume in Queue,
answer the first request, then check History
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
including Resume, plus the shared CommandAnswer, PromptState and StartState.
A command refusal leaves the input available for correction. A successful
write needs a receipt matching both the operation and the session. An
uncertain change remains visible without automatic replay.

Stop holds the queue until a person chooses Resume. The stopped text
stays in history and is never resubmitted. The page shows held reasons,
distinguishes a sent turn ending without a reply from unsent work, and
displays the native reference beside a long reply extract. The fixture
uses synthetic approvals and replies. It cannot fetch a full transcript.

The fixture limits prompts to 8,192 characters and history to 32 entries.
Drafts stay in this tab only.
