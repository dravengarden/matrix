# Pack operations

This module is disconnected. No route, startup hook or release is installed.
The host boundary is high risk under R1. Only Rust has access to the principal,
the authorized choices and their current eligibility. No reply permits an action.

## Using the contract

1. On an isolated Home, install the receipt table once through the existing
   ledger handle. Register a host-verified descriptor, component, actor prefix
   and allowed operation names. The registry starts empty.
2. Use the authenticated Rust authority for discovery, MCP and routing. A
   command union tag names an operation. The MCP tool selects that pair only.
   Ingress supplies the operation ID, time, redacted arguments and any allowed
   set. Build these from current policy, never from a Pack or an MCP body.
3. Pass a bounded executable for the exact verified component. The adapter
   gets an SDK transition with no prior state. Only the state field can carry
   an answer. Return absence only when no executable is installed. The adapter
   owns process isolation, memory and streaming byte limits.
4. An operation with an items list gets positions into the existing ordered
   set. A null choice keeps the current default, possibly none. The caller
   can put the selected item first without disturbing other positions.
   Any action still goes through the full Rust gate. Other commands return
   only data. Both kinds use the same route and reply journal.

The supported T1 subset is a tagged command union, closed objects, lists,
nullable types, constants, booleans and safe integers. A new query in this
subset needs a declaration, a rule and a host grant. A new source of facts
needs an authorized Rust reader. The first Pack and replay samples live in
`actors/call-ranking`. Only synthetic facts are used.

Each reply is a single Core row under a scoped operation hash. Repeating the
same immutable input (including the original time and choice identities)
rechecks rights and returns the committed winner. No turn creates effects.
Live ingress, retention, signing and rollout remain separate work.
