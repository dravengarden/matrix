# Mobile Code Review

Matrix Code is a mobile-first, read-only review product. It shares Matrix's
control-plane connection and active session binding, but owns a separate data
plane. Agent transcript traffic must never block a tree, diff, file, or
language-intelligence response, and Code failures must not affect an Agent
turn.

## Boundaries

- The control plane selects the active session/worktree and owns reconnect,
  reload, authentication, and version state.
- The Code data plane owns worktree snapshots, Git changes, file content,
  syntax data, diagnostics, and navigation.
- Mobile Agent and Mobile Code may share protocol types, cache primitives,
  theming, sheet controls, and connection state. Their screen layout and
  interaction code remain separate.
- The browser consumes a stable Matrix protocol. It must not consume Zed's
  internal protocol directly.
- The browser's review domain (Code API client, diff and owned-buffer
  projections, review context, checks, settings and progress) lives in
  `web/src/review/` and holds no UI; Mobile (`web/src/mobile/review/`) and
  Desktop ([desktop-code-review](../desktop-code-review.md),
  `web/src/desktop/review/`) each build their own surfaces on it.

Matrix exposes two Machine-side adapters behind that stable product API. The
versioned `cowboy-code-adapter` serves filesystem and Git operations on remote
Machines; the GPL-isolated Zed adapter serves leased buffers and language
intelligence. Zed's private protocol never reaches the controller or browser,
and the Zed adapter/server pair is pinned and upgraded together.

Matrix's Zed instance uses isolated user data, cache, runtime, and server
settings. It may read the repository's `.zed/settings.json` because project
settings describe the worktree. It does not inherit Workshop Zed's UI settings.
Selected language servers and extensions may be shared through an explicit,
read-only package/config source rather than by sharing mutable Zed state.
The process, licensing, trust, and version-pinning contract is defined in
[14-zed-code-provider.md](14-zed-code-provider.md).

Desktop shows Review as a view of its work pane (`␣V`; `␣C` returns), so the
Prompt stays beside the code and the transcript stays mounted behind it. The
view itself is still the phone's single column; the keyboard-first Desktop
workbench that replaces it is specified in
[desktop-code-review.md](../desktop-code-review.md).

## Reading and control layout

Follow the [core UX principles](../ux-principles.md). The upper surface is the
reader: a short passive branch/file label and the scrolling files, history or
code. The bottom workbench owns context and Git/files selection. Changes puts
comparison, fetch and unread filtering directly above the bottom
Changes/History/Worktrees tabs; repository details open from that row. The
file tree keeps search and Text/Changed filters at the bottom. When a file is
open, hunk navigation, the file strip and previous/next, review mark, wrap, preview, outline and
sidebar controls occupy the same bottom region. Secondary actions live in
More on Mobile and remain visible on Desktop. Footer rows reserve their own
height so the final content row can always scroll above them.

The navigator remains a single mounted owner when it moves between overview
and sidebar; its refresh and tree actions are portalled to their current
control host. Layout does not change the Agent session or review identity.

## Latency model

The useful first screen is Git changes, followed by the worktree root and the
last active file. It must not depend on a complete recursive scan.

1. Fetch a small workspace manifest and change summary.
2. Fetch one directory page at a time. Opening the drawer prefetches one shallow
   breadth-first frontier; expanding a row consumes that cache and prefetches
   the next frontier with a bounded concurrency/width budget.
3. Fetch file metadata before content. Normal files arrive as one compressed,
   cacheable object; large files use line-addressed windows backed by a line
   index.
4. Stream snapshot deltas after the cached first paint. Never resend the full
   tree for a single file change.
5. During browser idle time, preload the root, Git changes, and recently touched
   files within a byte and concurrency budget. Disable speculative content
   preloading on constrained networks.

