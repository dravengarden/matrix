# Installed service

Build the service with the default features. Its wrapper supplies workerd,
Bash, setpriv and ssh-keygen. Keep the service behind the TLS endpoint,
preserve the original Host header and forward WebSocket upgrades. Use
`service --init FILE` once for a new installation. Start or restart with
`service --config FILE`. Neither command accepts defaults for missing paths.

FILE is a private JSON object with these required fields.

| Field | Value |
| --- | --- |
| listen | Loopback address and port for the private HTTP listener |
| public_name | Public HTTP authority without a scheme |
| service_id | Required Machine enrollment identity, `svc-` followed by 32 lowercase hexadecimal digits |
| backup | Absolute path to an existing, separate, private directory for ledger copies |
| ledger | Absolute directory for the ledger, absent on first initialization |
| witness | Absolute filename in a separate existing private directory |
| page | Absolute public directory containing index.html and either app.js and app.css or bundled JS and CSS under assets/. Resolved at startup. See [page replacement](../../install/README.md#replace-the-public-directory). |
| signin | Sign-in settings described below |
| scope | Native account scope for the join |
| machines | Object mapping Machine IDs to distinct lowercase SHA-256 hex digests of random single-use tokens |
| plugins | Array of approved directories, including the session actor and a Machine program manifest |

The optional `display_names` object holds what the page shows a person:
`machines` maps a Machine ID to a short name, `accounts` maps an account scope
to a label. Without an entry the page shows the ID or the scope. A name is one
line of at most 64 bytes, and a Machine name belongs to one Machine only.
Names are labels beside the IDs. Requests, replies, records and the ledger
keep the IDs. A service from before this setting refuses to start
with it, so remove it before a rollback to such a version.

```json
"display_names": {
  "machines": { "host-one": "studio" },
  "accounts": { "codex-one": "Personal" }
}
```

The operator also classifies each approved provider version in the
top-level `provider_kinds` object. This example shows the relevant fields
of `service.json` with illustrative digests.

```json
{
  "plugins": [
    {
      "directory": "/opt/service/session",
      "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "replay": "/opt/service/session.jsonl",
      "effects": {
        "start_worker": "lookup",
        "write_prompt": "lookup",
        "stop": "never_repeat",
        "answer_permission": "never_repeat",
        "notify": "never_repeat"
      }
    },
    {
      "directory": "/opt/service/provider",
      "digest": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    }
  ],
  "provider_kinds": {
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb": "codex",
    "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc": "antigravity"
  }
}
```

Use the exact lowercase directory digest. Keep entries for versions pinned
by existing sessions, such as the retained Antigravity version above.
Only `codex` and `antigravity` are valid. Any other value, including
`claude`, prevents startup. An absent map grants no provider access.
An unlisted digest blocks create, start, prompt, Resume and approval.
History stays readable.

The service requests a local ledger copy at startup, hourly and on
SIGUSR1. It skips blocked ledgers. Health reports local completion only.
Arrange retention separately.

Each plugin entry requires `directory` (absolute) and `digest` (approved
Pack directory digest). For actors supply `replay`, the absolute path
to alternating compact input and answer JSON lines. Stage the session
bundle and each provider's manifest as separate Pack directories. Machine
program files stay with the Machine installer. Supply `effects` as a map
of granted kinds to contract classes and `targets` as an array of allowed
actors. Both grants default to empty.

Deliver the token separately to the intended Machine. Its one-time
`POST /api/machine/enroll` pins its SSH and encryption public keys.
Keep both the adjacent `.machines` registry and the permanent `.spent`
directory with the witness across restarts and restores. Removing an
identity never releases its token. If enrollment stops after reserving
the token but before saving the identity, supply a fresh token. Missing
enrollment state requires operator recovery. Every connection
to `/api/machine/connect` must prove its own fresh challenge. The same
Machine may replace its connection without waiting for a dead socket.

Through the edge `GET /healthz` answers only `{"blocked":false}` and its status.
On the loopback address of the service it reports the ledger review block, last completed local
backup in Unix milliseconds (null before the first) and the time each
Machine was first observed away since startup (null while online).
A blocked ledger returns 503. Request bodies have 30 seconds to arrive.
Set the proxy's idle timeout below the 75-second header deadline.
A Machine has ten seconds to prove its identity in one text frame of
at most 65,535 bytes. Its clock may be ten seconds ahead. Larger frames
receive WebSocket close code 1009. SIGTERM stops admission,
closes links and allows ten seconds for draining, then up to two seconds
for remaining blocking work.

The `signin` object requires `public_origin`, `owner`, `session_seconds` and
an absolute private `state_dir`. Set `signin.protocol` to `v4` (the default
when absent) or `v1`. Both registrations can be staged. Only the selected
one is loaded. Sessions remain bound to their original issuer and owner.
The security inventory shows only sessions of the active issuer. Signing out
of all browsers also ends this owner's sessions under the other protocol
at the same Cardea origin, even if the service later switches back.

- v4 requires `issuer` in the form `https://name/oauth2/v4`, `client_id`,
  `account_epoch`, `key_generation`, `capability_generation` and the absolute
  `client_secret_file` path of the matching key export. Update the three
  counters when the registration changes.
- v1 requires `v1_profile` with `issuer` set to `https://cardea.stormbird.xyz/oidc/v1`,
  `principal_id`, Cardea's `kid`, `callback_uri` (primary public origin plus
  `/auth/callback`) and `subject` equal to `owner`. Set `v1_seed_file` to the
  absolute path of the matching 32-byte Ed25519 seed in unpadded base64url.
  Switch after rotation approval. Returning to v4 requires a fresh hybrid
  key, approval and updated counters.

The public origin is `https://` followed by `public_name`. The owner is
the permitted issuer subject. The static page opens `/auth/sign-in`,
the issuer returns to `/auth/callback` and the browser signs out with
`POST /auth/sign-out` from the same origin.

The optional top-level `additional_origins` array defaults to empty. Supply
distinct canonical HTTPS origins without a trailing slash. Register each
origin plus `/auth/callback` on the same v4 client. V1 sign-in uses only the
primary origin. Forward Host and Origin unchanged. Each browser signs in
and out on the address it used to enter.
All addresses share the same sign-in rate limit and configured lifetime.
`GET /v1/me` returns `person` and the fixed Unix expiry `expires_ms` in
milliseconds. It returns 401 without a valid browser session, including
for bearer credentials. Do not cache the answer.

