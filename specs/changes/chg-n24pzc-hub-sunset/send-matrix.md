# Direct prompt delivery test matrix

These tests exercise [req-hs7a03 and req-hs7a05](spec.md#added-req-hs7a03-an-uncertain-prompt-is-never-sent-again-by-matrix).
They use temporary SQLite Homes, fake admission and a fake transport. The
transport appends the command ID to a file and syncs it before acknowledging
the write. A frame count measures writes, not execution by a real worker.

## Process death

[The crash test](../../../components/server-runtime/src/server/session_actor/dispatch/direct/tests/crash.rs)
starts each case with the same item, message and effect in a fresh Home.
The parent requires SIGKILL, opens the same Home and submits the old effect
twice to the handler. Both probes must leave the full text, evidence and
frame count unchanged, with zero new admissions or starts. The fixture
stores the item before the first kill point.

| Last boundary reached | Kill points | State after reopening | Frames |
| --- | --- | --- | ---: |
| Before the effect commit | `before-intent` | No effect or command | 0 |
| Effect committed, before the attempt | `intent` | Prepared, no command | 0 |
| Attempt started, before the lane claim | `attempt` | WorkerLost, no command | 0 |
| Lane claimed, before and after preparation | `claimed`, `preparing`, `prepared` | Abandoned, no command | 0 |
| Command inserted inside the transaction | `marking` | Insert rolled back, lane claim survives | 0 |
| Command committed, before and during the gate | `marked`, `before-gate`, `checked`, `admitting` | Unknown, session held | 0 |
| Gate passed, immediately before the write | `admitted`, `before-write` | Unknown, session held | 0 |
| Frame synced or answer lost | `written`, `lost` | Unknown, session held | 1 |
| Transport reply, sender receipt, inside settlement | `reply`, `received`, `settling` | Unknown for all three reply cases | 1 or 0 |
| Settlement committed | `settled` | Recorded reply returned on both probes | 1 or 0 |
| Actor receives a written refusal | `before-return`, `returned` | Refusal retained. After commit the queue shows the full original text | 1 |

The four reply and settlement points each run three ways. Delivery and
worker refusal each write one frame. Expiry writes zero. A worker refusal
still counts as a start. Only expiry gives the start back. These combinations
give 29 process deaths. The lane records its claim separately from the sender
receipt. Restart abandons the claimed attempt even when a committed receipt
can answer a lookup.

[The actor test](../../../components/server-runtime/src/server/session_actor/dispatch/direct/tests.rs)
also takes a written refusal through the queue projection without a crash.
For a lost answer, a separate test requires a person's absence judgment and
a new message ID before the recovery draft can leave. Neither a restart nor
a return to the previous owner makes the old effect eligible again.

## Previous release

[The rollback test](../../../components/store/src/ledger_format_tests.rs)
uses the previous release's reader level 14 and a large, multiline prompt
stored as an Object. It exercises the reader check and reopens the same
Home. It does not install or run another binary.

| Case | Required result |
| --- | --- |
| Previous release still eligible | Its floor refuses the first direct mark. The current writer also refuses provisional 1039 even with a higher fake floor. |
| First mark and unknown command roll back together | Reader 14 can open the session ledger. The text matches byte for byte and there is no command. |
| First mark and unknown command commit together in the fake future writer | Reader 14 refuses before serving. Recording a lower mark cannot change that result. |
| Roll back to a reader that understands the mark | The original text and one command survive. The unknown outcome blocks another send. |

The sender skips its format write in test builds. The Store test exercises
that transaction separately with a test-only writer list. Before enabling
any writer, the previous release must already understand its format. No
test here authorizes a live format, starts a worker or exercises a network.