Tree responses use stable relative paths. Directory pages and saved files form
a lazy, partial Merkle graph under
`data_dir/code-cache`: opening the drawer materializes only requested directory
nodes, while opening a saved file below 32 MiB materializes its SHA-256 leaf and
content-addressed blob. Large files remain bounded page reads so navigation
never forces a full-file hash. Directory pages carry a content revision and
matching `ETag`; browser HTTP storage keeps them fresh for 15 seconds and may
paint stale data for up to two minutes while revalidating. The in-memory tree
paints immediately, then revalidates expired pages without blanking expanded
folders. Explicit refresh uses cache reload.

The Workshop-local store uses SQLite WAL for node/leaf metadata and atomic-renamed
CAS blobs. Metadata is a fast invalidation key; a cache miss reads the file once
and hashes those same bytes. Zed buffer leases remain adapter memory and never
enter the persistent graph. The default 2 GiB quota starts eviction
at 85%, drains to 70%, evicts single-hit/cold blobs first, and removes entries
idle for 30 days on startup. Missing, corrupt, or orphaned blobs are discarded
and rebuilt rather than becoming file-load failures.

Mobile's process-local directory cache is independently bounded to 128 pages,
uses access-order eviction, and drops idle pages after five minutes. Browser
HTTP storage remains browser-quota-managed and every response is
revalidation-safe, so no client cache is required for correctness.
The Mobile drawer debounces file queries and caps results at 50, so navigating a
large worktree does not require expanding its hierarchy.

## Scan policy

The effective exclusion policy is the union of:

1. safe Matrix instance defaults for generated and metadata directories;
2. repository `.gitignore` and Git exclude files;
3. project `.zed/settings.json` `file_scan_exclusions`;
4. Code-specific user additions.

Zed `file_scan_exclusions` are hard exclusions. Gitignored entries remain
explicitly browsable (matching Zed's default project-panel behavior), but are
never speculatively scanned unless `file_scan_inclusions` opts them back in.
An ignored child that is itself a Git worktree becomes a new soft-ignore
boundary, so Columbus project checkouts remain discoverable and preloadable.
Inclusions never override Matrix's heavyweight defaults, security checks, or
the session worktree boundary.

The v1 data plane is exposed under `/api/code/sessions/{id}`:

- `GET /manifest` returns the provider identity, current Git head, and a small
  worktree revision suitable for conditional revalidation.
- `GET /tree?path=<relative>&limit=<n>` returns immediate directory children.
- `GET /search?q=<query>&limit=<n>` returns gitignore-aware fuzzy-ranked files.
- `GET /content-search?q=<text>&regex=<bool>&caseSensitive=<bool>&path=<prefix>&limit=<n>`
  returns bounded line matches (path, 1-based line, UTF-16 column, line text)
  from the session worktree only, skipping hidden, ignored, binary and large
  files and never following symlinks. `stopped` names the bound (`limit`,
  `files`, `bytes`, `deadline`) that ended an incomplete scan. It runs no
  project code. A Machine whose adapter predates it answers `503`.
- `GET /checks` returns the session's declared project checks (`check@1`) and
  the latest run of each with its anchored diagnostics; it never starts one.
  Review polls it while a source file is open, annotates that file's findings
  beside the language engine's diagnostics and states, per run, when it ran:
  findings are evidence for the files as the check saw them.
- `POST /checks` explicitly runs a declared check with `{check, operation, epoch}`.
  It requires a current product Operator with session mutation authority.
  The operation is a nonempty ASCII alphanumeric/hyphen ID of at most 128 bytes;
  unknown fields are rejected. The epoch comes from `GET /checks`.
  Success returns `accepted` or `existing`; a changed epoch returns 409
  `epoch_changed`, and definite pre-execution refusal returns `refused` with a
  reason (403 restricted, 404 absent declaration, 503 unavailable).
  Unresolved requests remain 409 and must retain their operation ID. Receipts
  are process-local, capped at 64 per session and 4,096 globally without eviction;
  capacity refusal is 429/503. Restart rejects old requests rather than replaying them.
- `GET /changes` returns normalized working-tree change records, with line
  counts where Git has them, and the revision of that exact status snapshot. Each record may carry a
  `fingerprint` that changes whenever that entry's diff can: its Git status,
  the commits it is compared from, and the worktree file's identity (size,
  mtime, ctime, inode; never its bytes). A "reviewed" mark records it, so the
  list shows a file as unreviewed again as soon as it changes, before it is
  reopened. Machines that predate the field omit it; the mark then falls back
  to the diff revision, which only the open diff can check.