Health is public. Commands require a signed-in browser or a bearer
credential. Only a person may resume or approve. When a worker reports its own
crash but its process stays, the person's Resume ends it with its proof first and
then starts the session. Prompts that never left wait and then go once, in order.
The row says `again`: `offered`, `held` until the account is released, or `going`.
A release starts nothing. It only lets another session take the place of such a
worker. Trash ends it too. Run these local commands as
the service user. Capture issue output directly into a private file.
Issuing again replaces the previous credential.

```
service credentials FILE issue host NAME
service credentials FILE revoke host NAME
service credentials FILE issue session NAME
service credentials FILE revoke session NAME
```

Host identities have the reserved prefix `host:`. Session names cannot
start with it. Both map to agent callers. Data streams check access
before each chunk and every second while idle. User WebSocket handlers
must keep the request's Access extension through the upgrade and close
on revocation. Machine connections independently recheck their enrolled
identity every second.

## Uploads and long prompts

The optional top-level `uploads` flag defaults to false. When enabled, a
signed-in person may submit up to 256 KiB of UTF-8 prompt text, including
the first prompt. For attachments use a prompt command after creation.

1. PUT the raw bytes to `/v1/uploads/{digest}` with their media type.
   The address is the lowercase SHA-256 of the bytes. GET at that address
   returns the bytes to a signed-in person.
2. Check the returned digest, byte count and media type. A lost answer
   permits another identical PUT. A different media type at the same
   address conflicts.
3. Include every verified part in the prompt's `content` array. Each has
   `type` (`image` or `file`), `digest` and `name`. The limit is eight
   parts. New larger prompts must fit 16 MiB in encoded attachment blocks
   (including base64 and JSON escaping). Existing messages of up to 8 MiB
   raw retain the earlier 24 MiB encoded bound. Deploy the compatible
   reader before enabling large writes. Image types are PNG, JPEG, WebP and GIF.
4. After an uncertain prompt write, look up the same session and operation.
   Never resubmit without the attachments.

The ledger retains uploads, including unused ones, and the original
prompt body. Allow space for them in backups. Resolve queued and uncertain
uploads and long prompts before disabling this option. Earlier releases
cannot interpret their body references or attached Machine receipts.

## Editing a prompt queue

Only a signed-in person can edit queued prompts. Each history page lists
items in receipt order. Use `queue.prompts` for the complete editable order
across pages. If that field is absent, disable editing.

Send `withdraw`, `replace` or `reorder` to `POST /v1/commands` with the
session and a new operation ID. Withdraw and replace identify the original
`prompt` ID. Replace supplies `text` and keeps the prompt in place.
Withdraw retains its last text as `kept`. Reorder supplies the entire
observed order in `expected` and a permutation in `prompts`. Refresh the
queue after a conflict. If the response was lost, look up the edit's
operation ID before acting.

Once dispatch commits a write effect, the prompt leaves the editable
queue even if the Machine has yet to acknowledge it. Before returning
to a release without queue editing, finish or withdraw pending replacements
and resolve outstanding writes. Earlier releases read the original text.

The optional top-level `queue_control` flag defaults to false and is
reported by `GET /v1/projects`. It adds three commands of a signed-in
person. `send_now` puts one prompt before the others. A ready worker
gets it at once, a running turn is never cut, and a cold session starts its
worker for it. `clear` takes the observed order in `expected` and keeps every
text as `kept`. `pause` with `paused` true holds the queue after the running
turn, false lets it go on, and so does `resume`. A paused session has
`paused` in its summary. New prompts wait too, call notices stay owed and a
question of the running turn can still be answered. A prompt sent now goes in
spite of the pause. When it leaves others behind which a stop had held, these
stay paused. `--check-call-rollback` names paused sessions, because an
earlier release would send what waits in them.

The optional top-level `send_first` flag defaults to false. A person's
`prompt` with `front` true then goes before the waiting ones. It cuts no turn
and passes no pause.

The optional top-level `drafts` flag defaults to false. A person can then keep
up to 100 texts with a session: `save_draft` stores a new one, or replaces the
one named with its revision. `drop_draft` deletes one. A `withdraw` with
`to_draft` moves a waiting prompt to the drafts, and a `prompt` that names a
draft takes it away, each in the write of its own receipt. A revision another
device already changed is refused. `drafts` lists them, for persons only. An
earlier release leaves the table alone and shows a moved prompt as kept.

The optional top-level `clear_conversation` flag defaults to false. A person
can then use `clear_conversation` on an idle Codex session whose worker may
hibernate. Codex has no command for this. The worker ends as in hibernation
and the next prompt starts a new conversation in the same workspace. From the
receipt on nothing reaches the old worker, and prompts sent meanwhile wait.
The transcript gets one marker, and pages show nothing from before it. The
older rows stay in the ledger. `--check-call-rollback` names a session until
the old worker has ended, because an earlier release would continue its
conversation.

The optional top-level `cache_renewal` flag defaults to false. A Provider keeps
the prompt of a conversation in its cache for a limited time. When a long
conversation rested longer than that, its next prompt would pay for all of it
again, so it goes on in a fresh conversation in the same session instead.

- It applies when a person writes, or when a report arrives that a call or a
  watched session ended. The context holds `min_context_tokens` or
  more (80,000) and the agent did nothing for `idle_minutes` of its Provider
  (Codex 240, Antigravity 60). A worker that is still there ends first, as in
  hibernation. One that ended cleanly by itself is followed by a fresh
  conversation too. After a crash or an unfinished turn the old one goes on.
- It does not apply to slash commands, reminders, prompts of agents,
  automations, sessions that are calls of another one, or a native fork. It
  waits for running turns, background work, open calls, watches and side
  questions. Without a usage figure since the last compaction nothing changes.
- The first prompt carries a short digest: the first request, the last ones
  with what was added to their turns, the last reply, and how to read the earlier history with the session tools.
  It is repeated until the agent says something. Pages show what the person
  wrote, and one line where the fresh conversation began. Nothing is removed.
- The marker, the digest and the forgotten conversation are one write with the
  start of the worker. A stop of the service at any point leaves the old
  conversation or the new one. A fault while this is prepared never
  fails the prompt: it goes to the old conversation, and the outcome is
  `record_failed`.
