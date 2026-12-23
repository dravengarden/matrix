# Shell Resilience (P-01) & Settings 8-Section IA (P-02) — Desktop Cockpit v4

Status: approved visual contract (2026-12-06, Task `T0.3`).
Historical decision-row references: [`../desktop-cockpit-v4-requirements.md`](../desktop-cockpit-v4-requirements.md) (`L8`, `L9`, `L19`, `L20`, `L29`, `L38`, `L39`, `L45`, `L50`, `L51`, `L55`, `L56`, `L57`, `L58`, `L63`, `L65`, `L68`, `L70`, `L72`, `L74`, `L77`, `L78`, `L79`, `L86`).
Historical [completed v4 implementation plan](https://github.com/dravengarden/matrix/blob/0261ae9a5a7f2a88078fabf751d809fe47a7cf92/docs/desktop-cockpit-v4-implementation-plan.md) (`D-08`, `D-09`, `D-10`, `T2.1`, `T4.2a`, `T4.2b`).
Current normative ownership: [Shell continuity and performance](../../specs/ui/web/shell-continuity-and-perf.md) and
[Desktop cockpit and keyboard ownership](../../specs/ui/web/desktop-cockpit-and-shortcuts.md), and
[Desktop layout and control presentation](../../specs/ui/web/desktop-layout-and-controls.md).
Storybook reference scenes:

- P-01 Shell Resilience: `storybook/src/stories/Drafts/DesktopShellResilience.tsx` + `DesktopShellResilience.stories.tsx` (`Drafts/Desktop Shell Resilience`).
- P-02 Settings 8-Section IA: `storybook/src/stories/Drafts/DesktopSettingsCenter.tsx`.

---

## 1. Non-Negotiable Visual & Interaction Laws

Every P-01 and P-02 production component wired in Waves 2 and 4 MUST obey:

1. **Strict semantic tokens only (`L58`)**: read colors exclusively from `useUiTokens()` / `var(--cb-…)`. Zero hex/RGB/HSL/named literals or ad-hoc `alpha()` calls (`colorGuard.test.ts`).
2. **One typeface & sizing ladder (`L45`, `L50`, `L66`)**: author every chrome dimension in design px emitted via `uiSize(px)`, type steps via `UI_TYPE`, weights via `UI_WEIGHT` (`regular` 450, `medium` 540, `strong` 620, `heading` 680, `overline` 700), and faces via `UI_FONT_FAMILY.{ui,mono,reading}`. Must stay clean without clipping or overlap across every font scale (`50%`–`100%`, default `65%`).
3. **Zero edge stripes (`L9`)**: never use left-border (`borderLeft`) accent stripes on held rows, prior-send previews, notices, or diagnostics warnings. Use `Notice` (tinted surface + full 1px hairline + leading `FirstLineGlyph`) or inset `Surface variant="inset"` cards.
4. **Zero corner keycaps (`L51`, `L63`)**: every shortcut stays inline as a `Keycap`. When narrow, shed optional text labels first, then fold secondary actions into `⋯` — never stack or superimpose corner badges.
5. **One Close & confirm contract (`L57`, `L65`, `L72`, `L79`)**:
   - Every dismissible modal uses `ModalLayer` (`onDismiss` backdrop click + `Esc`) wrapping `Overlay` with header `CloseAction` (`× Esc`) and **no** footer `Cancel` button.
   - Primary solid `Action` buttons keep `Keycap surface="onSolid"` (`L15`).
   - Only one exception omits `CloseAction` and blocks backdrop dismiss: the **required security lock** of `ProductSessionGuard` (`locked: true`, §2.3).
6. **Single-draw & non-overlapping geometry (`L78`)**:
   - Prompt-pane header chips stay one line (`24` design px) so appearing/disappearing never shifts the composer editor or caret.
   - Work-area banners (Update banner, Attention banner) sit in the top rail (`32` design px), pushing pane content down rather than floating over transcript text.

---

## 2. P-01 Shell Resilience — All 6 Production States

### State 1: Offline / Reconnecting / Stale Authority / `HOLD UNCONFIRMED` (`␣.`)

Production sources: `web/src/desktop/DesktopConnectionNotice.tsx`, `ConnectionNoticeStrip.tsx`, `connectionNotice.ts`, `syncStatus.ts`, `localFirstDelivery.ts`.
Storybook contract: `DesktopConnectionChip`, `DesktopSyncStatusSegment`, `DesktopHoldUnconfirmedNotice`.

| Surface | Placement | Geometry & Tokens | Controls & Keys |
|---|---|---|---|
| **Prompt header chip** (`DesktopConnectionChip`) | Prompt pane header (inline, one line) | Height `uiSize(24)`, `UI_RADIUS.control`, `tones[tone].{bg,border,fg}` (`warning` for `offline`/`unreachable`/`reconnecting`/`degraded`/`waiting`, `error` for `fenced`, `success` for `recovered`), leading 14px glyph, phase title (`flexShrink: 1`, ellipsis), optional mono queued count, optional retry countdown (`flexShrink: 1000` so phase outranks countdown when tight). | `ChromeAction` Retry (`␣.`, `scope="global"`) for retryable phases; `ChromeAction tone="danger"` Reload (`⌘R`) for `fenced`. Hidden on `recovered`. |
| **Status-line sync segment** (`DesktopSyncStatusSegment`) | Bottom Status Line trailing rail | Height `uiSize(22)`, `UI_RADIUS.control`, `tones[tone].{bg,border,fg}`, `StatusDot` (pulses on `reconnecting`), mono uppercase phase label (`OFFLINE · 2 QUEUED`, `STALE AUTHORITY`, etc.) per `L39`. | Inline `Keycap` `␣.` (`scope="global"`). Clicking invokes `retrySyncNow()`. |
| **`HOLD UNCONFIRMED` notice** (`DesktopHoldUnconfirmedNotice`) | Inline in Prompt / Queue rail when a local-first mutation timed out, was refused, or stalled on commit | `Notice` (`tone="warning"` for timeout, `tone="error"` for refused / stalled commit), zero edge stripe (`L9`). Clamped 2-line message excerpt inside `Surface variant="inset"` with optional attachment count. | `Action variant="primary"` `Retry send` (`␣.`), `Action variant="secondary"` `Return to drafts`, `Action variant="danger"` `Discard ›` (opens `L65` confirm modal). |

Timing invariants preserved from `syncStatus.ts`:
- `SYNC_PRESENTATION_DEBOUNCE_MS = 1500ms` prevents flashing chrome on brief reconnect blips.
- `SYNC_RECOVERED_FLASH_MS = 2000ms` briefly confirms recovery with `tone="success"` before clearing.
- `fenced` (different account signed in or authority epoch invalidated) never offers silent retry; it surfaces `tone="error"` with explicit `Reload` (`⌘R`).

---

### State 2: Web & Native Update Countdown Banner (`⌘R`)

Production sources: `components/app-shell/connection-banner.tsx`, `web/src/ClientUpdateSettings.tsx`.
Storybook contract: `DesktopUpdateBanner`.

- **Placement & height**: One full-width strip (`uiSize(32)`) directly under the top tab strip across the work stage (`surface.elevated`, `1px solid border.subtle` bottom border). Pushes content down cleanly; never overlaps transcript or tabs (`L19`).
- **Tone & progress**:
  - Leading 14px glyph carries `tones.info.fg` (`downloading`, `countdown`, `held`, `manual`, `native`) or `tones.warning.fg` (`failed`, `rejected`). No heavy full-row saturated fill.
  - While `phase === "downloading"`, a `2px` bottom hairline progress bar (`tones.info.solid` over `border.subtle`) fills from `0%` to `100%` only when real download progress streams.
- **All 7 phases**:
  1. `downloading` — `New version vX.Y.Z · Downloading 68%` + `ChromeAction` `Reload when ready ⌘R` (toggles to `Cancel ⌘R` if already requested).
  2. `countdown` — `New version vX.Y.Z ready · Reloading in 3 s` + `ChromeAction` `Pause Esc` (toggles `Resume`) + `ChromeAction tone="primary"` `Reload now ⌘R`.
  3. `held` — `New version vX.Y.Z ready · Held while typing or active` + `ChromeAction tone="primary"` `Reload ⌘R`.
  4. `manual` — `New version vX.Y.Z ready · Downloaded and cached locally` + `ChromeAction tone="primary"` `Reload ⌘R`.
  5. `failed` — `New version vX.Y.Z · download paused · Staying on current build · automatic retry in 60 s` + `ChromeAction` `Retry ⌘R`.
  6. `rejected` — `The new version did not start · Rolled back to the build that works` + `ChromeAction` `Try again ⌘R`.
  7. `native` — `Matrix Desktop vX.Y.Z ready · Native shell update staged · active agent sessions keep running` + `ChromeAction tone="primary"` `Restart app ⌘R`.
- **Responsive folding (`L51`, `L63`)**:
  - `< 540` design px: drop secondary detail copy (`· Reloading in 3 s` / `· Downloaded…`), keep headline + action chips.
  - `< 420` design px: drop button text (`Pause`, `Reload now`), keep icon + `⌘R` inline keycap. Never clip `⌘R`.

---

### State 3: `ProductSessionGuard` Reminder & Lock State (`␣TA`)

Production sources: `web/src/auth/ProductSessionGuard.tsx`, `web/src/auth/ProductRecentAuthSheet.tsx`.
Storybook contract: `DesktopSessionGuardChip`, `DesktopSessionGuardModal`.

- **Invariant (`T2.1` / `T4.2b`)**: Production `src/auth/*` logic stays untouched; v4 mounts the reminder chip and lock surface wrapper without importing `src/store.ts` into `src/auth/*`.
- **Phase A — Approaching deadline (reminder)**:
  - Top-bar `ChromeAction` chip (`DesktopSessionGuardChip`): leading `FingerprintRounded` (passkey) or `LoginRounded` (primary), label `Passkey · 42m` / `Sign in · 14m`, inline `␣TA` (`scope="global"`), trailing `OpensChevron`.
  - Tone: `neutral` + `dot="warning"` while `> 30 min`; `tone="danger"` inside final 30 minutes (`FINAL_WARNING_MS`).
  - Pressing `␣TA` or clicking opens `DesktopSessionGuardModal` with `locked={false}`: standard `ModalLayer` + `Overlay intent="confirm"` with `CloseAction` (`× Esc`) and backdrop dismissal (`L57`, `L72`).
- **Phase B — Required lock (`locked: true`)**:
  - Full-window scrim (`surface.scrim`) plus frosted backdrop (`backdropFilter: blur(24px) saturate(65%)`) covering the workspace (`data-session-lock-backdrop="true"`).
  - `Overlay intent="confirm"` **omits `onClose`** (no `CloseAction` × Esc) and backdrop click is an intentional no-op so the security boundary cannot be bypassed. Header shows a compact `Locked` status chip (`LockOutlined`, `tones.warning.{bg,border,fg}`).
  - Body states clearly: *"Your scheduled Passkey check is due. Verify locally to unlock this view; running agents continue in the background."* (or primary-login equivalent), shows verification method `ChoiceMenu` (`M`) when multiple methods are allowed (Passkey / Password / External SSO), renders errors via `Notice tone="error"`, and includes a calm `Notice tone="neutral"` reassuring that running agents remain active.
  - Footer: `Action variant="danger"` `Sign out ›` (left) + `Action variant="primary"` `Verify with Passkey ⌘↵` (right).

---

### State 4: Quota-Exhausted / Account Parked / Uncertain Effect Recovery

Production sources: `web/src/ProviderQuotaStatus.tsx`, `ProviderQuotaStatusRow.tsx`, `SessionAccountControl.tsx`, `accountControls.ts`.
Storybook contract: `DesktopQuotaExhaustedStrip`, `DesktopAccountParkedStrip`, `DesktopUncertainEffectModal`.

- **Quota-exhausted register strip (`DesktopQuotaExhaustedStrip`)**:
  - Height `uiSize(30)`, `surface.subtle`, `1px solid border.subtle` bottom border. Paint-only; no heavy tint.
  - Warning glyph (`tones.warning.fg`) carries the only tone color, followed by `ProviderMark` (14px), bold account name (`Claude · Lark`), muted details (`· 5h limit resets 14:30 · Waiting for capacity` or `Sending may wait`), and trailing `ChromeAction` chips: `Switch account ␣TR ›` (drops label `< 520` design px) and `Refresh ␣TU` (reuses shared Controller usage store — zero new upstream polling).
- **Account Parked register strip (`DesktopAccountParkedStrip`)**:
  - Same `uiSize(30)` register slot. When parked due to admission/pause/rate limit: `surface.subtle` + warning glyph + `Manage ␣, ›`.
  - When parked by an **Uncertain Target Effect**: upgrades to `tones.error.{bg,border,fg}` with `ErrorOutlineOutlined` + `ChromeAction tone="danger"` `Acknowledge ␣A ›` (drops label `< 540` design px) + `Settings ␣, ›`.
- **Uncertain Effect recovery modal (`DesktopUncertainEffectModal`)**:
  - Centered `ModalLayer` + `Overlay intent="confirm"` (`size="compact"`), header `CloseAction` (`× Esc`), **no footer Cancel button** (`L57`, `L79`).
  - Displays bound target identity in a 2-column mono `Surface variant="inset"` grid (`Session`, `Method`, `Sequence`).
  - Explains check guidance and invariant: *"Acknowledging releases this session's queue; Matrix never resends the request."*
  - If the underlying uncertain effect sequence changes while the modal is open, displays `Notice tone="warning"` (*"The uncertain effect changed. Close this and review it again."*) and disables `Action variant="primary"` `I checked the target ⌘↵` (fail-closed).

---

### State 5: Prior-Send Decision Modal

Production sources: `web/src/PriorSendDecisionSheet.tsx`, `web/src/priorSendDecision.ts`.
Storybook contract: `DesktopPriorSendModal`.

- **Geometry**: Centered `ModalLayer` + `Overlay intent="confirm"` (`size="compact"`), header `CloseAction` (`× Esc`), **no footer Cancel button** (`L8`, `L57`, `L79`).
- **Title**: `"Previous message unconfirmed"` (1 row) or `"Previous messages unconfirmed"` (2+ rows); subtitle `"Ignored messages are preserved in Drafts"`.
- **Held message cards (L9 fix)**: Replace legacy `borderLeft: 2` edge stripes (`PriorSendDecisionSheet.tsx:101`) with up to 2 inset hairline cards (`Surface variant="inset"`, `UI_RADIUS.control`, `px: uiSize(10)`, `py: uiSize(8)`), 2-line clamp (`overflowWrap: "anywhere"`), optional `AttachFileOutlined` + attachment count meta, and `"And N more unconfirmed"` caption when `rows.length > 2`.
- **Error feedback**: If preserving held rows to Drafts fails, show `Notice tone="error" compact` inside the body without closing the dialog.
- **Footer actions**: `Action variant="secondary"` `Retry old` (`shortcut="R"`) + `Action variant="primary"` `Ignore & send` (`shortcut="⌘↵"`, `pending={saving}`). While `saving` is true, disable dismiss (`onClose={undefined}`, `closeOnEscape={false}`).

---

### State 6: Empty Workspace (0 Sessions) & Read-Only System Session

Production sources: `web/src/app/AppWorkspacePrimitives.tsx` (`EmptyWorkspaceState`), `web/src/app/AppMainPaneBody.tsx` (`active.system`).
Storybook contract: `DesktopEmptyWorkspaceStage`, `DesktopReadOnlySystemSession`.

- **Empty workspace (0 sessions)**:
  - Sidebar keeps its `240` design px rail (`L32`) with header `Workspace` + `[+ ▾ ␣N]` (`L41`, `L68`) and centered quiet empty state (`No sessions yet` + `␣NS to start one`).
  - Work Stage centers a calm launch block (`maxWidth: uiSize(420)`): `40×40` `Surface variant="subtle"` emblem (`TerminalOutlined`), `Text role="title"` *"Start your first session"*, concise helper copy, primary `Action` `New session ␣NS` (`density="comfortable"`), secondary `Command palette ␣K`, subtle `Settings ␣, ›`, and quiet tabular fleet readiness line (`3 machines online · 8 workspaces ready`).
- **Read-only system session (`active.system === true`)**:
  - Occupies the **full stage with NO Prompt composer pane** (mirroring `L38` standalone treatment).
  - Header carries `LockOutlined`, session title, muted ownership subtitle, `StatusGlyph`, and optional `ChromeAction` `Fork ␣TF` / `Settings ␣, ›`.
  - Directly under the header sits a compact `Notice tone="neutral"` (`LockOutlined`): *"View-only system session — managed by Matrix"* / *"Prompts are disabled for controller-managed maintenance and automation transcripts."*
  - Bottom status bar shows mono `VIEW-ONLY` plus scoped reader hints (`KeyScope focused`: `J K Scroll`, `y Copy`, `G Latest`).

---

## 3. P-02 Settings 8-Section IA (`L86`, `D-09`, `D-10`)

`DesktopSettingsCenter.tsx` defines the locked 8-section workspace modal (`1`–`8`, `[`/`]`, `/` search with `n`/`N`, `J`/`K` rows, `H`/`L` step, `A`–`Z` mnemonics, `'` card labels, `u`/`⌫` reset, `?` keys, `Esc` back/close).

| # | ID | Title | Required Contents & Invariants |
|---|---|---|---|
| `1` | `appearance` | **Appearance & Reading** | Mode (`System`/`Dark`/`Light`), Dark & Light theme slots (`␣UT`), App icon (Flat/Flow across 50 curated swatches), Reading font (fixed `1.6` line height, bilingual CJK/Latin preview), Font size (`50%`–`100%`, default `65%`, **no >100%**), **Code font size** (`11`–`15 px`), Padding, Leader panel placement (`L76`), Web update mode & countdown, Web client reload. **Never** add line-height or auto-compact threshold. |
| `2` | `editor` | **Editor & Keys** | Vim keybindings, Leave Insert (`jj`/`jk`/`kj`/Esc only), After answering elsewhere (`Return`/`Stay`), Vim config (`map`/`noremap`, `timeoutlen`), Source mode (`␣UE`), Debug mode, Shortcut guide (`⌘/`), and expandable **Code Review display** panel (Review directory, Soft wrap, Wrap Markdown preview, Diff context, Whitespace changes, Diagnostics, Inlay hints, Semantic highlighting). |
| `3` | `notifications` | **Notifications** | Real backend controls **only**: System notifications, Send test, Show session names, Needs your input, Failures, Tasks finished, In-app sound, In-app vibration. **Omit** unbacked toggles (`Quiet hours`, `Focus suppression`, separate APNs toggle). |
| `4` | `agents` | **Agents & Skills** | **No standalone "Prefer Sol" toggle.** Six Sticky Stack panels: **Matrix Skills** (`CowboyIntegrationSettings` directory, `/cowboy:<skill>`, routing source, `SKILL.md` URI/digest), **Review Skill Config** (`ReviewSkillConfigEditor`: tiers, quota conserve, avoid same family, explicit-only, max rounds), **Delegation Skill Config** (`DelegationSkillConfigEditor`: simple/standard/complex, quota threshold, max parallel, fallback, post-delivery review, keep in planner), **Agent Tools** (per-provider defaults + `CacheImpactMark` ⚡), **Context Rollover**, and **Super-agent**. |
| `5` | `providers` | **Providers & Accounts** | Two-level Sticky Stack cards (`L77`) per Provider (Catalog, versions/history, install/update/remove, OAuth/Device-code/API Key/Shared Browser, admission/pause, stop units, clear state, revocation/sign out). Preserves Claude Studio-only placement invariant (`D-10`, `T4.2b`). |
| `6` | `machines` | **Machines & Placement** | Two-level Sticky Stack cards per Machine (`RAM nn%` labelled meter per `L11`, Projects, Code intelligence, Component rollout, Drain, Refresh, Remove), Default machine, Reload active runtime (`L56`/`L65`). |
| `7` | `usage` | **Usage & Quotas** | Card order **Gemini → Claude → GPT** → others. Shared Controller-owned usage store note (strictly **zero** new upstream polling). Claude extra usage + reset eligibility query + reset now/schedule (`L65` confirm). Cache metrics, Customize layout (`Shift-J/K`), Usage history/logs. |
| `8` | `account` | **Account, Security & Diagnostics** | Identity, Passkeys, Session protection (`Re-verify`, `Lock on sleep`), Session capacity, CLI & ACP Devices, **3-scope Sign-out** (this device · other devices · everywhere, all `L65` confirmed), plus 5 two-level Sticky Stack **Diagnostics sub-cards**: **Runtime metrics & About**, **Session Maintenance**, **Telemetry Binding**, **Code Buffers**, and **Experiments**. |

### Operational Panel Wrapping Rule (`D-10`)

In Wave 4 (`T4.2a` and `T4.2b`), mount existing production operational controllers/panels (`CowboyIntegrationSettings`, `ReviewSkillConfigEditor`, `DelegationSkillConfigEditor`, `AgentToolsPanel`, `ContextRolloverPreferencesSection`, `SuperagentSettings`, `ProviderManagement`, `SubscriptionManagement`, `AccountControlsPanel`, `ProductPasskeysView`, `ProductSessionCapacityPanel`, `ProductDevicesPanel`, `SessionMaintenancePanel`, `TelemetryMutationPanel`, `CodeBufferCleanupPanel`, `ExperimentsPanel`) inside v4 `L55`/`L77` Sticky Stack two-level cards rather than rewriting complex OAuth, Passkey, telemetry-mutation, or rollout state machines from scratch.