- `GET /diff?path=<relative>&context=<n>&showWhitespace=<bool>` creates or
  reuses an immutable unified-diff snapshot and returns its first page.
- `GET /diff?cursor=<opaque>` returns the next page from that exact snapshot.
- `GET /file?path=<relative>` returns the first 256 KiB UTF-8 source window.
- `GET /file?path=<relative>&cursor=<opaque>` returns the next window only while
  the file identity revision still matches; changed snapshots return `409`.
- `GET /file-raw?path=<relative>` returns the raw bytes of a previewable image
  or SVG with the matching `Content-Type`. Other paths return `415`.
- `GET /blob?oid=<hex>` returns one side of a diff by the (possibly
  abbreviated) blob id its `index` line names, as UTF-8 text up to 4 MiB:
  `404` for an unknown, ambiguous or non-blob id, `413` above the bound, `415`
  for binary text. Desktop Review fills a diff's gaps from it
  ([desktop-code-review](../desktop-code-review.md) D2d); a Machine that
  predates the operation answers `502`.
- `GET /file-blob?path=<relative>` returns the worktree file's Git blob id as
  `git add` would store it now (`404` when it is not a file), for comparing
  with the blob a managed review captured. Line-ending conversion applies; a
  repository filter is not run. A file a filter rewrites (Git LFS, a clean
  filter) is therefore hashed as its plain bytes and never matches its stored
  blob, and one whose filter is `required` answers `404`.

Every response carries `apiVersion: 1`. Paths are resolved from the session and
validated. For a Columbus aggregate worktree, the read-only root listing
additionally projects registered checkouts from the repository's primary
checkout at `<name>` when that ignored child is absent from the isolated session
worktree. The registry is the bounded (64 KiB) `# vasco:managed-clones:start` /
`# vasco:managed-clones:end` block of the primary checkout's tracked
`.gitignore`, accepting only single normal `/<name>` entries without globs,
slashes, backslashes, or leading dots (a missing start or end marker fails
closed). Each registered name resolves from `<checkout>/<name>` or falls back
to `<checkout>/projects/<name>` (symlinked project directories are allowed),
and the legacy `projects/<name>/...` virtual form continues to resolve for older
transcript links while preserving the requested virtual prefix on nested
listings. Session-local files and directories win over projections, and
canonical containment is checked again for every page and file read. Session
execution, Git changes, history, and diffs remain scoped to the isolated
worktree. History is a newest-first page of 128 commits;
`GET /repository?after=<oid>` appends the next older page. The Code History
tab loads that page when the list approaches the bottom, with commit-shaped
skeletons instead of a hard cap banner. Git porcelain and Zed RPC values never cross this
boundary. Server handlers depend on the product-level `CodeProvider` interface
for manifests, directory pages, changes, diffs, file windows, and previewable
media bytes. Colocated sessions use `LocalCodeProvider`; remote sessions invoke
the Machine's versioned `cowboy-code-adapter`. Both return the same stable
browser contract.

### Change target and worktree ownership

The first `GET /repository` page also carries `target`: what the session's
worktree is changing. It is derived from Git alone, with no agent involvement
and no project-layout convention: the branch and `HEAD`, the uncommitted change
count, the configured upstream, and the default comparison branch (the remote
`HEAD`, then `main`/`master`), each with commits ahead and behind. Later history
pages omit it, and a Machine adapter that predates the field omits it too; the
repository drawer then shows no target strip instead of guessing.