- A person switches it with `PUT /v1/settings/cache` for all sessions, and with
  `PUT /v1/cache/choice` for one (`enabled` null follows the settings).
  `POST /v1/cache` shows how long a session rested, what its next prompt will
  do and what its turns read from the cache.
- `service_cache_decisions` keeps the outcome of every start after a rest of
  five minutes or more, and of every fault, as counts and times.
- `service_cache_facts` and `service_cache_turns` keep what the rule and the
  page need of a conversation. They follow the transcript in short reads of at
  most 256 frames. After the flag goes on, every conversation is read in once
  in the background. Until then it is not renewed (`not_read`) and its totals
  are incomplete.

Release note: **once the flag is on, the only way back is the release that had
it off.** Release the service with the flag off first, and turn it on in a
later release. The first start with the flag on writes rows at once, and the
return check of any earlier release refuses them. `service.py` does not run
that check by itself, so this rule is kept by hand. Turning the flag off later
stops further renewals and keeps the renewed sessions as they are.

The optional top-level `context` and `compact` flags default to false and only
offer functions of the page. `context` shows the last figures a worker
reported. After a compaction they are marked as old until its next report.
`compact` sends the worker's own `/compact` as an ordinary prompt and needs
`slash_commands`.

## Access modes

The optional top-level `access_modes` flag defaults to false. When enabled,
each Codex account in `GET /v1/projects` lists the modes of its worker from
narrow to wide, with the default marked. A person can name one as `mode` in
`create`, or later with `set_option` and the option `mode`. The summary's
`mode` is the one the next turn runs with.

The worker starts in its widest mode. A stored choice is therefore set again
on every new worker, and a prompt waits until that worker reports exactly
this mode. This holds after the flag is switched off as well. A running turn
keeps the mode it started with and takes no additions after a change.

A report names a value, not the change it belongs to. The worker handles
changes in order, so a report confirms a choice only after the changes sent
before it were answered, or when nothing sent earlier can report that value.
A change that stays without an answer keeps the prompt; another value, or End
and Resume, frees it. Model and effort follow the same rule.

An agent cannot choose a mode. A session it creates or prompts runs with no
more than the narrower of its own chosen and running mode. A provider without
modes is refused in that case.

An earlier release ignores the choice and runs with the widest mode.
`--check-call-rollback` names each session with a narrower one.

## Session info

The optional top-level `session_info` flag defaults to false and is reported as
`info` by `GET /v1/projects`. A person's `info` reads the Machine, the account,
the project folder and the worktree of a session. It changes nothing. A session
without a project names no folder.

## Hibernation by hand

The optional top-level `hibernate` flag defaults to false and is reported by
`GET /v1/projects`. A person's `hibernate` marks the running worker of an idle
session. The dispatcher ends it with the control of automatic hibernation, and
the next prompt starts it again on the same conversation. The refusals are those
of Trash. A waiting prompt and a worker that the service may not start again by
itself are refused too. Any later command of the session removes the mark, so
an old wish never ends a worker that works again. An earlier release ignores
the mark.

## Muting and notification choices

The optional top-level `mute` flag defaults to false and is reported by
`GET /v1/projects`. A person's `mute` with `muted` true or false belongs to the
session, so it holds for every device. No push notification leaves a muted
session, and nothing about that time follows when it is unmuted. `muted` in the
summary goes only to a caller that names it in `matrix-reads`. An earlier
release ignores the mark and notifies again.

With the optional top-level `notification_choices` flag, `POST /v1/push` also
takes `choose` and `chosen` for one subscribed browser. Its three kinds are what
needs a person, failures, and finished turns. A browser that never chose gets
all of them, as before.

## Folders and the order of the list

The optional top-level `folders` flag defaults to false and is reported by
`GET /v1/projects`. Without it `/v1/folders` does not exist. `GET` returns the
folders, which session is in which, and the order of sessions and rows, with the
number of the last change. `POST` takes one change with an operation ID: create,
rename, move, sort, bind to a project, file sessions, remove, and both orders.
Only the signed-in person may read or change them, never an agent.

There is one arrangement for all devices. The change and its receipt are one
write, so the same operation changes nothing again and answers what is true now.
Removing a folder deletes no session: what was directly inside goes to the top
level. After a change every open watch gets a line without a session, as a sign
to read again.

An earlier release ignores the tables and shows all sessions at the top. They
return with this release. They do not block the rollback check.

## Forking a session

The optional top-level `fork` flag defaults to false and is reported by
`GET /v1/projects`. A person's `fork` creates a session that continues the
conversation of its source, up to the answer in `message` or whole. Its worktree
begins as a copy of the source's, with uncommitted changes. Its first worker
copies the thread and then waits: a fork never starts a turn.

The new session keeps the account, Machine, project, model options and folder of
its source, and an access mode that is not wider. Only a person can fork, only a
Codex session with its own worktree, and never one made by an agent call or in
Trash. `message` has to be the last answer of a finished turn. Without it the
source must be idle with an empty queue.

The session, the copied settings and what the worker has to copy are one write,
so the same operation always names the same session. If the first start was not
confirmed, the usual evidence of its worker decides, and nothing is copied twice.
`forked` in the summary names the source and the first position of its
transcript that the copy does not have. It goes only to a caller that names it
in `matrix-reads`.

An earlier release cannot copy a thread. `--check-call-rollback` names each fork
whose first worker has not started and ended yet.

## Renaming

The optional top-level `rename` flag defaults to false and is reported by
`GET /v1/projects`. A person's `rename` stores a title of one trimmed line of
at most 160 characters. The receipt and the title are one write, so the same
operation changes it once. The first prompt names only a session without a
title. An earlier release shows the stored title.

## Trash

The optional top-level `trash` flag defaults to false and is reported by
`GET /v1/projects`. A person's `trash` marks a session and `restore` removes
the mark. The receipt and the mark are one write. `trashed_ms` in the summary
separates the two lists. Nothing deletes a conversation or a worktree.

A running turn, a start on its way, an open question, background work and a
worker that needs a decision refuse the command with their reason. The
dispatcher then ends the idle worker with the control of automatic
hibernation, which frees its place and survives a crash at every step. While
the mark exists, no start, prompt, addition, call or notice leaves the session,
and prompts wait in their order.

