# Settings read choices

This offline view supplies display choices alongside preferences. It cannot
change a setting, trigger renewal, enumerate identities, or start a collector.
Rust handles sign-in, scope, grouping, capability discovery and all stored
preferences. Supply only synthetic or already authorized display fields.
Use the [pinned shell](../README.md) and run
`bash actors/dev.sh actors/settings-reads` on Linux or Apple silicon.

One `about` snapshot gives the binding list in source order, registry rows,
identity groups by entry ID and ordered machine labels. The result is the
choices object for the About page. Plugin choices omit identity_id, while
an ungrouped registry entry has an explicit null. One `rollover` snapshot
gives provider labels and observed keepalive independence. Its result is
the provider list. The displayed defaults never select a policy. Rust keeps
the enclosing preference document. On input or output beyond 1 MiB, or
an incomplete snapshot, keep the Rust answer.

Successful replay events came from the Rust projection in
`components/server-runtime/src/server/preferences.rs` at
`8edf8adaf11139b78f34696292041023b14bc6a1`. A synthetic recorder ran
`build_rollover_provider_choices` with the original idle-minute functions
and the sorting, filtering and choice construction in `read_value` with
in-memory registry data. It selected the relevant result field and added
the contract tag. The byte checks include tied and missing ranks, retired
bindings, aliases, absent groups, repeated IDs, Unicode order and whitespace.
