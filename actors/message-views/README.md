# Message and document read projections

Run `nix develop -c just check-actors actors/message-views`. No live caller.
Rust reads only rows the viewer may see, validates options and any message
or document ID, and enforces the outer time and byte limits. It supplies
one fact, with only block types, text and a scheduled time for queue
and draft messages. All delivery details and attachment data stay outside.
For documents supply an attachment count. Rust retains deletion filtering,
listing lookahead, access and cursor handling. Use `heading` for one
already selected listing row or `document` for a body window.

Give `queue` the complete ordered queue or draft snapshot for cursor lookup
and implicit page detection. Never trim a snapshot or text to fit the
contract. For unsupported inputs or a request or answer larger than 1 MiB
keep the existing Rust path. No rules here start, send or change anything.

The Rust test `agent_read_oracle_messages` exports the synthetic cases with
output capture disabled and verifies the checked file. The worker test
compares full serialized values and error strings, including the placement
of optional document fields after Rust removes attachments and body.