Restoring sends nothing by itself. A start that never went out continues. After
a stop, the next prompt of a person goes behind the waiting ones and starts the
worker on the same conversation. An earlier release ignores the mark.
`--check-call-rollback` names each session that it would continue.

## File names

The optional top-level `file_search` list names the Machines which run the file
search program (see `install/README.md`). The summary then has `files` for each
session with a prepared checkout on such a Machine. `POST /v1/files` takes the
session and up to 256 characters, and answers with at most 20 paths relative to
that checkout. Only the person of the session may ask. The checkout comes from
the ledger and never from the request.

An earlier page refuses a row with a field it does not know. So `files` is
given only to a caller which names it in the `matrix-reads` header (comma
separated names), and a page still open from before an update keeps working.

Ignored and hidden files stay out and links are not followed. A Machine holds
at most four searches, two of one session and ten in a second. An absent,
silent or refusing Machine gives a reason after at most four seconds, and a
search never waits before a prompt. Nothing is stored, so an earlier release
only needs a configuration without the list.

## Files of a checkout

The optional top-level `file_view` list names the Machines whose program also
shows files. The summary then has `tree` under the same rules as `files`,
and `folder` when the project is only a part of its repository. The page needs
it to open a file an answer names by its place on the Machine.
`POST /v1/tree` takes a session and a directory (empty for the first one) and
answers with up to 500 names. `POST /v1/file` takes a file, and for a later
piece the `offset` and `revision` of the last answer. It gives up to 256 KiB:
text, or base64 when `media` names a PNG, JPEG, GIF or WebP image. Text ends at
2 MiB and an image at 4 MiB. Another content since the first piece is refused.

The rules are those of the search. In addition no link is followed at any
place of a path, a file with a second name is refused, and one named like a
secret (keys, `.pem`, `credentials.json` and the like) stays closed. A Machine
holds four such questions, two of one session and twenty in a second, apart
from the searches, and has nine seconds. The answer is JSON for the page and
never a document. Its content is neither stored nor logged.

## Changes of a checkout

The optional top-level `change_view` list names the Machines whose program also
shows changes. The summary then has `changes`. `POST /v1/changes` lists up to
500 changed files against the last commit, or against the start of the session
with `base`. The start is the commit the Machine recorded when it made the
checkout, or else the first one in the log of the checkout. `base` in the
answer says whether there is one. `POST /v1/diff` gives the diff of one listed
file, up to 256 KiB. The rules, limits and persons are those of the files
above. Changed files which the search hides are only counted in `hidden`.

The program needs `git` in its path. It runs under a private directory with an
empty configuration, so hooks, filters, text conversion, external diffs,
monitors and transports a repository names never start. It writes nothing, not
even a refreshed index, reads only the repository that knows the checkout, and
ends after six seconds. A checkout with a split index cannot be shown.

## Calls beside a session

The optional top-level `call_view` flag defaults to false. With it a summary
has `calls`, and the page shows the calls of the session beside it. It reads
them from the list: every call is a session with `parent` and `call`, so no
other question is asked, and the last reply comes from the history of that
session. Stopping one and clearing the list are not offered to a person.
Subagents inside a worker are not reported to the service.

## Commands of the worker

The optional top-level `slash_commands` flag defaults to false. With it the
summary of a Codex session has `commands`, the transcript position of the
newest command list its worker has named, and zero before the first one. Like
`files` it is given only to a caller which names it in `matrix-reads`. The page
reads that one frame and offers the commands. A chosen one is an ordinary
prompt.

A prompt, first text, replacement or addition that starts with `/logout` or
`/mcp` is refused for a Codex session, also without the flag and also from an
agent, since the worker would sign out or could start a sign-in. An earlier
release ignores the mark of these frames, and a later start marks those which
it has written.

## Account placement

The required top-level `service_id` fixes the enrollment identity independently
of the HTTP name. Use `svc-` followed by 32 lowercase hexadecimal digits. Keep it, the
original `scope` and all Machine IDs stable. Each Machine authenticates once
and shares its line among the accounts assigned to it. Losing that line makes
only that Machine unavailable.

The original `account` object belongs to `scope`. Add more placements in
`accounts`, an object keyed by distinct scope names. In this configuration
use 1–48 letters, digits, underscores or dashes for each scope. Each account
has a unique named UUID and one Machine. An installation without placements
can enroll Machines and keep work on hold. The following fields apply to
each placement.

| Field | Value |
| --- | --- |
| policy | Complete account-authority Policy, including explicit `places` and `own_login_allowed` |
| plugin | Provider's additional policy restrictions (Extra) |
| place | One effective place with `machine`, `exit` and `network`. Its Machine must appear in `machines`. |
| admitted | Explicit host admission decision, reapplied after a verified login |
| provider_directory | Absolute directory of the native package wrapper (manifest.json, program.json, release.json) |
| provider_policy | Absolute path to the independent provider-plugins grant for that wrapper |
| auth_contract_fingerprint | Expected native authentication contract from the installed release |
| provider, provider_account_id, provider_version | `codex` or `antigravity`, named lowercase account UUID and installed manifest version |
| provider_generation_digest, generation, cwd | Machine provider digest, worker build and absolute working directory on that Machine |
| one_sign_in | Optional. Scope of the account whose sign-in this entry shares, see below |

When one scope serves a provider, use `/v1/commands` as before. With
multiple scopes serving the same provider, create via
`/accounts/SCOPE/v1/commands`. An ambiguous create is refused even if only
one account is usable. The create transaction records the scope. Later
requests follow that binding. Removing the placement leaves history readable
and prevents dispatch. Reassigning its UUID, Machine or provider closes
that placement. Existing single-account sessions retain the original scope.

**One sign-in for several Machines (Codex).** Set `account_vault` to an absolute
private directory on the service host and give the entries of all places of the
account the same `one_sign_in`, the scope of the entry people see. These entries
share the account UUID, version, digest, contract and policy. The policy names
every place. The service then keeps the credential encrypted, seals it for each
Machine and is the only writer. A Machine reports a renewed credential with the
generation it started from, and an older one is refused. A Machine that is away
gets the current one when it returns. A refused session stops alone, and the
account stays signed in. Without `one_sign_in` nothing changes. A new scope is
needed for a Machine that served another account before. Never back up the
vault's `providers/*.json` together with its `vault.key` files.

