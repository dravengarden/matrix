# Session page

## Static deployment

From the new workspace in the pinned shell, run `bun web/build.ts`. Publish
only `target/web/index.html`, `target/web/app.css` and `target/web/app.js` at
the root of the configured HTTPS origin. The build contains no deployment
address, user identity or credential. Set the HTML and assets to revalidate
on load. Do not expose the workspace, preview server or source files.

Serve the files through the TLS proxy. Forward `POST /v1/commands` and `POST /v1/account` on that
same origin to the authenticated service, preserving Origin and cookies.
Disable proxy retries and caching for commands. Use the configured sign-in
routes for authentication. The page does not supply an agent credential.
The static assets require only same-origin scripts, styles and connections.

Before sending, the page saves each session change, including its full text and
operation ID, in this origin's local storage. Use a private browser profile.
If storage cannot be written, the page keeps the input and refuses to send.
Reload and reconnect only read status and history. When the outcome remains unknown,
**Send again** repeats the exact request with its original ID. **Dismiss**
removes the saved copy after confirmation and cannot cancel work that
already reached the service. Stop and approvals remain available while
another change is unresolved. Clearing site data removes saved copies.

Account holds come from signed-in account status. Release
sends the hold ID and displayed reason once, then checks status on uncertainty.
End targets the worker attempt supplied by the service. An accepted request
does not prove the worker has exited.

## Provider sign-in

Open **Provider sign-in** in the session sidebar. The page reads the current
status first. Only **Start sign-in** begins a login. After a lost answer,
**Check status** uses the same request ID. Closing the dialog clears the
challenge locally. **Cancel sign-in** requests cancellation and waits for
the service to confirm it.

The verified address opens in a separate tab on a click. Copy buttons write
the address or code to the clipboard only on request. The page clears the
challenge locally when closed. Clear your clipboard after use.
For Antigravity, paste the code returned by Google into this dialog and
submit it once. The field clears immediately. Only a confirmed profile
completes sign-in. Codex continues to display a device code instead.
A newer login requires a new session to continue working. Earlier
conversations stay readable.

## Local fixture

This preview uses the generated service contract. Use only synthetic data.
From the new workspace in its Nix shell, start the in-memory fixture.

```sh
cargo run --locked -p service --features test-fixture -- --fake-person codex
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
and Needs attention. Changes from another fixture client appear on the next read.
Ctrl+Enter or Command+Enter sends a prompt. Enter inserts a line break.

The visible page reads the list and selected history every 1.5 seconds and
backs off on a history read failure. Queue and Needs attention filter that same
snapshot. Earlier scroll positions are preserved while reading. Unsent drafts
stay in the tab until reload. Check status looks up a service attempt.
This preview does not follow links to a previous service.

## Checks

Run from the new workspace with its pinned dependencies present.

```sh
node_modules/.bin/tsc -p web/tsconfig.json
node_modules/.bin/oxlint --type-aware --tsconfig web/tsconfig.json -c oxlint.json web/*.ts
bun web/build.ts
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
Drafts survive reload and sign-in in the same tab. Closing the tab clears
session storage. The session picker and saved operations use the owner scope
from account status. Earlier unscoped records are retained without a retry
button. The single-owner host returns the handover state as `owner`. Before
changing the configured person or serving several people on one origin,
provide a stable authenticated person key and bind writes to that identity.
Use separate private browser profiles until then.

## Page sign-in check

The host serves the browser sign-in route at `/auth/sign-in`. Keep it and
the callback and `POST /auth/sign-out` on the same origin. The session
cookie is private to the server. The page estimates the one-hour warning
from the last Sign in click, with a reminder when that time is unknown.
Locked tabs check for a completed sign-in on focus and every five seconds
while visible. A successful check reloads the page without sending changes.
Session titles use the first prompt when available. With no title in list
responses, the page reads one additional history per poll until it has
checked the listed sessions. The command API has no provider discovery
request yet. This page offers only the configured Codex provider. The
session ID starts with the required `n-` prefix and can be edited.

From the new workspace in the pinned shell, run the static browser fixture.
All requests are intercepted, including the simulated return from sign-in.

```sh
bun web/build.ts
bun test ./web/browser.test.ts
```