The drawer shows the target under the repository name. The base fact opens
Changes compared against that branch; the uncommitted fact returns Changes to
the working tree. The Worktrees tab files `git worktree list` by use: the
worktree being read, worktrees another visible session works in (tap to switch
to that session), and worktrees no session owns, collapsed. Ownership is exactly
"a visible session on the same Machine whose working directory is this
worktree", computed in the browser from the session list the principal already
sees, so it adds no server-side visibility rule. Paths are shortened to their
last two segments; the full path stays available as a hint.

In the overview this strip is one tappable row, the branch over its facts; the
Machine, path and fact chips unfold from it, so the list keeps the screen.
Changes names its comparison by the reason to look: **Uncommitted**, **Ready to
merge** (the default branch), **Not pushed** (the upstream), or any other branch
from the same sheet. A branch comparison runs from the merge base to the working
tree and says it includes uncommitted work; `committed:<reference>` stops at
`HEAD`, which is what **Not pushed** uses. A Machine adapter advertises it with
`committedComparisons`, and an older one keeps the wider comparison, labelled. The choice is the
`comparison` of the session's synced Review state (`""` is uncommitted, absent
follows the repository), set with the `setComparison` mutation, which agents
reach through the same sync operation. A stored branch that no longer exists
falls back to the default and is not overwritten. The unread chip filters the
list without changing next/previous navigation.

A fresh copy has a clean worktree of its own, so its work is usually in the
session it links. Sessions this one forked from, continued or has read appear
as **Linked sessions** in the context control, and a session with no changes
offers **Review linked session** in place of the empty list. Either reads that
worktree without moving the Agent.

A session can also bind other code contexts, for work that spans repositories
its own worktree does not hold. Bindings are the session's Review state, set by
the reader from the context control (**Bind … to this session**) or by an agent
with the `bind` and `unbind` mutations. A binding is a browsing value
(`session::<id>`, `workspace::<machine>::<id>`), so it names a context that
Code can already open and grants no file access; every read keeps its own
authority check.

A project binding shows the registered checkout. A task worktree of that
repository that no session owns has its own context,
`worktree::<machine>::<workspace>::<hex path>`, offered as **Review** on its row
in the Worktrees tab. It is read through the registered workspace's live
observation and ends with it, or with its own root being replaced. Only a
principal who already sees every session may read one: unlike the registered
checkout it holds work in progress, so the shared workspace policy does not
extend to it. The Controller admits it only when it reads that Machine's roots
itself, and the proof comes from the repository: the path must be canonical and
listed by `git worktree list` in the registered root, because a candidate's own
`.git` pointer is only its claim. The root is observed before that proof, and
admission binds that observation. A worktree a session owns is refused here and
read as that session. Later edits to a worktree's `.git` are not rechecked; the
principal can read any session on this Machine anyway. Machine adapters refuse
roots they did not export, so remote worktrees are not offered.

Code reads never touch the network, so remote branches stay as old as the last
fetch. Where the worktree is local to the Controller, **Fetch this branch**
(`POST /api/sessions/SESSION/review-fetch`, MCP `sessions.review_fetch`) updates
that one branch. It is a
mutation under the session's write authorization, not a Code read: it takes only
a remote branch already listed as a comparison, uses the remote the repository
names with `ext::` transports refused, and is bounded to 30 seconds. Repository
configuration is agent-writable, so the programs the transport starts (SSH
command, askpass, `git://` proxy, credential helpers, the program serving the
pack, the alternate-refs lister) come from user and system configuration only;
a repository that sets one of them is fetched as if it had not. A variable the
Controller's own environment carries (`GIT_SSH_COMMAND`, `GIT_ASKPASS`,
`GIT_PROXY_COMMAND`) decides before any configuration. Proxy rules match per
host, so when user or system configuration holds one, `git://` remotes are not
fetched from Review at all. Pruning and the maintenance Git runs after a
fetch are off whatever the repository configures, and the configuration
listing shares the 30 seconds. The result
lands in `refs/cowboy/review/<remote>/<branch>`, so the agent's remote-tracking
refs do not move. A comparison and the ahead/behind facts use that ref while it
is at least as new as the remote-tracking ref. The fetch time is that ref's
file time, shown under the comparison. Diff snapshots are keyed by comparison
name, so a fetch forgets the session's snapshots. Repeating a fetch is harmless,
so it keeps no receipt. Machine adapters do not offer it yet.