A person signs the account out on its card. The vault forgets the credential at
once, and every Machine that may have a copy gets the wipe until it confirmed
it. The card names those that did not. This also reaches a Machine whose place
was removed, as long as it stays under `machines`: sign out, wait for the
confirmation, and only then remove the Machine or `one_sign_in`. A native
sign-in from before stays in its profile on its own Machine, unused. A stolen
Machine must also be ended at the provider.

On the installed host the directory is `/var/lib/matrix-next/vault`. The unit of
the service creates it, and the upload unit cannot see it.

Before switching back to the first version, finish or cancel every open login
while the multi-account service is still running.

The original administrative route and socket are `/v1/account` and
`account.sock`. Additional scopes use `/v1/account/SCOPE` and
`account-SCOPE.sock`. Select the corresponding local socket with
`service account FILE --scope SCOPE ACTION`.

Configuration never performs a handover or sign-in. The authority must
already own the account and recognize the login. The host uses its own
clock for deadlines and recovery. It binds the launch before the start
and accepts the first worker epoch only from a matching launch snapshot.
A Ready event proves the start. A socket write alone leaves it unknown.
The WebSocket story in `test-join.sh` kills the process after a prompt
write and replays the worker's evidence through a new connection.

# Session HTTP fixture

Run these commands from the isolated workspace. The first prints a loopback
address with an ephemeral port. Use that address as `$endpoint` in another
terminal. All identifiers and choices in this example are fixture data.

```sh
cargo run -p service --features test-fixture -- --fake-person fixture
```

```sh
cargo run -p cli -- --endpoint "$endpoint" create c s fixture
cargo run -p cli -- --endpoint "$endpoint" lookup s c
cargo run -p cli -- --endpoint "$endpoint" prompt p s 'First question'
cargo run -p cli -- --endpoint "$endpoint" prompt q s 'Second question'
cargo run -p cli -- --endpoint "$endpoint" list
cargo run -p cli -- --endpoint "$endpoint" history s
cargo run -p cli -- --endpoint "$endpoint" stop b s q
cargo run -p cli -- --endpoint "$endpoint" reasons s
cargo run -p cli -- --endpoint "$endpoint" resume r s
cargo run -p cli -- --endpoint "$endpoint" wait s p --seconds 10
```

Every command uses `POST /v1/commands` with a JSON body. See
[contract.tsp](contract.tsp) for the tagged requests and replies. Regenerate
both languages from next/ with `just bindings` and verify with
`just bindings --check`. The CLI prints one JSON reply
and exits unsuccessfully on refusal. A transport failure during a change
leaves its outcome unknown. Inspect the session before acting. The CLI refuses
redirects. The CLI and page repeat a prompt only when HTTP 409 explicitly
confirms that a busy or changed session prevented acceptance. They use the
same operation ID and text for at most two retries, after 50 and 150 ms.

Choose a fresh operation ID for each change. Exact repeats reuse the original
operation. A repeated create reports the current start state. Reusing an accepted ID with different input fails. Create can take
an optional first text. Its operation ID then identifies that prompt too.
An accepted receipt acknowledges intake only.

History contains one entry per accepted prompt with its full text. The
fixture asks one question at a time. Read the request ID, options, epoch and
sequence from the waiting entry. Approve takes those values in that order,
with one selected option. A form also takes `answer`, one JSON object of at
most 8,192 characters, together with the option `accept`. The ledger keeps it
like a prompt, the worker receives `accept:` and the object. A form with a
field the agent marked as secret is refused. Stop names a prompt. A stopped or denied item stays
in history with its reason. Reasons omits delivered items. By default Stop holds the
remaining queue, including later prompts, until a person resumes it. The
page's Stop button sends `turn_only: true` for the displayed prompt. Only
a signed-in person can request this. Normal draining continues after the
matching turn ends. A cancel acknowledgement alone cannot start the next
prompt. An existing pause or earlier full Stop still holds the queue.
For a queue left waiting by an older page, Resume drain sends Resume.
Resume never sends the stopped item again. A held item needs attention. Running
and ended items have already been sent. A bad row stays visible as held while
other rows remain readable. Replies longer than 8,192 characters carry a
bounded extract and a reference to the original in the native transcript.
The HTTP view does not serve the full transcript.

For an unknown outcome, use `lookup SESSION ATTEMPT`. Use the attempt ID
in the response. It can differ from the create operation. Lookup checks
session membership without creating or sending anything. Only configured
test fixtures simulate finding confirmation. A disconnected HTTP client
does not cancel a command already handed to the backend.

`wait SESSION PROMPT` polls history and writes JSON. Exit 0 indicates an
answer, 1 a read error or refusal, 2 a stopped, unsent or ended item, and
3 an unresolved outcome, hold or timeout. The default timeout is 300 seconds.

Rust keeps accepted text and reads start and write outcomes from its own
attempt records. Tests can simulate a failed, timed out, limited or unreadable
Pack. History remains available, and pending work without a known start
outcome stays unknown. Other pending work shows the availability reason.

The fixture stores at most 64 sessions and 32 prompts per session. It refuses
new work at capacity and keeps existing records available. It forgets all
data on exit. Use synthetic data only. The fixture simulates sign-in and performs no real execution. Integration replaces `fake::Fake` behind `http::Backend`. The
service must then verify sign-in and rights, resolve provider configuration,
and project committed attempts independently of plugin availability.

## Caller identity

Trusted sign-in middleware must install a request-local `http::Caller` after
verifying the signed-in person or the exact calling agent session. Without
a valid identity the router returns HTTP 401. The backend receives that
identity separately from the command. The target session, prompt text and
caller headers cannot supply it. The CLI has no identity switch.

The loopback fixture assigns one synthetic identity to its listener.
Use `--fake` for an agent or `--fake-person` to exercise approvals and Resume.
Anyone reaching that listener shares the fake identity. Use synthetic data only.
A person can inspect all sessions and approve or resume them. Other changes
require the creator. Agents see only their own sessions and cannot approve or
resume. Receipts bind the caller to the exact operation and request.

