# Transcript

Each stream belongs to one session and worker epoch. Bind both from the
authenticated connection. The link checks the machine, agent and launch
before passing the original text frame. The transcript checks frame kind,
session, epoch and sequence again. Keep rejected frames privately for
inspection. Do not log their contents.

## Transaction order

1. Call `install(tx)` in a ledger schema transaction. Use
   `Journal::write_with` for setup and buffering, `Journal::read_with` for
   snapshots and `Journal::commit_with` for a turn. The crate opens no connection.
2. On a snapshot or replay request, persist `Stream::observe(tx, last)`.
   On arrival call `receive(tx, raw)`, including on replay. A repeated
   sequence must have identical bytes. Keep the original on conflict.
   Buffering leaves the applied position unchanged.
3. Read `next(tx)` in a snapshot. Only the immediate successor is eligible.
   Evaluate outside the writer. Bind the resulting turn to the stream
   and sequence with a stable input ID. Actor input positions and worker
   sequence numbers have independent clocks.
4. For a new turn call `advance(tx, &event)` inside the same transaction
   as the input receipt, state and effects. Propagate every error to abort
   that transaction. A stale or repeated turn must skip this callback.
   A contiguous frame can also be received inside this transaction.
5. Send an acknowledgement only after successful commit. On an ambiguous
   answer read the committed position again. Never repeat an effect to
   reconstruct a missing answer.

## Reading

`position(tx)` returns three inclusive positions, initially zero. `through`
covers only commits with their effects. `received` includes any contiguous
buffer still awaiting processing. If `observed > received`, request replay
after `received`. Silence, a lower snapshot and a restart cannot clear a gap.

`page(tx, after, limit)` reads committed frames in ascending order from
one snapshot, excluding `after`. Start at zero and continue with the last
returned sequence on the same stream. Use a fresh authorized snapshot to
follow later commits. Pages contain up to 128 frames and normally up to
1 MiB of original text. A larger frame travels alone and intact. This is
a native storage API. A transport with a smaller limit must provide its own
bounded representation without discarding the original.

Bound the pending window to 8192 events and 64 MiB per stream. Reserve one
maximum frame for the next event. On exhaustion report the limit, keep the
observed high watermark with `observe`, and request replay as capacity
returns. Committing an event releases its pending capacity and retains its
full text. Nothing here evicts history, skips missing events or permits
a send.