An isolated session worktree records where it started in
`refs/cowboy/session-bases/<session>`, and Changes offers that as **This session**.
Forks, reused branches and project checkouts have no such record, so they do not
offer it. It stays an option and not the default: after a merge from the default
branch it also lists what came in, which **Ready to merge** leaves out. Nothing
is reconstructed for sessions that lack the ref, and a repository a session only
reached later has no start of its own.

When an installed workspace extension offers pull requests, the same drawer
shows the pull request of the target branch and of each worktree, and lists
open pull requests that are not checked out. See
[remote PR review](../remote-pr-review.md); core Git never depends on it.

Diff pages carry a content revision and opaque cursor. The browser appends only
pages with the same revision, so a worktree mutation can never splice two
different diffs together. Initial generation is deduplicated across foreground
and prefetch requests. Server snapshots use a 256 KiB page, a 90-second idle
TTL, and bounded 48 MiB / 12-entry cache; generation is capped at 16 MiB. A
missing cursor snapshot returns `410 Gone`, prompting a clean restart instead
of partial data.

Git paths are always literal file identities, including brackets, wildcards,
and pathspec-looking names. Working, staged, branch-comparison, and commit
diffs must never include another file through pattern expansion. Before the
first commit, combined changes compare the working tree with Git's empty tree
for the repository's object format; staged changes show only the index, and
unstaged changes compare against that index. Review creates no commit, tree
object, or index entry. Added/removed totals count hunk content, including
source lines beginning with `++` or `--`, while excluding patch metadata.

A literal path hides the other side of a rename, so a moved file would read as
a whole-file addition or deletion. When a diff comes back that way, the
provider asks Git for the rename pairing under the same base and diffs the two
literal paths together; a pure move then shows `rename from`/`rename to` and no
lines. An untracked file diffs the way Git would: a binary file (a NUL in its
first 8000 bytes) is one `Binary files … differ` line rather than an error, an
empty file has no hunk, a missing final newline is marked, and a read cut at
the size bound drops only a split trailing character.

Status rows above a source or diff (out-of-date intelligence, a diff that no
longer matches the file) say what happened in one line and keep the
explanation one tap away, never only in a hover hint: Review is read on
phones. The repository drawer, the change list and the file tree keep showing
their current content while a worktree change refreshes them; only a new
session or comparison resets folds, the revealed window or the open drawer tab.

Remote PR review steps to the previous or next changed file in place and keeps
a per-file "Viewed" mark in the session's synced Review progress. The mark
records the file's change as shown, so a push that leaves a file alone keeps it
and one that changes the file clears it.

Source windows end on a complete UTF-8 and preferably line boundary. The
revision covers the worktree-relative path plus filesystem identity, size,
mtime, and ctime; continuations therefore reject replacement and in-place
mutation without rereading or hashing the whole file. Reads are O(window), use
HTTP revalidation, and cap one preview at 32 MiB.

While Code is visible, Mobile conditionally revalidates the manifest every five
seconds. The initial changes response seeds the same revision, avoiding a
duplicate manifest and Git status request during first paint. A later revision
change refreshes the changes surface and invalidates diff
snapshots without interrupting the file currently being read. Hidden Code
surfaces do no polling. The next data-plane revision can replace this bounded
poll with provider-driven worktree deltas without changing the
provider-independent response model.

## Code surface

Review opens the current session's actual working directory. A session-owned
worktree takes precedence over its registered project checkout; a session
already in that checkout is labelled Project code. If only a project binding
is available, its workspace ID is resolved on the session's Machine. A display
name never identifies a checkout, and changing directory defaults does not
redirect an existing session. Reading code does not activate its Agent worker.
For remote execution, the existing execution binding supplies the files
Machine and worktree, independently of the Agent runtime Machine and its
private directory. Preparing or unrecognized bindings never fall back to
that runtime's checkout. Worktree ownership uses the same projection.

