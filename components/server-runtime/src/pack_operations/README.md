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

Selections wait up to 250 ms for the Pack. Absence, timeout, transport failure
or an invalid proposal keeps the Rust default after a fresh rights check.
The host logs the reason and stores no fallback receipt. A valid null choice
is a Pack answer and is journaled. Queries keep their 10-second deadline and
return errors on failure. Denials, conflicts and ledger errors always propagate.

The supported T1 subset is a tagged command union, closed objects, lists,
nullable types, constants, bounded text, booleans and safe integers. A new query in this
subset needs a declaration, a rule and a host grant. A new source of facts
needs an authorized Rust reader. The first Pack and replay samples live in
`actors/call-ranking`. Only synthetic facts are used.

## Before activation

- Replies accumulate without a retention limit. Rows contain a scoped hash
  but no owner or session identifier for deletion. Define retention and a
  way to remove the relevant replies when an owner or session is deleted.
- Retries must preserve the original time, ordered allowed set, facts and
  current position. Reusing an operation ID in the same scope and component
  with a new time or a changed allowed set produces an operation conflict.
  An exact replay still requires current rights. Live ingress must preserve
  those inputs or define new retry semantics before rollout.

No turn creates effects. Live ingress, signing and rollout are separate work.
