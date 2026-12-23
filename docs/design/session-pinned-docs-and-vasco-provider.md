# Matrix × Vasco Integration: Session-Bound Immutable Doc/Spec Review, Pinned Markdown Tabs & Vasco Provider Plugin

Status: **Revision 3 (Design Review Complete)** — Incorporates Opus Max Round 1 (`call-rkkt1gwb`, 4 High / 8 Medium / 1 Low) and Round 2 (`call-15ax82vs`, zero Critical/High remaining; R1–R5 closed)
Scope: `dravengarden/matrix` (`dravengarden/vasco` remains 100% open-source and Matrix-free)

---

## 1. Release Split

| Phase | Deployment Boundary | Scope |
|---|---|---|
| **Phase 1 (Current)** | Controller + Web releases ONLY (zero Machine/worker maintenance boundary) | Dedicated `session_doc_snapshots` + `session_pinned_docs` storage, 6-state live/unavailable/closed/removed/deleted-draft/detached UX, right-side persistent Review Tabs (Vasco Spec, workspace `.md`, pinned assistant Markdown replies, read-only Drafts), standalone left-sidebar promotion, `FOCUS.md`-compliant Vim fast approval (`a` + `A`→`ConfirmSheet`→`Mod+Enter`), Controller-owned `_cowboy.doc_card` inline card, `docs.present` MCP action, and `WidgetInputs` workspace-file/pinned-doc open actions |
| **Phase 2 (Future Maintenance Milestone)** | Machine + Worker (`cowboy-workers`) + Plugin Release Schema 8 (`session_tool` kind) | First-party `plugins/vasco/` Provider Plugin with per-Machine CLI + per-provider isolated skill staging, session Vasco generation pinning, and evaluator/CLI version & digest-domain parity enforcement |

---

## 2. Phase 1 Durable Storage Contract (SQLite + PostgreSQL Parity)

Migrations: `migrations/0118_session_pinned_docs.sql` (PG) and `migrations/sqlite/0093_session_pinned_docs.sql` (SQLite). Existing immutable baseline migrations are never touched. Register both new tables in `components/store/src/store/copy.rs::TABLES` and `components/store/src/store/migration_policy.rs`.

### 2.1 `session_doc_snapshots`
- **Primary key**: `(owner_user_id, sha256)` — uses `owner_user_id` (user identity, NOT `owner_account_id`).
- **Columns**: `owner_user_id TEXT NOT NULL`, `sha256 TEXT NOT NULL`, `content_bytes BYTEA/BLOB NOT NULL`, `byte_len INTEGER NOT NULL`, `truncated BOOLEAN NOT NULL DEFAULT FALSE`, `created_at_ms BIGINT NOT NULL`.
- **Caps**:
  - Single snapshot cap: **4 MiB** (aligned with `spec_review/read.rs`); inputs exceeding 4 MiB store the prefix with `truncated = TRUE` and disable fallback diff/approve.
  - Per-owner referenced-snapshot budget: **32 MiB**, counting **ONLY currently referenced snapshots** (`EXISTS` in `session_pinned_docs`). Exceeding the budget rejects *new* pins with a clear diagnostic, and **NEVER blocks `gR` refresh or Approve of an already-pinned doc**.
- **Access**: NEVER exposed on `/api/artifacts/*`; served exclusively via owner- and session-authorized routes.
- **Transactional GC sweep**: Every transaction that mutates snapshot references (insert, refresh on `gR`/Approve, `unpinned` retention purge, explicit delete, and session purge) runs:
  ```sql
  DELETE FROM session_doc_snapshots
  WHERE owner_user_id = $1
    AND NOT EXISTS (
      SELECT 1 FROM session_pinned_docs p
      WHERE p.owner_user_id = $1
        AND (p.snapshot_sha = session_doc_snapshots.sha256
             OR p.previous_snapshot_sha = session_doc_snapshots.sha256)
    );
  ```

