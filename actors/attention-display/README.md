# Pending request display

This view describes one request or counts a full snapshot of live request
IDs. It has no authority to track, grant, deny or answer requests. The host
supplies only visible labels and the first field name in the original
order. Supply a value only if it is an authorized display string. Never
send raw tool input, files, output or a question form. Rust retains forms,
input-cache limits and live request ownership. It maps malformed options
to rows missing the corresponding fields. Null question flags mean an
unknown request type. In repeated snapshots the last entry per ID wins.

The Rust fixtures at `8edf8adaf11139b78f34696292041023b14bc6a1`
use `components/session-rules/src/attention/input.rs::describe` and
`attention.rs::State::summary` over synthetic requests without forms.
They cover empty titles, missing fields, ignored values, newlines,
multibyte characters, both string bounds and replacing a known request
with an unknown one. Run `bash actors/dev.sh actors/attention-display`
in the pinned [Linux or Mac shell](../README.md) to compare the exact JSON
response bytes. Keep the Rust answer for incomplete or oversized input.
