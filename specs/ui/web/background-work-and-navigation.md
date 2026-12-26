---
description: Read before changing task summaries, reconnect reconciliation, background traffic or new-session navigation.
---

# Background work and navigation

### req-wb8d01: Background transfers yield to interactive traffic

Use passive same-origin download samples and browser network hints; do not send measurement traffic. Small or instant transfers do not establish throughput, and recovery uses hysteresis. Low-priority polls skip hidden/offline ticks, slow by four on constrained links and never overlap their own previous run; prefetch waits for visible unconstrained online state.

Source: `web/src/network/bandwidth.ts`.

- Verified-by: `test:web/src/network/bandwidth.test.ts::small or instant transfers say nothing about the link`
- Verified-by: `test:web/src/network/bandwidth.test.ts::a slow link becomes constrained only after a few samples`
- Verified-by: `test:web/src/network/bandwidth.test.ts::recovery needs a clear margin, so the condition does not flap`
- Verified-by: `test:web/src/network/bandwidth.test.ts::the browser's own hint wins when it has one`
- Verified-by: `test:web/src/network/bandwidth.test.ts::a low-priority poll never starts while its previous run is in flight`

### req-wb8d02: Background summaries retain exact identity and origin

Delegate projection uses task identity, compact preset, reason and working-first order. Command preview may omit setup but retains raw command and known exit. Origin links require a precise tool identity, never command-text inference.

Background membership requires an independent asynchronous lifetime; a foreground tool completion (including failure) remains a transcript result. Needs-you comes first, then active work (agents before calls), then finished work by finish time. Delivered, pending and unknown delivery failures are finished work, not human blockers. Only proven non-delivery or a human-only blocker pins a result; native and observed tasks report delivered with a live owner and never have undeliverable results. Retired native work is ended/interrupted; an ambiguous disconnected incarnation remains neutral. Acknowledgements for blockers that cease to qualify do not enter the warning tally. The background line is the left-aligned final item of the scrollable transcript, with its intrinsic height committed once so the bottom follow anchor and Prompt boundary remain stable. It shows individually ordered attention and running chips, only the latest finish within ten minutes, and a muted tally. It wraps to at most three Desktop or two Mobile lines; overflow names hidden running work. The line is hidden while idle. Presentation omission must not discard source command or exit evidence.

Source: `web/src/backgroundWorkModel.ts`, `web/src/tasks/backgroundAdmission.ts`, `web/src/backgroundLineModel.ts`.

- Verified-by: `test:web/src/backgroundWorkModel.test.ts::delegate projection uses task identity, compact preset, reason and working-first ordering`
- Verified-by: `test:web/src/backgroundWorkModel.test.ts::line keeps actor-required failures first and shows only the latest result`
- Verified-by: `test:web/src/backgroundWorkModel.test.ts::command preview skips setup but retains the raw command and known exit`
- Verified-by: `test:web/src/backgroundWorkModel.test.ts::origin links must identify one precise tool, never infer from command text`
- Verified-by: `test:web/src/backgroundPriority.test.ts::Antigravity retained sync success/failures are transcript only; confirmed async survives and preserves exit`
- Verified-by: `test:web/src/backgroundPriority.test.ts::active work precedes finished history, with agent tier first among active work`

### req-wb8d03: Elapsed and scheduled state rely on evidence

Completed calls remain reachable in Agents; their duration no longer ticks. Scheduled waits retain observed deadline; elapsed deadline is not evidence of completion. Aggregate counts are disjoint and quiet at zero.

Source: `web/src/backgroundWorkModel.ts`.

- Verified-by: `test:web/src/backgroundWorkModel.test.ts::completed calls remain reachable and duration never ticks`
- Verified-by: `test:web/src/backgroundWorkModel.test.ts::scheduled waits retain the observed deadline and never infer completion`
- Verified-by: `test:web/src/backgroundWorkModel.test.ts::aggregate counts are disjoint and quiet when zero`

### req-wb8d04: Reconnect reconciles exact children beyond the tail

Completion beyond reconnect tail still becomes Done; uncovered cached children are looked up individually. not_found is not finished. Select the highest observed sequence and fence older worker incarnations; superseded reconciliation publishes nothing.

Source: `web/src/backgroundTasks.ts`, `web/src/useBackgroundTasks.ts`.

- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T1 an offline completion beyond the reconnect tail shows Done`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T1/I6 uncovered cached children are looked up; not_found is never finished`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T5 the highest observedSeq is shown`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T6 a worker change fences older-incarnation snapshots`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::a superseded reconciliation publishes nothing`

### req-wb8d05: Background task attention does not fabricate terminal state

Not reporting is nonterminal and does not count as working; a managed call retains Working with Reconnecting badge when its Machine is away. Roll up nested attention so a collapsed group cannot hide a blocked child. The bar does not add legacy counts.

Source: `web/src/backgroundTaskSummaries.ts`, `web/src/backgroundWorkModel.ts`.

- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T13 Not reporting is non-terminal; Ended is terminal`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::T12 a call keeps Working with a Reconnecting badge while its Machine is away`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::the bar never counts a not-reporting row as working`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::nested attention rolls up so (+N) cannot hide a blocked child`
- Verified-by: `test:web/src/backgroundTasksReconcile.test.ts::the bar never adds the legacy background count`

### req-wb8d06: New session navigation precedes workspace readiness

Select the new session before the Machine finishes preparation or sessions broadcast arrives. A first message in flight drops setup form; a replaced session opens its continuation, not an unrelated first session. Mobile creation actions remain in non-overlay sheet footer.

Source: `web/src/app/AppDialogsHost.tsx`, `web/src/sessionSelection.ts`, `web/src/sessions/CreateSessionDialog.tsx`, `web/src/transcript/TranscriptEmptyViews.tsx`.

- Verified-by: `test:web/src/newSessionWorkspace.test.ts::new session navigation precedes Machine preparation completion`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::new session stays selected before the sessions broadcast arrives`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::a session with its first message on the way drops the setup form`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::a replaced session reopens its continuation, not the first session`
- Verified-by: `test:web/src/newSessionWorkspace.test.ts::mobile new session actions stay in the non-overlay sheet footer`

### req-etq43n: Durable Detach and device-local folding preserve surviving roots

Eligible same-owner ordinary descendants (spawned/delegated or forked)
fold under the surviving sidebar root (including the Server-resolved
Replace continuation), not merely immediate creation provenance. Use
bounded cycle protection, exclude managed/orchestrated/Trigger, closing
and trashed rows. Persist Detach through the scoped Controller writer and
broadcast it; cutting a root's own parent link preserves its subtree.
Hoist orphaned/cyclic or separately explicitly filed children to their
own row; an unplaced descendant follows its root's folder.

Inside a session, `matrix session new` uses the authenticated caller as
creator unless `--top-level` selects ordinary product creation. The owner
may use `matrix session attach CHILD PARENT` for independent same-owner
roots. That preference takes precedence over folder placement until
Detach and never conveys creator rights, watches or Trash membership.

One visual depth; collapsed by default, expanded parent IDs device-local
(`cowboy:session-children:expanded`), auto-expand when a selected child
opens and always include it past the cap. Order by live work/actionable
inputs, then interrupted/crashed or other attention, then idle/completed,
then failed first launches; stable creation order within a bucket.
Passive-only tasks are idle. Show at least five or all live/attention
children (whichever exceeds it), with Show more/fewer; no hidden active
counts. Expansion and presentation never change lineage, delete or stop.
Top-level drag/reorder must not mistake a child/overflow row for a root.

Source: `src/core/session_parent.rs`,
`web/src/sessions/sessionChildGroups.ts`,
`web/src/sessions/useSessionChildFold.ts`.

- Verified-by: `test:src/core/session_parent.rs::session_parent_settings_priority_and_live_projection`
- Verified-by: `test:src/core/session_parent.rs::replace_chain_rehomes_children_across_trash_and_purge_and_back_on_restore`
- Verified-by: `test:web/src/sessions/sessionChildGroups.test.ts::surviving roots flatten descendants, hoist orphans and cycles, and respect detach and folders`
- Verified-by: `test:web/src/sessions/sessionChildGroups.test.ts::stable buckets retain urgent and active children and reveal the selected idle child`
- Verified-by: `test:web/src/sessions/sessionChildGroups.test.ts::working children outrank newer errors, with stable recency ordering and distinct summary counts`
- Verified-by: `test:web/src/sessions/sessionChildGroups.test.ts::detaching a group preserves its own nested sub-sessions on both surfaces`

### req-qc4hfz: Folded-child attention stays actionable without waking parent

The watches read adds `child_inputs` for accessible eligible folded
descendants, even without an explicit watch. Same-owner/visibility/root
and explicit folder placement rules match sidebar grouping. Invalidate the
surviving root on input/request/revision changes without polling.
Merge watch inputs and child projections by exact child/kind/request
identity; use newest call approval revision, no double-counting attention.
Answer the actual child's permission/question/call, not the main agent.

A parent's input strip remembers dismissed keys by session; any new pending
key reopens it, while same keys stay collapsed after manual dismissal.
Attention navigation to a folded child can reveal/answer at the owning root
in place. Keep paint-only density and bounded height, preserving mobile
swipe continuity. No parent agent wake or write authority from grouping.

Source: `components/server-runtime/src/server/peer_notices/registry.rs`,
`web/src/delegation/DelegatedInputsStrip.tsx`, `web/src/sessionAttentionModel.ts`.

- Verified-by: `test:src/core/session_parent.rs::session_parent_pending_requests_and_call_approvals_wake_the_root_without_watches`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/registry.rs::folded_child_inputs_include_all_relations_without_open_watches`
- Verified-by: `test:components/server-runtime/src/server/peer_notices/registry.rs::delegated_watch_inputs_update_and_invalidate_the_parent_live`
- Verified-by: `test:web/src/delegation/delegatedInputs.test.ts::folded inputs merge with watches and retain the projected relation`
- Verified-by: `test:web/src/delegation/delegatedInputs.test.ts::the parent's action badge counts its executors' inputs`