### 2.2 `session_pinned_docs`
- **Primary key**: `id TEXT PRIMARY KEY` (`doc-<8>` via `model::short_id`).
- **Columns**:
  - `owner_user_id TEXT NOT NULL`
  - `session_id TEXT` (explicitly managed in `session_lineage/{pg,sqlite}.rs` purge branches—NOT raw DB cascade!)
  - `presented_by TEXT NOT NULL` (`'human' | 'agent'`)
  - `status TEXT NOT NULL DEFAULT 'active'` (`'active' | 'unpinned'`)
  - `source_kind TEXT NOT NULL` (`'vasco_spec' | 'workspace_file' | 'session_message' | 'draft_ref'`)
  - `title TEXT NOT NULL`
  - `title_source TEXT NOT NULL` (`'controller' | 'agent' | 'human'`)
  - `summary TEXT` (optional agent summary, explicitly rendered as agent-authored)
  - `change_id TEXT`, `workspace_path TEXT`, `message_id TEXT`, `draft_id TEXT`
  - `machine_id TEXT`, `branch TEXT`, `worktree_head_sha TEXT`
  - `closed_commit_sha TEXT` (persisted on first observation of `Vasco-Closed` so `closed_in_git` survives worktree GC)
  - `revision_label TEXT NOT NULL`
  - `spec_digest TEXT`
  - `snapshot_sha TEXT NOT NULL`, `previous_snapshot_sha TEXT`
  - `promoted_to_sidebar BOOLEAN NOT NULL DEFAULT FALSE`
  - `sidebar_folder_id TEXT NOT NULL DEFAULT ''` (`''` = explicit Top level; integrates with `docs/sessions-folders.md` ordering, folder delete, Trash, restore, and purge)
  - `trashed_at_ms BIGINT` (participates in sidebar Trash/restore/purge when `promoted_to_sidebar = TRUE`)
  - `card_id TEXT`, `card_event_seq BIGINT`
  - `created_at_ms BIGINT NOT NULL`, `updated_at_ms BIGINT NOT NULL`
- **Caps & lifecycle**:
  - Max **24 active pinned docs per session**.
  - `unpinned` non-sidebar rows (`promoted_to_sidebar = FALSE`) are hard-deleted after 7-day retention in a transaction that runs the snapshot GC sweep; sidebar-promoted docs survive until explicitly deleted or purged via Trash.
  - **Session purge** (`components/store/src/store/session_lineage/{pg,sqlite}.rs`): inside the purge transaction, delete session-only pins (`promoted_to_sidebar = FALSE`), `UPDATE session_pinned_docs SET session_id = NULL, updated_at_ms = ... WHERE session_id = $1 AND promoted_to_sidebar = TRUE`, then execute the snapshot GC sweep.
  - **Snapshot refresh**: explicit Reload (`gR`) and Approve refresh `snapshot_sha` (moving the old `snapshot_sha` into `previous_snapshot_sha` for diffing) and run the snapshot GC sweep in the same transaction.
- **Layered precedence with `session_active_spec`**:
  - `session_active_spec` remains **human-only** (Agent API cannot write it).
  - Active spec precedence: `1. human session_active_spec pin → 2. latest active agent-presented vasco_spec in session_pinned_docs → 3. worktree_changes auto-discovery`.

---

## 3. Six-State Worktree / Deleted / Detached UX

| State | Condition | Banner / Action | Annotations (`doc_id` keyed) | Approve (`a` / `A` / `Mod+Shift+Enter`) |
|---|---|---|---|---|
| **`live`** | Live read succeeded & target exists | Worktree provenance pill (`attic · branch @ sha`). Mid-review disk update shows `Updated — [gR] Reload / [D] Diff` | Full (`c`, `n/N`, `r`, `x`) | Enabled iff fresh, untruncated, digest-valid (for Vasco), ZH-verified (if `zh`), and `writableSession(originating)` |
| **`unavailable`** | Machine offline/reconnecting, protocol < 70, `Changed` race, or history lookup timeout | Last snapshot + `Worktree temporarily unavailable — [gR] Retry` (NO destructive Remove button) | Preserved read-only; copy works | Disabled |
| **`closed_in_git`** | `closed_commit_sha` stored or `Vasco-Closed` found in Git history | `Closed · Archived @ <short sha>` + Living Spec target links | Preserved read-only | Disabled |
| **`removed`** | Live read **succeeded** and confirmed path/worktree absent (and not `closed_in_git`) | Last snapshot + `Removed from worktree (last snapshot)` + `[Unpin / Remove]` | Preserved read-only; copy works | Disabled |
| **`deleted_draft`** | `draft_ref` soft-deleted | Last snapshot + `Draft deleted` + `Restore` / `Remove` | Preserved read-only | Disabled |
| **`detached`** | Sidebar-promoted doc whose originating session was purged (`session_id IS NULL`) | Last snapshot + `Originating session deleted (read-only snapshot)` + `[Remove]` (NO Retry button) | Preserved read-only; copy works | Disabled |

