# Sessions folders

Status: implemented 2026-09-17 (Controller `"folders"` sync state, Mobile
drawer, Desktop rail). "Implementation notes" below records where the shipped
behaviour deviates from the first design.
Scope: the Sessions sidebar on Mobile (spatial drawer) and Desktop (rail),
the `"folders"` synced state, and its Controller persistence.
Non-goal: global session search/filter, tags or colors.

2026-10-05: independent Draft documents now share this tree and ordinary
entry selection; see [Workspace documents](workspace-documents.md) for
content ownership, mixed ordering, imported directories and copy/Undo.
Folder totals count both resource kinds; live activity counts only Sessions.

## Why folders, and why not a copy of Obsidian's explorer

Matrix's Sessions list is one flat, user-ordered list. A single developer
running many agents accumulates dozens of sessions across projects (`cowboy`,
`garden`, `gateway`, …) and machines. Obsidian's file explorer is the
existence proof for a folder tree that works with a finger and with a
keyboard, so its interaction grammar (collapse/expand, inline rename,
context menu, "Move to…" picker, ancestor reveal, keyboard tree motions) is
reused where it fits. Three things make Matrix sessions unlike notes and
drive every deviation below:

1. **A session already knows its project.** `workspace_name`/`workspace_id`
   or the Columbus project path (`sessionProjectLabel`) is a stable identity,
   the same repository on Workshop and on the Mac. Filing every new session by hand,
   as Obsidian requires for notes, would be friction without benefit; a folder
   may therefore be *bound to a project* so new sessions land there
   automatically.