At integration, map a verified person acting directly to `By::Person` and
an agent to `By::Program`. Keep the agent session with the accepted operation
for authorization and attribution. A replay must never acquire a different
caller's authority. Real sign-in and account checks remain outside the fake.

## Plugin boundary

Create names a provider. Only the host chooses a version. The CLI and HTTP
API accept no plugin path, version or rights. The initial fixture and
replacements use the same registry. Tests use immutable `Fixture` values
in place of handles to admitted, digest-named directories. Loading, contract
checks and rights grants belong to the Pack host.

A turn starts when its prompt becomes first in line. It keeps that version
through approval and uncertain write lookup. Queued text takes the current
version when its turn begins. A lost start also keeps its original version.
Removing a plugin leaves history readable and blocks its pending actions.
A different version cannot resume the pinned turn. Restoring the original
version allows the person to continue. Other providers remain available.

## Joined fixture

From `next/` in the pinned shell with the Wasm target available, run
`bash crates/service/test-join.sh`. This stages the session Pack and its
compiled core in a temporary directory. The test sends requests through
the HTTP router with a fixture identity. It uses the SQLite journal,
Pack host, account authority, transcript and Machine link. The tests
use a scripted Machine with both individual steps and continuous dispatch.
The standalone `--fake` server still uses memory.

Build one `MachineJournal` with the same `Joined`, route and account
authority as the dispatcher. Keep the `Link` across socket replacements.
Run `service.dispatch_until(&link, stop_receiver)` once per account, with
a Tokio watch channel initially set to false. Signal true and await the
loop to shut down. The default clock is service Unix time in milliseconds.
For a controlled clock install `with_clock` before cloning the service.

On reconnect, authenticate the peer, feed inventory and call
`service.wake_dispatch()`. Bind each session to its authenticated worker.
Commits, worker events and outcomes wake the loop. It processes due
inputs and pending streams before scanning unclaimed effects. A one-second
fallback covers timers and admission changes. Only the link claims a write.
The test `line::continuous_dispatch_after_reconnect` disconnects after the
first prompt write, reopens SQLite, replays worker evidence, then sends
a second prompt and checks the Machine command list.

The story queues another prompt before claiming the first prompt's write,
answers a permission request and stops the turn. On reopening the journal,
the service can finish reading the known worker stream without a connection.
A held input shows its reason in history. An absent command answer cannot
create an accepted item.

For the crash checks, set `SESSION_FIXTURE` to the staged session directory
and run `python3 crates/service/test-kills.py` before removing that directory.
It instruments a disposable workspace, kills the process after each journal
commit in turn, and checks visibility and request replay on reopen. This
does not establish the worker's call history across a reconnect.

The CLI command `wait SESSION PROMPT --seconds N` only reads history.
It prints the item as JSON and exits with 0 for delivered, 2 for ended or
kept, and 3 for a hold, uncertainty, unavailability or timeout. Errors
exit with 1. Waiting never resubmits the prompt.

### Account admission and provider errors

The host must load the account policy and plugin limits for the selected
provider and pass an explicit private placement to `join::account_policy`.
Both `places` and `own_login_allowed` are required. Install the admission
callback only after opening the authority with the resulting policy.
The join defaults to held and rechecks the gate before claiming a start.
The Machine writer still makes the final authority check.

The Machine journal calls `join::account_refusal` from its refusal hook. This join reports a failure once at the error ending of the
current turn. The binding supplies the provider. The [shared classifier](../provider-signals/README.md)
lists local errors, including bad requests, tool and sandbox failures,
and Codex context exhaustion. Display text and arbitrary update fields
cannot set account policy. An unknown error ending reaches the authority
as `unknown_refusal`. A suspension or policy violation holds new work across
restarts. Stop, denial and eligible worker End requests remain available.
A hold alone does not prove that any worker has exited.

## Operating the account

A signed-in person can POST JSON to `/v1/account` using the generated
`account/contract.tsp` types. Send `{"tag":"status"}` alongside session history
to see current holds, even if the session started successfully. To release
a releasable hold send `{"tag":"release","id":"1","reason":"..."}` with the
exact ID and reason shown. Refresh status after a conflict or lost response.
A login hold requires a newer confirmed login.

The local operator can use the same live authority through its private
socket under the sign-in state directory. As the service user, run
`service account FILE` or `cli account SOCKET` followed by one of

```
status
open NUMBER APPROVAL
adopt UUID GENERATION REQUEST_ID
login OPERATION
login-status [REQUEST_ID]
login-cancel REQUEST_ID
login-code REQUEST_ID
release ID REASON
handover NUMBER STEP_JSON
brake-seen
```

Use `open` only for an approved first independent login. Both the catalog and
the package grant must allow `start_worker` and `login`. The Machine must
report the exact active release. Codex uses `chatgpt-subscription`.
Antigravity uses `google-subscription` with a fresh Machine floor observation.
Only the signed-in person who started that request can submit the Google
code through the page. The local socket cannot operate this login.
The challenge expires on disconnect, cancellation or timeout. The service
consumes it before sending the code once with the original request ID.
A code acknowledgement leaves login pending until verified profile evidence
arrives. After a lost response use **Check status**.
Receipt adoption remains separate. Live use requires network policy and handover approvals.
After an approved handover, a person can adopt a named login already on
its Machine. Send `{"tag":"adopt","account_id":"UUID","generation":7,"request_id":"ORIGINAL_ID"}`
with the original values. This queries the native receipt only. A missing,
unrelated or mismatched receipt leaves admission closed. The same requester
can check again with `login-status`. Reconnect also queries the receipt.
To correct an unconfirmed adoption, the original requester can use
`login-cancel REQUEST_ID` even while the Machine is offline. This discards
only the local adoption request. The original ID and correct generation can
then be used again. The service never reads a credential file or starts a
login to recover an adoption. Antigravity uses receipt adoption with `google-subscription`.
Its live use also requires the separate network policy and handover approvals.

An account that moves from another service opens only with the import of
exactly its own record. `recorded` and `enabled` are refused without it, and
`adopt` accepts only the imported login. The package of that login must stay
installed on the Machine beside the present one. `given_back` is refused
while the account is admitted, its Machine is connected, a worker has no
recorded end or an outcome is unknown. That includes each imported item
with an unknown outcome. It is listed with the restrictions of the account
as `earlier-…`, and only the signed-in person settles it with **Release**.
Nothing is sent again.