---

## 4. Standalone Sidebar Promotion, Routing & Mobile

- **Session default**: Pinned docs (Specs, workspace `.md`, pinned assistant Markdown replies) open as persistent read-only tabs in the Session's right-side `1x2` split (`DesktopDocReview`), remaining anchored while the transcript scrolls.
- **Free Sidebar Promotion**: Users can promote/move any pinned doc to the left sidebar (`M` in `cockpit.doc` or global `␣SM` Move pick extended to act on a focused pinned doc, using `""` for Top level). Clicking a sidebar-promoted doc opens full-width standalone `DesktopDocReview` **without forcing a Session pane open beside it** (consistent with left-sidebar Sessions/Drafts).
- **Originating-Session Approval Invariant**:
  - Standalone sidebar doc views always check session writability from store (never bypassing via `!stage ||`).
  - **Approve (`a`, `A`, `Mod+Shift+Enter`) strictly targets the originating `session_id` ONLY**, gated by `writableSession(originating)` (which allows `exited`, `crashed`, and `interrupted` sessions so sending resumes them, while blocking `closing`, `trashed`, `system`, `managed child`, and `detached`). No retarget picker is offered for Approve.
  - **Notes (`s`, `Mod+Enter`)** default to the originating session if writable, or allow explicit retargeting via session picker, always stamping `doc_id` + originating session into the compiled note header.
  - Pressing `o` opens the originating session side-by-side (`1x2`).
- **Mobile**: Promoted sidebar docs appear in the unified sidebar tree and open in a clean read-only Markdown/snapshot viewer sheet showing the status badge and snapshot text.
- **Annotations**: Keyed by immutable `doc_id` (migrating existing `(session_id, path)` notes on pin) so detachment or note retargeting never collides on `unbound:<path>` or loses notes.

---

## 5. Vim Keyboard-First Grammar (`cockpit.doc` — Verified Collision-Free)

All commands obey `!desktopCompositionActive()` and register through `DesktopCommand`:

- **Existing**: `j`/`k`, `gg`/`G`, `]]`/`[[`, `c`, `n`/`N`, `r`, `x`, `D`, `t`/`T`, `R`, `␣Y`, `Mod+Enter`, `Mod+Shift+Enter`.
- **New in `cockpit.doc`**:
  - `gR`: Reload live snapshot / retry `unavailable` (coexists with `gg`; avoids `␣R` collision with `item.rename`).
  - `s`: Stage review notes into target session composer (single-key companion to `Mod+Enter`).
  - `a`: Stage approval prompt into originating session composer (single-key companion to `Mod+Shift+Enter`).
  - `A`: Opens a `ConfirmSheet` registered in `desktopLayerFocusStore` showing originating session (plus `"Sending will resume this session"` when `exited`/`crashed`/`interrupted`), path/message ref, and full canonical digest/revision. Confirms **ONLY on `Mod+Enter`** (never plain `Enter`, per `FOCUS.md:57-58,417-421`), re-runs `approvalDisabledReason()` at confirm time, and submits as an independent queued message with its own operation ID (never touching unsent composer drafts).
  - `p`: Pin / Unpin current file or message to Session right tab.
  - `M`: Promote / Move to Left Sidebar (avoids `cockpit.artifact`'s `m`).
  - `o`: Open with originating Session (`1x2` split).
- **Session / Global**:
  - Open/focus active Spec or Pinned Doc: **`␣F`** switcher (pinned spec/doc ranked first — zero new conflicting global leader; avoids `␣V`/`␣VS`/`␣WD`).
  - Move from any focus: reuse **`␣SM`** Move pick extended to act on a focused pinned doc (avoids `␣DM` collision with `␣D` Drafts).

---

## 6. REST, MCP (`docs.present`) & Tamper-Proof Controller Card (`_cowboy.doc_card`)

### 6.1 REST API (Owner + Session Authorized)
- `GET /api/sessions/{id}/pinned-docs` — lists active pinned docs for session (plus layered active spec precedence).
- `POST /api/sessions/{id}/pinned-docs` — human pin of `vasco_spec`, `workspace_file`, `session_message`, or `draft_ref`.
- `GET /api/pinned-docs/{doc_id}` — returns metadata, 6-state live/snapshot projection (`live | unavailable | closed_in_git | removed | deleted_draft | detached`), worktree provenance, current text, and previous snapshot text (for `D` diff).
- `POST /api/pinned-docs/{doc_id}/reload` — refreshes live read + updates `snapshot_sha` / `previous_snapshot_sha` + runs snapshot GC sweep.
- `PATCH /api/pinned-docs/{doc_id}` — updates `status` (`active | unpinned`), `promoted_to_sidebar`, `sidebar_folder_id`, or `trashed_at_ms`.
- `DELETE /api/pinned-docs/{doc_id}` — hard-deletes doc + runs transactional snapshot GC sweep.

### 6.2 Matrix MCP (`docs` Domain)
- **Read**: `matrix.docs.list()` (session's pinned docs + Vasco inspection summary) and `matrix.docs.read(doc_id, window)`.
- **Execute**: `matrix_execute({ action: "docs.present", operation, arguments })`, receipt queried via `matrix_receipt({ domain: "docs", operation })`:
  - Arguments: `{ source: { kind: "vasco_spec" | "workspace_file" | "session_message", path?, change_id?, message_id?, revision_label? }, title?, summary?, request_feedback?, update_doc_id? }`.
  - Single `agent_api_operations` admission; pin row + `session_doc_snapshots` commit in one atomic DB transaction.
  - Server reads the worktree (Protocol-70) or durable `message_id` and derives authoritative Vasco state/digest itself (never trusting agent status/digest). Agent-supplied `title`/`summary` are marked `title_source = 'agent'`.

### 6.3 Tamper-Proof Inline Card (`_cowboy.doc_card`) & Widget Open Refs
- Inline transcript card uses a **Controller-owned notice type (`_cowboy.doc_card`)** — NOT the Agent-writable `widgets` table — rendered with Matrix's native Widget card/status/button visual components and design tokens so it is visually unified and completely tamper-proof.
- Derived/regenerable from the committed `session_pinned_docs` row; `docs.present` receipt reports `card: "committed" | "refused" | "cleared"` independently of the committed pin row.
- Upgrade `WidgetInputs.tsx` and widget Ref validation **reader-first** across TS union, Rust validator, conformance fixtures, and Mobile to support `{ kind: "open", to: { kind: "file", path, line? } }` and `{ kind: "open", to: { kind: "pinned_doc", doc_id } }` opening right-side `DesktopDocReview` (or Code Review for code files).
- Add a 2-line `<cowboy_extensions>` guidance note: present Git specs, workspace docs, or reviewable Markdown plans via `docs.present` rather than copying them into standalone Drafts.

---

## 7. Phase 2 Guardrails (Deferred Machine-Maintenance Milestone: `plugins/vasco/`)

- Controller pure evaluator remains pinned to Controller release (or explicit restart-managed host bundle per `docs/plugin-packages.md`), never hot-swapped from a Machine plugin slot; bootstrap fallback closes via a one-way marker after first activation.
- Machine CLI + per-provider isolated skills use a new `session_tool` Plugin kind (release schema 8, safely skipped by older readers, Machine protocol gated), staging skills into each Provider's own isolated skill directory (preserving `codex-deepseek`/`claude-deepseek` isolation), enforcing single skill ownership, and defining explicit PATH precedence with repository `nix develop` shells.
- Sessions record `(vasco_version, vasco_artifact_digest)` at launch; Spec Inspection verifies Controller evaluator vs session CLI `api_version` and digest domain (`vasco-spec-v1`) and disables Approve with a diagnostic on mismatch.
