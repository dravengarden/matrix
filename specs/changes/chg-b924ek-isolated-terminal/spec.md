# Owner browser terminal with a disposable process lifetime

## Goal

Give a recently verified owner a limited interactive shell without exposing worker authority or login state.

## Delta

### ADDED req-t4g3qb: Disposable browser terminal

A terminal requires explicit admission on both ends, a recent browser confirmation, and an eligible session owned by that person. Other clients cannot open or attach. Restrict the shell to private scratch space and packaged tools. Bound resources and lifetime independently of the connection. End the whole process tree on loss of authority or lease. Keep input and output volatile and never retry input or reopen automatically.

- Verified-by: manual:Exercise the packaged Machine in an isolated guest with a fake provider and inspect the transient unit after disconnect.

## Verification

Test admission, framing, isolation, expiry and end on both layouts before activation.