**Before signing in again**, old Codex conversations remain readable but
cannot resume with a changed login. Start a new session after changing it.

Send `{"tag":"begin_login","operation":"ID"}` once with a fresh opaque ID
(alphanumeric first character, letters, digits, dash and underscore, at most
128 characters, excluding the reserved `control-` prefix). The ID is also
the request ID. Reusing it reads the same receipt. Use
`{"tag":"login_status"}` for the latest request or supply `request_id`.
The same requester can see the temporary device challenge. Keep this
output private. After a lost line the service queries the Machine for
the receipt. An absent profile remains unconfirmed. To cancel, send
`{"tag":"cancel_login","request_id":"ID"}` and check the resulting state.
Only a confirmed cancellation or failure permits retry of an unfinished
login with a fresh ID. Codex never takes a code back. The reserved
`login-code` command reads stdin and is refused for Codex.

For a transfer,
supply the authority step as one JSON string and keep the same number
through all steps. Bearer credentials have no account access. Releasing a
hold does not request a restart. A session created during the hold keeps
its initial start pending until admission opens.

## Reading joined sessions

A trusted admission snapshot supplies hold, spacing and brake decisions.
The account authority checks again at the writer. A create receipt can
report held, waiting, starting, ready, refused or unknown. Lookup uses
the session and original attempt. A refusal before acceptance has no
waiting entry. A lost HTTP response leaves the turn running independently.

After a stop, the person uses `resume OPERATION SESSION` to release the
queue once the stop is settled. A completed turn leaves the worker ready.
An exit closes that worker. Neither event makes a sent prompt unsent.

The signed-in `POST /v1/commands` route requires a person for Resume and
End. History includes optional `summary.worker` with an attempt ID and
state. Only offer End for a target supplied by the service. Send
`end_worker` with that exact `attempt_id`. Acceptance means the request
was recorded. Wait for confirmed exit before treating the worker as ended.
An unknown prompt stays in history. See the [Machine update runbook](../../machine-update.md)
before changing the worker generation.

On a cold session, including a held creation or a proven unwritten start,
Resume asks the Pack to start under current admission and the current
provider version. Resume and Start commit together. The host must bind
the new epoch on the link before dispatch can leave the waiting state.

The wire tags `waiting`, `sending`, `running`, `delivered`, `ended`,
`kept` and `unknown` distinguish queued, being sent, running, answered,
sent without a reply, unsent with text retained, and uncertain outcomes.
A held item shows its reason. A history entry carries at most 8,192
characters of an answer. Use `reply SESSION REFERENCE 0` with its exact
reference, then pass each returned `next` character offset until zero.
The service reads original text chunks from the transcript with the
same access checks as history.

## Inputs awaiting review

The join persists the input before looking up the Pack. A failure before
evaluation leaves the input waiting for another sweep. The third failure
holds it. A failed evaluation or refused answer goes directly on hold.
A worker event or effect result on hold blocks subsequent work for that
session. The original transcript, prompt and attempt remain intact.

The list and history show `summary.issue`. Only a verified person sees
its bounded diagnostic. The raw Pack answer stays in the journal. After
a fix, use `reevaluate OPERATION SESSION INPUT_ID` with the exact input ID
shown there. This evaluates the stored input without calling the Machine.
Replaying the same review operation cannot reopen the input a second time.
If review fails, inspect the hold before choosing a new operation.

A person can instead use `dismiss OPERATION SESSION INPUT_ID` to skip
that input permanently. The receipt, diagnostic and original input stay
in the journal. Dismissing a worker event advances its transcript position
without evaluating it or assigning a session number. No replacement
command is sent. Prefer re-evaluation when the Pack needs the event to
finish a turn. Reuse the same operation ID after a lost response.

During a critical hold, Stop can still target the exact running prompt.
It leaves the held input untouched. No other effect can pass the hold.

Call `Joined::recover(now)` on reopen to process unconsumed results and
pending transcript streams independently of Machine connections. The
crash harness also kills the process immediately before and after the
transaction that places an input on hold.

## Dispatch and recovery

The join checks the journal for unclaimed effects on opening and after each
actor commit. A single dispatcher can await `wait_pending()` and recheck
`pending_sessions()` on reconnect. A wake carries no permission to write.
The oldest unclaimed effect determines each session's position, including
effects from earlier revisions. Reading this list never claims an attempt.
The scripted fixture still drives individual reservations explicitly.

Supply the journal directory and the independent generation witness path
from trusted host configuration. Keep the witness outside all directory
restores. A mismatch closes dispatch. The host may call
`release_after_review` for a verified person only after establishing an
upper bound on issued attempt numbers across all copies. Old effects remain
ineligible after release.

While the service runs, the ledger is `ledger.sqlite` and its log
`ledger.sqlite-wal`. A cold copy after a kill needs both. Readers see one
committed state and never wait for the writer. Writers take turns in the order
they came. The log starts again when nobody reads an
older state: from 32 MiB on new reads wait for that moment, 50 ms at most, and
longer only past 64 MiB. A read ends with an error after 5 s, after 1 s past
64 MiB. `/healthz` shows the size of the log and the longest running read.
A clean stop leaves one plain file, as every release up to 40 does,
and an older release also takes over after a kill. `generation.pair` and
`generation.next` beside the witness are prepared for the next commit and may be
removed while the service is stopped. The rules for ledger calls are in
`crates/AGENTS.md`.

A transcript wake drains the prefix present at the start of the sweep.
Batches yield to other work. Unknown frames are retained in transcript
history and never become actor input or reply text.

### Questions and idle exits

The native transcript retains the complete question. The session Pack
receives its request ID, source and answer options. A decision stays pending
until the answer has a written receipt.

Keep one shared catalog alive for the process. The Pack host owns the
launcher thread. Its sandbox needs `setpriv` and `bash` on PATH. The
journal allows two retries for an input the Pack did not see. The third
such failure holds it for review.

Pass the provider digests that opt into idle restart through
`Joined::with_idle_plugins`. The default set is empty. Only the authenticated
adapter may use `Joined::receive_idle_exit`, with evidence that the exact
worker was shut down normally while idle. Ordinary status events, including
ones that say “idle” in their detail, go through `Joined::receive`.

