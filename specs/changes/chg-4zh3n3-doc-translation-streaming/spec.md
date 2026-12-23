# Stream document translation over the Machine protocol

## Context

A Codex translation turn produces text for up to 90 s, but the reader sees
nothing until the whole batch is done. The collector already receives
`item/agentMessage/delta`; three layers then hide it:

- the collector prints one JSON object at the end;
- `run_plugin_command_settled` collects bounded stdout, and
  `decode_host_response` parses all of it as one JSON value;
- the only reply is one `PluginHostResponse`, after the turn, the settled
  process group and the final credential-generation check.

This change is a design. It covers the Machine protocol and the collector. The
browser API of the translation service is a separate change.

## Options & Trade-offs

- **New command and event (chosen).** An old Machine never receives the command,
  so no peer sees an unknown message.
- **A `stream` flag on `TranslatePortableBlocks`.** Its request is
  `deny_unknown_fields`: an old Machine would reject the frame.
- **Several `PluginHostResponse` messages per request.** The first one completes
  the Controller's waiter, so every other Plugin operation would be affected.
- **A new value for `"translation"` in the signed declaration.** Machines treat an
  unknown value as "no translation", so a new Plugin would stop batch translation
  on every old Machine. A separate field is ignored by them instead.
- **Unit-complete events only.** Simpler, but the first unit of a batch would still
  wait for its last word. The format below allows it as a fallback.

## Decision & Invariants

**Collector output.** A release declares `"translation_stream": "ndjson_v1"` beside
`"translation": "ephemeral_turn"`. It streams only when its input has
`"stream": "ndjson_v1"`; otherwise it prints today's single object. Streamed stdout
is one JSON object per line: any number of
`{"delta":{"id":"b3","seq":7,"text":"..."}}`, then exactly one
`{"result":{"translations":{...},"tokens_used":n}}`. The collector extracts the
text from the model's structured output with an incremental JSON string reader and
never emits a partial escape or code point.

**Machine.** Protocol N (the next free number when this is built) adds
`StreamPortableBlocks`, with the same request as `TranslatePortableBlocks`, and the
event `PortableTranslationDelta { request_id, seq, id, text }`. The Machine:

- reads stdout line by line only for this operation. `decode_host_response` and
  every other Plugin operation stay unchanged;
- accepts lines of at most 64 KiB, the existing 1 MiB of stdout, requested IDs only
  and increasing `seq`. A violation ends the turn as a started failure;
- merges deltas and sends at most one event per 50 ms, through a bounded buffer. If
  the connection is slow it drops deltas, never the result;
- still settles the process group, rechecks the credential generation, removes the
  private copy and sends one final `PluginHostResponse`, unchanged in form.

**Controller.** Only the `PluginHostResponse` completes the request. A delta is
routed to the pending request on the same connection and epoch, and is dropped if
there is none. It is provisional: it is never cached, counted as usage, quoted in a
note or shown as verified. The final reply passes the present validator and replaces
all provisional text. A gap in `seq` only discards that unit's provisional text.

**Unchanged.** The failover rule (a turn that may have run is never run again), the
cancel, wipe, fence and drain order, one translation per account and Machine, and
the timeouts of 90 s (Machine) and 120 s (Controller). A delta proves the turn
started. If the credential fence fails at the end, the deltas already shown are
withdrawn. Delta text is document text and is never logged.

## Migration / Compatibility

The Controller sends `StreamPortableBlocks` only if the Machine negotiated N and its
installed Codex release declares `translation_stream`. In all other cases it sends
today's batch command.

| Controller | Machine | Codex Plugin | Result |
| --- | --- | --- | --- |
| old | any | any | batch |
| new | old | old or new | batch; an old Machine ignores the new field |
| new | new | old | batch |
| new | new | new | stream |

Release order, each step safe to stop at:

1. **Controller on Hawk** with the reader for N, behind a Service setting that is
   off. It restarts the Controller.
2. **Machine component** on the hosts that translate. The default
   `doc_translation.machine_order` is `["ovh"]`, so the feature has no effect in
   production until OVH has it; Hawk and Falcon matter only when they are pinned or
   serve as fallback. OVH needs its own approval. Machine workers are not advanced.
3. **Codex Plugin**, with a new version, on the same hosts. Installing it also
   lets idle Codex sessions move to it under
   `plugins.auto_update_idle_sessions`; busy sessions keep their release.
4. **Turn the setting on.** Turning it off returns to batch without a release.

Rolling back any one component also returns to batch, because the choice is made per
request. The batch command and output stay until the oldest supported Machine speaks
N and no installed release lacks the stream; removing them is a later change.

The Claude Plugin, workers, launch and egress are not involved.

## Delta

No living requirement changes until this is built. The implementation then amends
req-9d4t6b (provisional text), req-9d4t6e (command, bounds and credential fence) and
req-9d4t6f (choice between stream and batch).

## Verification

Planned, with fakes only:

- wire tests for the version gate and for all four rows of the table;
- Machine tests for a split line, an oversized line, an unknown ID, an exit without
  a result, a wipe during a stream, and a slow connection;
- a Controller test that a late, foreign or old-epoch delta changes nothing and that
  no delta reaches the cache;
- collector tests for escapes and surrogate pairs split across deltas;
- a check that batch output is byte-identical for a request without `stream`.

Open question for the owner: whether first text a few seconds earlier justifies a
Machine release on OVH. Time to first delta and total turn time should be measured on
the real backend first; neither has been.
