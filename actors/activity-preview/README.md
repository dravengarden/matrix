# Activity display

Run `bash actors/dev.sh actors/activity-preview` in the pinned
[Mac or Linux shell](../README.md). Offline only. No session, transcript,
watch, delivery receipt or permission is changed by an answer.

Rust selects an authorized window in increasing sequence order. Replace
every advisory update and uninteresting entry with one ignored event.
Preserve the number and order of entries. Supply only visible message text,
tool IDs and display titles. Never include prompt text, thoughts, tool
arguments or output. For a user echo supply only an opaque correlation ID
and the steering flag. A boundary is a lifecycle event or a context clear.
Other non-advisory updates have their own tag. Rust decides whether a
provider version may mark a row as following the answer.

- Preview uses the last 64 entries and at most 640 Unicode scalar values
  of message text. It shows up to 320 characters from the last nonblank
  line or a tool title.
- Summary needs the complete interval from the selected user echo to its
  first turn end. The echo index addresses the supplied array. Missing
  evidence or an intervening new prompt yields a null turn. Rust retains
  the original usage record and validates the interval. Never infer zero
  tool calls from a missing prefix.

The replay events are serialized Rust results at
`8edf8adaf11139b78f34696292041023b14bc6a1`. The recorder ran
`src/core/activity_preview.rs`, the body of `Hub::hot_turn_summary` from
`src/core/hub_peer_notice.rs` with in-memory envelopes, and the original
`FinalAssistantText::push` and `finish` in
`components/store/src/store/agent_api_operations/prompt_evidence.rs`.
Rust supplied the capability flag and omitted usage from the view.
Tests compare exact bytes, including empty results, IDs, anonymous tools,
steering, barriers and Unicode limits. Keep the native answer if either
body exceeds 1 MiB or a complete interval exceeds 4096 events.