With no file selected, the page shows the repository's Changes, History and
Worktrees, or the searchable file tree in Files mode. A clean comparison offers
Browse files. Opening a document moves that same mounted navigator into the
sidebar, preserving its folds, scroll position and selected Git section without
starting a second set of requests. Returning to the overview moves it back.
Only the document transition moves the navigator; swipe tracking never does.

The context control names the project and branch, opens directly on that
project's checkout and session worktrees, and retains access to other projects
and sessions. Selecting Project code keeps the Agent session selected; session
updates retain this manual choice. Selecting a different session restores its
own context, and an old document is cleared before reads can use the new root.
File tabs and reading positions retain their existing per-context ownership.

Use CodeMirror 6 in read-only mode, loaded only after the first file opens. It
already ships with Matrix and virtualizes the document viewport, supports
incremental parsing, selection, wrapping, gutters, diagnostics, and merge
views. Load language packages on demand and do expensive decoration work only
for visible ranges.

**Wrap-on source (no horizontal bar) is a workspace swipe and must be
as cheap as README.** Drop sticky gutters and the touch-scroll tile in
that mode. Wrap-off source keeps the native horizontal pan — do not
steal it for the drawer. Do not hide or snapshot the editor. See
[`mobile-spatial-presentation.md`](../mobile-spatial-presentation.md).

Source views resolve CodeMirror's language description from the path, including
special repository filenames such as `Cargo.lock`, then load only that grammar.
Plain text paints immediately while the parser chunk arrives; unknown files
remain plain instead of guessing. Unified diffs retain their structural
decorations until the data plane can provide source-aligned syntax spans.

Do not use Monaco for the mobile surface: its editor/workbench capabilities and
download cost are unnecessary for a read-only phone workflow. Do not render a
whole file as highlighted HTML: it creates a large DOM, makes incremental LSP
overlays expensive, and degrades large-file scrolling. Shiki remains suitable
for small immutable snippets, not the primary review surface.

Mobile review defaults to a unified diff with collapsed unchanged regions.
Opening a file switches to its read-only source view while retaining hunk,
diagnostic, and symbol navigation. Editing, terminals, task runners, and Zed UI
settings are deliberately out of scope.

Tapping a line number selects it, and a second tap extends the selection to
that line; line numbers are the target because native text selection on iOS
competes with the page swipe. **Send** appends the location and the
selected text to the active session's Composer and returns to the Agent; nothing
is sent until the reader does. In a diff the location names file lines, new side
first, not rows of the diff document.

**Explain** asks a fork of the Agent instead, and **Review** asks that same fork
to start a managed review of the selected lines and report it; a reader has no
call authority of their own, and a fork is an agent that does. A fork keeps the conversation, so
it already knows why the code changed and reuses the Provider's prompt cache; it
has Matrix MCP for other sessions; and its own worktree holds the source's
uncommitted files, so nothing it does reaches the source. `latest_completed`
forks from the newest finished turn, so asking does not wait for a running one.
The selection goes as the fork's first message and the reader lands in that
session to follow up. A session keeps one Explain: while no later turn has
finished, the next question goes to the same fork (`reuse`, checked by the
Controller against the fork's recorded answer). After that the fork's code and
conversation are behind, so a new one takes over and the old one moves to Trash,
where it can be restored; one still answering refuses and goes with the next. A
session that cannot fork does not offer it. See [session fork](../session-fork.md).

Code Review owns only code-surface typography: its 12/14/16/18 px setting
changes CodeMirror source and diff text without changing Agent or sheet text.
Line wrapping uses the same Review setting from both the settings sheet and a
document-toolbar shortcut.

Git review keeps the complete normalized queue for next/previous navigation but
mounts list rows in 80-entry windows. A near-viewport sentinel extends the
window before the user reaches it, bounding initial Mobile DOM and layout work
even when the server returns the 1,000-change maximum.
