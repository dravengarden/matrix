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
3. Read `next(tx)` and `candidate(tx)` in one snapshot. Only the immediate
   successor is eligible. Evaluate outside the writer. The join binds the
   turn to this stream and frame with a stable input ID. For an echo,
   question, finished or exit accepted by the session, pass the candidate
   as `Source.sequence`. Never pass the Machine position to session-core.
4. For that turn call `advance_accepted(tx, &event, candidate)` in the
   same transaction as the receipt, state and effects. This records the
   session number alongside the Machine position. The number increases
   across worker replacements. A stale candidate aborts the commit.
   For a link-only frame use `advance(tx, &event)` without a number.
   Propagate every error. A duplicate or stale turn skips the callback.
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
returned Machine position (`Event::sequence`) on the same stream.
`Event::session_sequence` is present only for session events. Use a fresh authorized snapshot to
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

## Worker event ownership

Transcript is the only durable owner of worker frames and their positions.
On reconnect read the position here. The link needs no event collection.
Attempts and outcomes belong to the ledger. A gap or exhausted pending
window affects only its own stream.

For a valid worker envelope with an unknown event kind, log the position
without the payload. Use the same receive and replay path. Check
`Event::is_opaque()` on the stored successor before evaluation. Advance
such observations without a session number or effects. Their original
classification survives a decoder upgrade. Malformed known kinds and
duplicate fields are rejected. The temporary worker envelope decoder
tracks the link until machine-wire provides this operation.

## Finding work after restart

Before relying on a connected worker list, call
`streams(tx, Streams::Pending, 0, 128)` in a read snapshot. Use the last
entry's ordinal as the exclusive cursor until the page is empty. For
each entry, use `entry.stream()?` and drain `next` through the normal
turn transaction, even when the worker has disappeared. Recheck the
current position in that transaction. Restart each pass at zero so
earlier streams that gained events can be found again.

`Streams::All` includes settled streams and gaps. `Streams::Session(id)`
lists all epochs for one session. Each entry reports its positions and
`has_pending()` means there is contiguous work (`through < received`).
A gap alone needs replay. Ordinals follow first observation or receipt,
whichever created the stream. Development stores predating the index
have no recorded creation order, so installation indexes those streams
in session and epoch key order before assigning any new ordinals.
