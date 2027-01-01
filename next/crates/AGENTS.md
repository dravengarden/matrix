# The ledger is never blocked

A review treats a break of these rules as blocking.

- No network, file, compression, signing, sleep or wait for another task inside a ledger change, or under a lock that a command may need.
- A write is one short transaction. Whoever adds a ledger call names its upper bound. No read is without one.
- Pages, backup, erasure, search, reports and copies never hold up send, stop or approval: read in `read_with`, which has a snapshot of its own, and prepare before the write.
- Nothing on the network thread waits for the ledger or a lock: use `aside::Mutex`, not the one of std.
- Copies for read places are made after the commit and outside the turn. A slow or absent read place never slows the service.

`tools/ledger_calls.py` checks this in the gate; `tools/ledger-calls.txt` names each exception with its bound. `ledger/tests/load.rs` holds the limits (20 ms at p99, 100 ms at most). At run time `/healthz` names the longest wait, write and read under `ledger`.