2. **Sessions are live agents.** A folder must surface the state of what it
   contains (a busy or attention-needing session inside a collapsed folder),
   and deleting a folder must never delete a session the user did not
   choose; everything deleted stays restorable in [Trash](#trash).
3. **Two products share one list component.** Both surfaces render the same
   session direction; Mobile adds paint-only chrome inside the swipe
   compositor, while Desktop is keyboard-first with a checked-in binding
   policy. The tree is one data structure with two presentations, never two
   lists.

## Model

One new synced state, `"folders"`, exactly parallel to `"order"`: optimistic
on the client, arbitrated and persisted by the Controller, replayed on
reconnect, projected per principal.

```jsonc
{
  "folders": [
    { "id": "f-…", "name": "Matrix", "parent": null, "position": 0, "project": "cowboy" },
    { "id": "f-…", "name": "IME",    "parent": "f-…", "position": 0, "project": null }
  ],
  "placement": { "<session-id>": "f-…" }
}
```

- A folder is user-owned, named, nested (`parent`, `null` = root), ordered
  among its siblings (`position`), and optionally **bound to a project**
  (`project`, unique per user).
- `placement` holds only *explicit* moves; the empty string is the explicit
  top level. The **effective folder** of a session is derived on the client:
  the top level when `placement[id]` is `""`; `placement[id]` if that folder
  exists; otherwise the folder bound to `sessionProjectLabel(session)`;
  otherwise the root. Renaming, nesting or moving a bound folder therefore
  never orphans sessions, a new session of a bound project appears in its
  folder with no write, and "Move to → Top level" still beats the binding.
- Session order stays the existing global `"order"` array. A folder shows its
  sessions in that order filtered to its members; reordering inside a folder
  submits only that folder's ids, which `merge_session_order` permutes in
  place (server semantics unchanged).
- Root shows folders first (by `position`), then unfiled sessions. Every
  container follows one shared session direction on both surfaces: the synced
  `"order"` array reversed, newest first. Desktop and the Mobile drawer must
  never disagree about where a session sits; `Alt/Option+1…0` numbers that same
  displayed order, so the keycaps read 1…0 down the Desktop rail.
- Collapsed state is per device (`persisted("cowboy:session-folders:collapsed")`),
  like Obsidian's localStorage folds; it is presentation, not shared data.
  Folders start expanded. Opening a session (row tap, `Alt/Option+1…0`, push,
  Desktop region entry) reveals it by expanding its ancestors.
- Deleting a folder moves it, its subfolders and the sessions and Drafts the
  user leaves checked to [Trash](#trash); unchecked items move to its parent
  first. **Move folder only to Trash** moves subfolders, sessions and Drafts to
  the parent (root for a top-level folder) first, then moves the emptied folder
  to Trash with Undo.

### Mutations (client mutator → arbiter)

| name | args | rule |
|---|---|---|
| `create` | `{id, name, parent, project?, defaults?}` | client-minted `f-<uuid>`; name trimmed, non-empty, ≤ 80 chars; parent must exist or be null; `project` unique per owner; sparse defaults validated and saved atomically |
| `rename` | `{id, name}` | same name rules |
| `move` | `{id, parent}` | rejects cycles (folder into itself or a descendant); appends last among new siblings |
| `reorder` | `{parent, order: [id]}` | sibling permutation, same semantics as session order |
| `bind` | `{id, project \| null}` | unique per owner; `null` unbinds |
| `place` | `{session_ids: [id], folder \| null}` | explicit placement; `null` = explicit top level (stored as `""`); unknown session ids are dropped by projection |
| `remove` | `{id}` | children and explicit placements move to the parent |

The arbiter validates before consuming the mutation id, dedupes retries, applies
to typed state, persists, and echoes `sync_patch`. Projection strips
placements of sessions the principal cannot see and folders owned by another
user; viewers cannot mutate folders (same predicate as reordering).

## Controller

- Migrations `0050_session_folders.sql` (PostgreSQL) and
  `sqlite/0024_session_folders.sql`: table `session_folders(id, owner_user_id,
  name, parent_id, project, position, created_at_ms, updated_at_ms)` and
  `sessions.folder_id` (nullable, no FK so a lost folder degrades to root).
- `Hub` holds `folders` and `placement` beside `order`, restores them with
  `load_all`, and serves `sync_value("folders")` from that typed truth.
  `sync_resync` always seeds `"folders"` with title and order so a stale
  IndexedDB overlay cannot win.
- `StoreWrite::ReplaceSessionFolders` writes the whole owner-scoped folder set
  in one transaction (the set is small); `StoreWrite::UpdateSessionPlacement`
  updates `sessions.folder_id` for a batch. Both storages implement both.

## Client store

`registerSync("folders", {kind: "service", state: "folders"}, folderMutators,
EMPTY)` beside `titleSync`/`orderSync`; `ProductSyncScope` gains
`service:folders`. `State.sessionFolders` exposes the raw value; a pure
`sessionTree.ts` builds display rows from `(sessions, folders, placement,
collapsed, direction)`: folder rows carry depth, expanded flag, direct and
nested counts, an aggregated status (`busy` › `interrupted`/`crashed` ›
`running` › idle) and an **activity** count (`working` = busy or idle but
waiting on its own background work, `attention` = crashed/interrupted,
`live` = up and idle) over every descendant session, so a collapsed folder
says how many agents inside are doing something. An expanded folder with no
children emits one `empty` row (`empty:<folder>` key) as its body.

### Folder row and tree presentation (2026-10-04)

Live requests also have a separate **need action** indicator. Session rows name
approval or answer requests; the directory and global inbox count sessions once,
including descendants of collapsed directories. Selecting an inbox entry opens
the existing decision dock. Reading a session does not dismiss its requests;
resolution, cancellation, worker exit or call-prompt expiry removes them across
clients. The Controller includes request counts in the session snapshot, so an
unopened transcript or client reconnect does not hide them. Native worker
snapshots reconcile live request ids after Controller recovery. Calls reuse their
existing expiring approval projection. These indicators are presentation only:
the existing permission and elicitation handlers still own every decision.

- **Counts, not one dot.** A single aggregated dot could not say how many
  agents run, and an empty folder left a hole where it sat. Folder rows have
  no leading status slot; a trailing capsule shows each non-zero live state
  with the session row's own glyph and its count (spinner = working, amber =
  needs attention, green = ready), with the total beside the name. A folder
  of dormant sessions shows no capsule.
- **Indent guides.** Obsidian-style hairlines, one per ancestor level, centred
  under that ancestor's chevron and joined across row margins, fence a
  folder's body off from the unfiled rows that follow it.
- **Empty body.** An expanded empty folder renders a quiet "Empty — drag a
  session here" row inside its guide. It is not a keyboard item; it is a drop
  slot.
- All three are paint-only and remain inside the Mobile swipe compositor
  contract.

## Mobile

- Folder row: disclosure glyph (icon swap, never a rotating `transform`),
  name, count, activity capsule. Tap toggles collapse; the row is
  paint-only chrome inside the peek (mobile-spatial-presentation §2.1).
- Folder kebab (`ObsidianSheet` compact card, matching Rename/Delete):
  New session here (opens New Session with the bound project preselected),
  New folder inside, Rename, Move to…, Bind project…, Delete folder (confirm
  names the destination of its contents).
  Every item that opens a text field closes the menu first, in the tap:
  the menu's focus restore would otherwise blur the keyboard claim the opener
  takes (`claimKeyboard`), and the field would focus with a caret but no
  keyboard. The `composer-surfaces` suite checks this for New session here.
- Session kebab gains **Move to folder…**: a picker sheet listing Root and every
  folder as an indented tree, with the current folder marked and a trailing
  "New folder…" row; a search field appears above eight folders (Obsidian's
  Move-to modal, without its path syntax).
- **Global** means outside every folder. Nested sessions/folders have a direct
  **Move to Global** menu action. The destination picker pins Global above the
  scrolling folder list (including filtered results), disables the current
  location and names ancestor paths to distinguish duplicate folder names.
  Moves expand every destination ancestor and scroll the moved item into view
  on either surface, without a success snackbar. They do not
  switch the active session.
- Create's Session tab has an optional Sessions directory defaulting to the
  folder bound to the chosen workspace, else the folder of the current
  session, else Root.
- The grip reorders and files; see [Drag into folders](#drag-into-folders).
  "Move to…" remains available for long distances.
- Drawer footer "+" opens **Create**, which owns every creation: Session,
  Draft and **Folder** tabs. The Folder tab takes a name (focused, empty,
  contact AutoFill off) and an optional parent from the same Sessions-tree
  picker as Session, so switching between the two keeps the location. It
  offers optional **Session defaults** with a collapsed inherited-value summary.
  **Organize all projects** lives in folder actions, separate from the authored
  creation draft: it creates or binds one folder per unbound project and writes
  no placements. Creating closes Create and the list expands the new
  folder's ancestors and scrolls it into view. Folder creation is rare, so it
  costs one extra tap instead of a footer slot; folder kebabs and the Move
  picker keep their in-place "New folder" actions.
- The leading island pairs "+" with the **fold button**, one control whose glyph
  names its next action. **Focus** (unfold-less glyph) collapses every folder
  off the current session's ancestor path, keeps that path open, scrolls the
  session into view and rings it briefly (no ring under reduced motion);
  without a current session it collapses every folder. Once the list is in
  exactly that state and the session is fully visible above the islands, the
  button becomes **Expand all** (unfold-more glyph), which opens every folder
  while holding the current row (else the topmost visible row) at the same
  screen position. A manual fold or scrolling the session away re-arms Focus,
  so a press never expands a list the reader just lost their place in. A list
  with nothing to fold away shows **Show current session** (locate glyph); the
  button hides when it has nothing to do. The state is derived (fold set plus
  an IntersectionObserver on the current row), never remembered.

## Desktop

Rows (folders and sessions) are `data-desktop-item`s of the `sessions.list`
region, so the existing cursor, `j/k`, `gg/G` and `Alt/Option+1…0` slots keep
working. Slots number sessions by the flat global order, independent of
folders and collapse, so a slot never changes meaning when a folder folds.

Region bindings (bare keys are region-scoped; none is global):

| key | folder row | session row |
|---|---|---|
| `l` / `Enter` | expand (`Enter` toggles) | open, focus Prompt (unchanged) |
| `h` | collapse; if collapsed, focus parent; at root, collapse all | focus parent folder |
| `i` | Rename prompt | Rename dialog |
| `s` | folder actions modal | session actions modal (the former `h`) |
| `m` | Move folder to… | Move session to folder… |
| `n` | New folder inside | New folder beside |
| `o` | Order mode among sibling folders | Order mode inside the container (unchanged) |

`h` moves from "session Settings" to the tree's left motion because a tree
without `h/l` is not a Vim tree; the actions modal keeps every former action
(and gains `M` Move to folder…), and `s` is its mnemonic. The status line
lists the region's live map. Command Palette entries: New Session Folder,
Move Session to Folder…, Organize Sessions by Project, Collapse/Expand All
Session Folders, Reveal Current Session. No workspace-prefix continuation is
added; `Cmd/Alt+K N` still creates a session. With the pointer, Create's
Folder variant owns new folders; folder actions own Organize all projects. The fold button
beside Create (see Mobile) is the one-click Focus / Expand all toggle.

Pointer: see [Drag into folders](#drag-into-folders). Order mode keeps the
row-above rule, so `j/k` across a header moves a session in or out. The folder actions modal offers
the Mobile actions with lettered slots (`N` new session here, `F` new folder
inside, `R` rename, `M` move, `B` bind project, `X` delete).

## Drag into folders

Both surfaces share one projection (`projectSessionDrop`), the outliner
model used by Obsidian-style trees:

- A vertical drag stays within the slot's depth bounds: never deeper than the
  row above can parent, never shallower than the row below requires. Explicit
  leftward intent may exit that branch even between two children. A user must
  not scroll to the beginning/end of the tree just to reach Global.
- Right below a folder header (collapsed, expanded or empty) the session goes
  into that folder: dropping "onto" a folder needs no hover timer.
- Elsewhere the session keeps its own depth inside those bounds, and
  horizontal movement changes it: drag right to nest, left to step out (one
  step = the visual indent plus 12 px, so a vertical drag never wobbles). This
  also leaves a folder in the middle of its block. The grouped tree places
  unfiled sessions after folders when the drop commits.
- Feedback while dragging: the target folder's header is outlined and its
  whole body tinted, the lifted row slides to the indent it will take and
  carries a tag naming the destination (folder name or Global), empty
  folders read "Drop here to file into this folder", and a light haptic marks
  each change of destination. Root shows no tint.
- `useSortable` measures every row at pickup and moves the slot when the
  lifted row's centre crosses a neighbour's own midpoint, so mixed folder and
  session row heights no longer drift; shifted rows open exactly the lifted
  row's height.
- Sessions uses its synced store's optimistic tree after a drop, not the
  sortable's flat gap permutation. Otherwise a root move can remain painted
  among children when the canonical key order is unchanged. The final pointer
  sample is committed synchronously; `pointercancel` restores the original
  placement rather than submitting a move. A grip tap without any slot/depth
  change is also a no-op, including directly below a collapsed folder.

## Implementation notes

- No 750 ms hover auto-expand: the bespoke sortable measures row slots at
  pickup, so rows must not appear mid-drag. The header slot files into the
  folder instead and also covers collapsed folders.
- Folder rename uses the shared name prompt (`FolderNameShell`) rather than
  an inline editor; it is mounted inside the opening tap like session rename
  so iOS raises the keyboard.
- The New Session sheet has no Folder row; "New session here" in a folder's
  menu files the created session, and project binding covers the rest.
- A rejected folder mutation never consumes its sync id (the arbiter dry-runs
  on a copy first), so a corrected retry under the same id still applies.

## Not in v1

Bulk move, a global search/filter box, folder icons or colors,
machine-based grouping, and dragging folders themselves (folders reorder via
Order mode and Move to…).

## Verification

- Rust: mutator validation (cycles, uniqueness, name rules), projection,
  persistence round trip on both storages, resync seeding.
- Web: `sessionTree` derivation (direction, counts, status, effective folder,
  reveal), placement inference from a drop index, `productSyncDatabase` scope,
  shortcut audits (`chromeShortcutPolicy`, `macShortcutPolicy`,
  `shortcutRegistrationPolicy`, `desktopShortcutDesign`), source contracts
  around `SessionList`.
- Chrome bridge: Desktop keyboard map, drag-into-folder, inline rename.
- iOS Simulator: drawer swipe stays 1:1 with folder rows present, kebab and
  Move-to sheets keep the keyboard rules, no new compositor descendants.

### Desktop draft destination picker

Moving a draft to another session uses the same folder tree, display order,
project bindings and explicit Global placements as Sessions. Directories
expand/collapse locally; the destination must be a session, not a directory.
Search matches session titles, folder ancestry, projects, directories and
execution machines. Rows use stable project labels and machine context;
complete paths are available through the row tooltip. The source session is
excluded, duplicate titles still select by session ID, and selecting moves
without sending. Search owns IME candidate keys; arrows navigate eligible rows,
Enter selects and Escape cancels. Mobile retains its existing picker.

### New session defaults

Project and Sessions directory are independent. With no configured default,
New Session prefers the registered `columbus` project on the connected local
Machine, retaining the existing connected/local fallback when it is absent.
“Use as default” stores the exact Machine/project identity on this device;
“Reset default” restores automatic selection. A configured identity that is
removed does not silently select another project.

The optional Sessions directory starts visibly empty on ordinary creation.
Global means no selection: it is not a synthetic row in the directory dropdown.
A selected directory can be cleared through the field's clear button or the
popup's Clear selection action.
Creation from a folder preselects that folder. The Directory field comes
first because it decides the defaults of every field below it. Choosing a
directory applies its inherited creation defaults to fields the user has not
explicitly selected.

A field the directory chain leaves unset (absent, not `null`) follows the most
recent session filed directly in the directory, else anywhere in its subtree,
else in the nearest ancestor's subtree: its project and files Machine, its
agent and runtime Machine, and its subscription. Precedence is manual choice,
explicit directory default, that latest session, this device's default, then
automatic selection. A hint that is unavailable (removed project, offline or
full installation, disabled or signed-out account) falls back silently instead
of blocking creation; explicit defaults keep their no-redirect rule. Hints are
advisory Web presentation; the Controller still validates every submitted value.

Below the Directory field one line states the real sources: explicit
directory defaults, the latest session's title, or that the directory has no
defaults or sessions and this device's defaults apply. When the directory does
not already pin the chosen project and agent, **Save as <directory> defaults**
writes the current project, files Machine, runtime Machine, agent and a
manually picked preset as explicit defaults in one mutation (an incompatible
inherited preset is reset to the agent default). A directory-supplied project
hides the Project field's device-default line, which describes a different
scope.
Successful creation writes an explicit
placement, including Global, so project bindings cannot override this choice.
The picker reveals the selected directory on reopening and keeps its hierarchy
preference separate from the Project and legacy working-directory pickers.

### Sessions an agent creates

`sessions.create` in the [Agent API](agent-api.md) files the new session beside
its creator, the way a fork or copy is filed beside its source. The creator is
the session whose agent made the call.

- **Folder.** With no `folder_id`, the session goes into the creator's effective
  folder: its explicit placement, else the folder bound to its project, else the
  top level. A creator in a nested folder keeps its spawns in that nested folder.
  A creator at the top level keeps them there: the spawn is pinned to the top
  level when a folder bound to the spawn's own project would otherwise claim it.
- **Position.** Both the flat order and the mixed workspace order place the
  session right after its creator and after the creator's earlier spawns, so
  several spawns read in creation order. Creation order is the session id
  counter, so overlapping calls whose creations finish in another order are
  still filed in the order they began. `session_spawned_from:<id>` records the
  creator of each placed spawn so the run survives a Controller restart; it is
  internal and never reaches the Web. A spawn the user moved away from the
  creator breaks that run: the next spawn goes right after the creator. Rows
  hidden from the sidebar (deleted or in Trash) do not break it.
- **Explicit `folder_id`** wins and nothing is moved. `""` names the top level.
  This is the only case in which the folder's defaults (project, Machine,
  runtime Machine, agent, preset, MCP bindings) apply.
- **Defaults are unchanged.** Folder defaults are creation inputs resolved from
  the request's `folder_id`. The implicit placement is applied after creation as
  a list move, like fork, copy and fresh-agent handoff, so it never changes the
  workspace, Machine, runtime Machine, account or preset a spawn resolves to
  compared with omitting the folder before this behaviour existed. A spawn that
  wants its creator's folder defaults names that folder explicitly.
- **Language servers.** Review reads a session's folder live to decide whether
  project-configured language servers may run. The implicit placement never
  lifts a `language_servers: off` policy: when the folder that files the spawn
  now (for example through its project binding) bans them and the creator's
  folder does not, the spawn stays where creation put it. Only its owner moves
  it out. Filing into a folder that bans them is allowed.
- **Creator in Trash or deleted.** Nothing moves and no error is returned: the
  session stays where creation put it, since a created session must never turn
  into a failure that invites a duplicate retry. The same holds for any other
  refusal of the move, which is logged.
- `title` is optional, trimmed, and cannot be empty, as for `sessions.rename`;
  a body the creation handler would reject, such as an invalid title, is refused
  before the call is admitted, so nothing is created. The title is set right
  after creation, the way `sessions.rename`, fork and copy set one. Without it
  the title is derived from the initial prompt as before.

The move uses the ordinary `folders`, `order` and `workspace-order` writers, so
open Web clients see the row appear in place through their live sync patches,
without a reload.

### Inherited directory defaults

Create → Folder and the tree's New folder inside shortcut share one editor.
Session defaults is optional and starts collapsed, showing the effective project,
placement, agent and preset plus inheritance or override count. Expanding reveals
the same five fields as the existing defaults editor. A field opens within the
same dialog; Back or Escape returns without discarding the draft. Desktop keeps
Mod+Enter for the visible primary action; Mobile keeps its fixed action shelf.

Changing the parent recomputes inherited values and preserves explicit overrides.
Cancel discards all draft settings. Create sends the name, parent and sparse
defaults in one mutation; no empty directory is saved first. Repeated submissions
are latched, and restart replay checks include defaults. Invalid defaults reject
the entire creation. Incompatible agent/preset combinations expose a repair action
and prevent UI submission until resolved. Offline inventory is advisory: directory
creation does not require a live worker or silently change an unavailable binding.
`POST /api/folders` accepts the same optional `defaults` object as sync Create.

The existing authenticated CLI is the AI fallback for directory controls:
`cowboy dir new --defaults`, `dir defaults`, and `dir set` use the same scoped
writers. Review directory defaults additionally expose the typed `code` preference
scope through MCP; see [Agent API](agent-api.md). This uses an explicit
acceptance receipt for the existing write-behind queue, not a durable commit
receipt. Other directory mutations retain their CLI fallback until typed
operations are available; there is no generic agent sync-write action.

Directories store a sparse `defaults` object in the existing owner-scoped synced
folder state. Supported keys are `project` (registered workspace ID), `machine`
(files and command execution), `runtime_machine` (agent process), `provider`,
`preset` (`provider/preset-id`), `review_directory` (Review code-context identity), and `language_servers`
(`on`/`off`, whether Review may run the worktree's configured language
servers; unset means on), and `mcp_bindings` (JSON list of MCP Plugin selections
applied to each new session; see
[MCP Plugin bindings](mcp-bindings.md#directory-defaults)). `mcp_bindings` is
CLI/MCP-only for now; the directory sheet does not edit it.
Presets come from the signed Provider
catalog and include its supported model/reasoning combinations; Matrix does not
invent model IDs or copy permission, credential, prompt or tool policies into
the directory tree. New keys must extend the closed server schema and its UI.

Each field independently uses the nearest explicit value. An absent key inherits;
JSON `null` stops ancestry lookup and uses the global creation default, except
`project: null`, which requires an explicit project selection. `mcp_bindings` is
the exception, because it grants access: the nearest value selects, and every
directory above it that sets the field limits that selection
([rules](mcp-bindings.md#directory-defaults)). The legacy unique
`project` binding remains an automatic filing rule and supplies a compatibility
default when no explicit `defaults.project` exists. Creation defaults need not be
unique: multiple directories may create sessions for the same project.

Subdirectories retain sparse overrides, never copies of parent defaults. Changing
or moving a directory updates inherited defaults immediately; moving or updating
an existing session does not switch its project, execution placement or agent.
The default settings sheet shows the effective value and source of each field.
Zed browsing is independently inherited at session → directory → ancestors.
Its missing value inherits; null means Automatic (actual session worktree, then
registered project). `project` selects the associated main checkout,
`workspace::<machine>::<workspace>` selects a registered checkout, and
`session::<id>` follows a visible session's files workspace. These identities
never confer filesystem access. The picker groups real canonical hierarchies by
Machine and supports search, with distinct Inherit and Automatic actions. A
session can configure its override from Code & diff settings or the Review
context sheet. Directory edits update the default immediately while an open file
keeps its current root; **Open default directory** explicitly adopts the latest
default. Missing targets are explained instead of redirecting to another root.
The create form preserves manual choices when its destination changes. A preset
is provider-qualified: changing agents requires selecting a compatible preset or
Agent default rather than silently applying another provider's configuration.

Both creation endpoints validate folder access before preparing a session, resolve
omitted inputs, validate presets against the exact installed generation, and save
configuration preferences before workspace preparation schedules the first prompt.
They write explicit placement. If the destination is deleted during remote
preparation, the successfully created session stays at Global. Removed machines,
projects, providers and incompatible presets never silently redirect creation.
Legacy project labels resolve only to unambiguous registered roots, never paths.

Mobile and Desktop expose **Directory defaults** in the folder actions menu
(`D` in Desktop). The existing project-binding action continues to control
automatic filing independently. API and CLI share the same arbiter and resolver:

```sh
cowboy dir list
cowboy dir new Anthropic --parent f-example
cowboy dir new Review --parent f-example --defaults '{"provider":"codex","preset":null}'
cowboy dir defaults f-example
cowboy dir set f-example project acme
cowboy dir set f-example machine workshop
cowboy dir set f-example runtime_machine studio
cowboy dir set f-example provider claude-code
cowboy dir set f-example preset claude-code/opus-default
cowboy dir set f-child project --clear
cowboy dir set f-child machine --inherit
matrix session new --dir f-example
```

A file can set several fields at once. It is JSONC: comments and trailing commas
are allowed, and `mcp_bindings` is a plain list rather than a quoted string.

```jsonc
// research.jsonc
{
  "project": "acme",
  "preset": null, // stop inheriting, use the agent default
  "mcp_bindings": [
    { "name": "acme", "plugin_id": "acme", "tools": ["acme_status", "acme_read"] },
  ],
}
```

```sh
matrix dir config check research.jsonc              # offline; prints canonical JSON
matrix dir config apply f-example research.jsonc
```

`check` removes the comments and trailing commas, then reads the result with the
strict JSON parser of the policy compiler (no repeated names, NFC text) and
prints it in canonical form. Only that form is validated, sent and stored, so no
digest ever covers JSONC bytes. The output is also valid for `dir new --defaults`.
Every problem is reported at once as `file:line:column: reason`. An unknown
field is an error, and so is one this command would not enforce:
`default_agent_id` (set in the directory's Agent settings), `git_remote`,
`mcpServers`, or a binding's `command`, `version` or `idle_stop_sec`. `apply`
changes only the fields the file names and prints the resolved defaults; it
warns when a parent directory limits the requested `mcp_bindings`.

Use the registered IDs from the inventory, not the illustrative machine names
above. `GET /api/folders/{id}/defaults` returns `values` and `sources`;
`PATCH` accepts `{values: {...}, inherit: [...]}`. Changes merge per field so
editing a machine does not overwrite another client's project edit. Mutations
use existing folder sync persistence and owner checks. PostgreSQL migration 0059
and SQLite migration 0033 add `defaults_json` without changing deployed migrations.
This behavior is shared by Codex and Claude through the Provider contract.

### Directory settings and batch deletion UX

The defaults overview groups Workspace and Agent settings and shows effective
values with their inheritance source. Each field opens a searchable choice page
inside the same sheet. Inherit and clear/global-default controls stay above the
choices; Back returns to the overview. Registered canonical paths on the same
Machine establish project ancestry, never slash-separated labels or filesystem
paths used as identities. Parent projects remain selectable; their disclosure
button independently expands descendants. Search also finds collapsed children.
Machine choices indicate project availability and offline state; incompatible
Agent presets have an inline correction action. These are presentation changes
over the existing defaults schema and writer, so no additional MCP operation or
resident tool description is introduced.

Folder actions expose **Select sessions** (`S` in the Desktop folder menu).
The selection sheet initially includes only direct sessions; Include
subdirectories explicitly broadens scope and resets the selection. Search scopes
Select results, while the footer counts all selected sessions and reports hidden
selections. New arrivals never join a selection automatically. Shift-click
selects a contiguous range; native menu navigation, checkbox semantics, Tab and
the shared confirmation shortcut remain available to keyboard users.

Deletion requires one confirmation listing the exact session identities. The
existing authenticated session deletion writer receives at most four concurrent
requests. Acknowledgement of `closing` is pending, not success: only authoritative
removal counts as deleted. Retained or failed sessions stay selected, with errors
and a retry action; successful removals are never included in a retry. Closing
the selection panel while requests run still reports failures globally. This is
client orchestration of the existing single-session operation, not a new deletion
policy or protocol. No directories or Drafts are included in the session batch.

Since Trash shipped, the batch moves sessions to Trash instead of deleting
them; working sessions are refused per item and stay selected.

**Delete folder only** uses the shared compact confirmation surface and explains
the destination of explicitly placed sessions, Drafts and immediate subdirectories,
which are preserved. Sessions filed only by the deleted project's binding return
to Global, matching the existing derived-placement rule. It also explains that
inherited defaults follow the new parent, and
offers a separate route to select sessions for deletion. Folder confirmations
stay in the keyboard-resized App host instead of adding a body-level portal.
Since Trash shipped it is the secondary action of the folder Delete sheet
described below.

## Trash

Status: implemented 2026-10-22. Scope: sessions, folders and Drafts on both
surfaces, the Controller retention sweep and the Matrix agent API.

Delete is reversible. A deleted session or folder goes to Trash with its
structure. The owner’s retention period applies when Matrix has a record
that a person moved the item there. Automatic moves and moves of unknown
origin stay restorable until explicit deletion. Permanent deletion still
stops the execution environment before the 3-day storage purge.

During the pause, alert deadlines and failed starts with a first prompt
leave the session in place. Startup reports kept items and finished
approvals past seven days. Retained history cannot authorize a new call.
A deferred call approved in time remains pending until it starts or
reports why it could not start.

**Rollback.** Keep the pause when rolling back. Older readers can read the
existing rows without the new settings. An unpatched Controller can still
sweep them. Backport these guards before
starting an older Controller on this data.

### Model

- `sessions.trashed_at_ms` and `session_folders.trashed_at_ms` (PostgreSQL
  0074, SQLite 0048). The row, transcript, queue, Drafts, worktree, native
  thread and explicit placement all stay. `SessionMeta.trashed_at_ms` and
  `SessionFolder.trashed_at_ms` carry it to clients.
- A trashed session accepts no work: the WebSocket refuses every
  session-scoped command except delete, cancel, rename and open; open never
  wakes it; the supervisor refuses every launch, resume, reset or reload; the
  queue drain holds. A scheduled Draft or wakeup that comes due there is not
  sent; it stays as a Draft without a time, also after a restore. Moving it to Trash hibernates its
  idle worker. A working session (turn in flight, or native background work)
  refuses the move, because hibernation would lose that work: the Delete
  confirmation offers **Stop and move to Trash** for a running turn and
  **Delete permanently** for background work.
- A trashed folder keeps its place in the tree but accepts nothing (create,
  move, place, rename, bind and defaults refuse it) and binds no project, so
  a new session of its project lands at the top level, and another folder may
  take the project meanwhile.
- A delegated or spawned child that crashes before its first turn is an
  unused launch, not an interrupted task. Both sidebars fold it after
  completed children, exclude it from attention summaries, and show a
  muted "Failed to start before first turn" indicator when revealed. The
  Controller uses lifetime event evidence (including a durable startup
  prefix checkpoint); incomplete legacy history is treated conservatively
  as an ordinary crash.
- The Controller moves that exact failed launch to reversible Trash when
  its parent creates a replacement for the same non-empty delegation task,
  or after the parent consumes its initial failure notice and completes a
  turn. It checks for no prior work, worker pins, pending edits, drafts or
  other queued/dispatched messages at admission, and rechecks the durable
  pending snapshot in the Trash transaction. The original undelivered
  creation prompt, transcript, folder placement and failure notice survive;
  the queue cannot run in Trash. Explicit Restore suppresses cleanup from
  the same failure until a new launch attempt.
- The ordinary sidebar relationship uses delegation planner, creator or
  spawn ancestry, falling back to fork ancestry. When that original parent is
  hidden (in Trash, closing, or already purged), its children fold under the
  newest live same-owner Replace continuation, across any number of retired
  or purged intermediates whose Replace links are recorded. A live original
  parent always wins, and forking a source keeps its existing children with it. `SessionMeta.sidebar_parent_id` is the
  presentation-only override; `parent_session_id`, `forked_from`, delegation
  contracts, creator grants and actual folder placement are unchanged.
  The Controller re-projects the relationships on hydration, continuation,
  retirement, restore and purge, and refreshes both roots' child inputs.
- Explicit session Trash takes its ordinary sidebar descendants (including
  nested ones) atomically, using that same effective-parent relationship.
  Detached groups stay separate from their former parent (their own children
  still fold under them). Separately filed rows, other owners, managed call
  children, orchestrated children and Trigger runs are excluded. A working descendant
  refuses the whole move and is named in the error. Managed calls retain
  their existing lifecycle: an active call can refuse its parent's Trash,
  but a settled call's child is not moved into the sidebar Trash batch.
  Replace retirement, cancelled continuation cleanup and automatic retirement
  move only the retired session; its live children are not cascaded.
- Each child carried by an explicit session Trash records
  `session_trashed_with:<child>` (the batch's root ID and Trash epoch) in the same transaction
  as its Trash state. Overlapping selections share the outermost selected
  root. Restore of the root restores its remaining batch, including Undo.
  Restoring a child independently clears its membership, and an independent
  later Trash does not rejoin the batch, even at the same timestamp. A
  mismatching epoch rejects stale membership after a rollback to a Controller
  that did not know the key; timestamps alone never establish membership.
  Permanent deletion of a trashed root (including retention) claims and
  deletes its remaining members through the normal session stop lifecycle.
  A live session whose permanent deletion bypasses Trash is still a
  single-session deletion. A failed remote stop retains the affected session
  for retry, as with ordinary deletion.
- Moving a folder to Trash takes every live folder below it and every session
  filed anywhere in it, atomically, and pins each one to its folder so a
  later project rebinding cannot scatter the structure. All-or-nothing: one
  working session refuses the request.
- Restore brings a folder back with everything below it. An item whose
  parent is gone or still in Trash returns to the nearest live ancestor (or
  Global); a restored folder whose project another folder took meanwhile
  drops that binding. Restored sessions stay asleep until opened and sent
  work.
- Retention is the owner's `preferences.trash.retention_days` (1–365, default
  30), stored on the Controller so every device and agent agree. For each
  confirmed personal move the deadline is `trashed_at + retention`. Older
  entries without proof remain in Trash even after this deadline. The
  sweep runs every minute (after a two-minute start delay so Machines can
  confirm stops), deletes expired sessions through the normal lifecycle and
  then removes expired folders that hold no session. A folder whose remote
  session is still stopping is retried on the next pass.
- Permanent deletion first claims the session under the Hub lock: it must
  still be in Trash since the exact time it was judged by, and it is marked
  closing, so a concurrent restore is refused instead of reporting success
  for a session about to vanish. A failed owner preference read skips that
  owner's sweep rather than falling back to the default.
- After permanent deletion the Controller asks the execution Machine to
  reclaim the Session's linked Git worktree. Protocol 76 adds this operation.
  A stopped keeper alone cannot authorize removal. The Machine requires its
  deletion writer, confirms owner exit, cleans marked Cargo artifacts and
  checks Git against origin. A retained checkout produces a structured event
  with the session, path and reason (`dirty`, `unpushed` or `check_failed`).
  Removal preserves the Git branch.
- At startup and on the six-hour purge schedule, connected Machines report
  up to 128 entries per page. The Controller checks deletion and placement
  before reissuing cleanup. Hard purge saves the session ID, runtime,
  execution Machine and incarnation in `worktree_deletions`. Older purges
  need a terminal Machine journal entry or a retained purge receipt.
  Offline or older Machines wait for a later pass.
- Recursive operations reach only folders the actor may change. Restore
  persists the sessions' Trash state before their folders and trashing does
  the reverse, so a crash between writes never leaves a restored folder
  holding sessions that retention would delete.
- `POST /api/sessions/{id}/prompt` refuses a trashed session with 409; any
  other admitted work (a scheduled wakeup) stays queued, never dispatched.
- Trashed Drafts (`deleted: true`) record `trashed_at_ms` and join the same
  Trash list, retention countdown, `Empty Trash…`, `POST /api/drafts/purge`,
  and Controller retention sweep as sessions and folders. A Draft inside a
  trashed folder is shown in that folder in Trash; if the folder is deleted
  permanently, the Draft either purges with it or preserves `trashed_at_ms` at
  the nearest live ancestor instead of resurfacing. Deleted session unsent
  drafts are archived as trashed Drafts carrying `source_session_id` so they
  appear in Trash with **Restore to session** and **Restore as draft**. Nothing
  new can be created in or moved into a trashed folder.

Why 30 days: it is the convention users already know (macOS Finder, Google
Drive, Gmail, Notion) and long enough to notice a mistaken folder deletion
after a weekend or a trip. Storage is not the constraint: a trashed session is
asleep and its rows and worktree are what a live session holds anyway. Users
who delete heavily can shorten it to 1, 3, 7 or 14 days; 365 is the maximum.

### Commands

| WebSocket `type` | Agent API | Effect |
|---|---|---|
| `trash_items {session_ids, folder_ids}` | `sessions.trash` | Move to Trash; explicit session roots carry their sidebar descendants; viewers refused; an agent may not trash its own session |
| `restore_items {session_ids, folder_ids}` | `sessions.restore` | Restore as above |
| `purge_items {session_ids, folder_ids}` | `sessions.purge` | Delete items already in Trash now; a folder takes its trashed contents |
| `delete_session {session_id}` | `sessions.delete` | Permanent delete; a trashed root takes its still-trashed cascade members |

Retention is `preferences.update` with scope `trash`.

### Interface

- **Trash** is one container pinned after the whole tree, separated by a rule,
  on both surfaces. It starts collapsed and only a direct toggle opens it:
  reveal, Focus, Expand all and drag never do. Its fold state, and that of the
  folders inside it, is per device. Its count is the number of top-level
  entries; when closed it shows the soonest deadline only if it is under a
  day.
- Inside, deleted folders keep their structure (subfolders first, then items,
  newest first) and top-level entries are newest first, like "Recently
  deleted". A top-level entry names where it came from ("from Global ›
  Matrix"). Every session and folder row carries a countdown pill (`29d`,
  `5h`, `12m`), amber under a day, with the exact deadline as its tooltip and
  a spelled-out accessible label. Rows are dimmed and cannot be dragged.
- Tapping an entry (or its kebab, or `Enter`/`s` on Desktop) opens its sheet:
  when and where it was deleted, when it will be deleted permanently,
  **Restore** (primary, `Mod+Enter`), **Restore and open** for a session or
  standalone Draft, **Restore to session** / **Restore as draft** for an
  archived session unsent draft, and **Delete permanently…** behind a second
  confirmation. The Trash kebab offers the retention picker and **Empty
  Trash…** (covering sessions, folders, and Drafts), also behind confirmation.
- Desktop always confirms session deletion; Mobile also confirms when the
  session is working or has sidebar descendants, and otherwise keeps the
  immediate reversible Trash action. The confirmation names the session and
  the number of sub-sessions moving with it. A session in Trash shows its
  remaining cascade count in the permanent-delete confirmation. **Undo**
  restores the whole original batch via its root.
- Deleting a folder lists every session and Draft inside, all checked. The
  primary action names the outcome ("Move to Trash", "Trash 3, keep 2").
  Unchecking an item keeps it: it moves to the folder's parent before the
  folder goes to Trash. Working sessions start unchecked and say why. **Delete
  all** and **Keep all** reset the list. **Move folder only to Trash** moves
  subfolders, sessions and Drafts up to the parent first and then moves the
  emptied folder to Trash. The snackbar offers **Undo**.
- Desktop keyboard: Trash rows join the `sessions.list` cursor (`j/k`).
  `Enter`/`l` toggles a folder or opens an entry's sheet, `h` closes or goes to
  the Trash header, `s` opens the sheet. No other row command applies.

### Not yet

- A read-only transcript preview inside Trash; the sheet shows metadata.
- A per-item "keep longer" override.