The exit starts nothing. The next accepted prompt from the owner (person
or agent) can request a fresh start for Codex or Antigravity. The old and
current provider versions must opt in. The service checks fresh admission
and requires the old stream to be drained before recording the new epoch.
The writer must still obtain account authority before sending. In this
fixture the tests supply the shutdown evidence and admission snapshot.

### Machine floor at admission

The optional private `floors` map is keyed by Machine ID. Each entry has
`path` (an absolute path to an immutable root-owned store file on the
service) and `digest` (the independently pinned lowercase SHA-256 of the
exact Machine policy bytes). A missing entry, failed verification or stale
observation holds protected work and gives the person a reason in history.
The host still accepts only Codex account placements and logins.

Each authenticated socket has its own verifier bound to its enrolled key
and hello challenge. A WebSocket Ping requests evidence at connect and
every 30 seconds. A withdrawal after proof schedules a check within 250 ms
when the socket is free. Replacement discards all evidence. The link checks
the current grant at declaration, before claiming a start or prompt and at
the first byte. A positive view never authorizes a write. The Machine
continues to apply its own policy.

A floor entry can set `anthropic` to true on just one Machine. The
default is false. Without a selected Machine no Anthropic placement is
valid. Selecting one cannot enable the provider. The service and link
each refuse Anthropic before cutover, even with fresh evidence. The link
checks the vendor of both the launch name and the registered plugin.
Conflicting protected vendors are refused. Google evidence never grants
Anthropic permission.

### Messages between sessions

`agent_messages`, off by default, offers `queue.submit` to the sessions of a
person. They write to other sessions of that person on their own Machine, and
from a Machine named in `agent_reach` to those on every Machine. Without it the
operation is as if missing.

### Widgets of a session

`agent_widgets`, off by default, lets a session publish widgets in its own
conversation and lets a person answer them there. It needs `agent_calls`.
Without it the operations and both page routes are missing.

### Optional conversation controls

All four settings default to false. The page discovers each from the project list.

* `reviews` also requires `agent_calls.mode` set to `reviews`. A person supplies
  the two full commit IDs. When Changes is available, a file from that list
  can guide the reviewer. The list includes working files, which the child
  does not receive. The usual call limits and one completion notice apply.
* `activity` reads the attached worker's current reports. A partial list is
  possible after 512 relevant events or 4 MiB. Stop requires the current
  assignment and a matching worker capability. A submitted stop still needs
  a later report to confirm completion.
* `side_questions` requires a live Codex worker advertising side questions.
  The service records the question and answer separately from the transcript.
  Clearing the panel only hides the exchange. Only a person can ask, with
  one exchange in flight, at least ten seconds apart and within the account's
  allowance. A lost connection can leave the outcome unknown and blocks
  another question on that worker. Run the call rollback check before
  returning to a reader that predates these attempts.
* `message_pins` records up to 128 completed reply ranges per session.
  The service reads the original text from the transcript for each open.
  Removing a pin leaves the reply in place.
* `transcript_search` lets a signed-in person search the words of a whole
  conversation (`/v1/transcript/search`). One request looks at a bounded part
  and says where the next one goes on.
* `transcript_follow` sends the open conversation as it grows
  (`/v1/transcript/follow`), so that the page need not ask after every notice.
  Every notice is followed by a line, also when nothing in it is new. Its
  number says up to which change the page has everything. If the line does not
  come within a few seconds, or the stream ends, the page reads as before. A
  person has 16 of these streams, apart from the 32 watches.
* `pack_reads` packs the answers of the transcript and of the commands for a
  signed-in person who accepts gzip. It needs `link`. The text of a conversation
  and text from outside then share one packed stream, so its length says a
  little about both. Decide that before you set it.

  A release without these three refuses a configuration that names them. Remove
  them before you go back.
* `machine_browsers` is empty by default. It names the Machine where an account
  scope opens its browser; see `next/install/README.md`. Remove it before going
  back to a release without it.
* `extension_catalog` is empty by default. Each entry pins `plugin_id`,
  `artifact_digest`, `publisher_public_key` (OpenSSH Ed25519) and `file`,
  the absolute path to a local `DesiredPlugin` JSON envelope. Only signed,
  data-only workspace extensions and the signed `machine-browser` package are
  accepted. The Machine downloads the browser itself and has up to five minutes
  for it. The service reads up to 64
  envelopes of at most 2 MiB each at startup. If any pin fails verification
  or ssh-keygen is unavailable, the service omits the entire management offer
  and reports the reason on startup and in `/v1/projects`. Machine challenges
  use the built-in SSH signature verifier. Include each version people
  may select, including a previous release for return. The service verifies
  the pins and package bytes locally and checks the connected Machine's
  platform and decoder contracts before transfer. The Machine must admit
  Plugin operations for this service and independently verifies the package.
  Changes require a verified sign-in within five minutes. Removal plans
  expire within one minute and cannot remove an extension with active
  leases. After a lost answer, refresh inventory and check operation
  history. The service keeps the operation ID and never retries a change.

### Migrating ordinary Codex and Antigravity starts

The old session launcher has no separate per-hour or inter-start wait for
these two providers. The supported account format requires positive delays
and caps hourly starts at 1000. The shipped profiles use the nearest allowed
values. Existing installations embed both profiles in their private service
configuration. To adopt these values, set the following on each applicable
`account` or `accounts[scope]` entry in the staged copy before switching.

* Set `policy.start_gap_ms` and `policy.first_start_ms` to 1.
* Set `policy.limits.starts_per_hour` and `plugin.limits.starts_per_hour`
  to 1000. A stricter private policy or plugin continues to take precedence.

Keep concurrent session and turn limits, recovery and automatic work budgets,
places, login requirements and existing holds. The old settings remain valid
on return. A failed prompt is never resent by changing these settings.

### UI anomaly history

With `settings_observability` enabled, the original UI spool submits only
catalogued anomaly labels, time, severity, surface, build and optional trace
ID, deduplicated by batch digest and event index. The signed-in person can
read up to 1024 anomalies from the last seven days across their devices.
The cache is scoped to service, issuer and owner. A new page on an older
service continues to show page-local anomalies only.

The cache is `ui-history.sqlite` beside the ledger database. It is disposable,
outside ledger backups and recovery. Old entries age out of reads and are
pruned on the next write. It imports no previous collector logs.
