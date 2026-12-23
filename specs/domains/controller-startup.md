---
description: Read before changing what the Controller reads, checks or logs between its process start and the open listener.
---

# Controller startup

### req-7k2mqd: Controller startup reads the Session index from one state

With a file-backed SQLite Store, startup reads the parts of the Session
restore index and the check of all frozen policies side by side. It uses a
fixed number of main-pool connections, all opened before the first read as
opening one commits, and leaves the others for a writer. The
result counts only when `PRAGMA data_version` on a witness connection shows
that nothing was committed from before the first read to after the last. If
something was, or the pool is too small, startup reads the index again in one
snapshot on one connection. A failed read, or a policy that does not verify,
fails startup in both ways. PostgreSQL and every later caller keep the
sequential read.

The memory ceilings of all Sessions are restored from one read of the frozen
policies. Each row is still verified alone: a bad, missing or pending policy
refuses only its own Session, with the reason that its own read gives. A
Session that the batch cannot answer is read alone.

After the listener is open, the Controller logs one `startup phases` line with
the duration of each step in `phases_ms`, from the start of the process.

Source: `components/store/src/store/restore.rs`,
`components/store/src/store/sqlite/startup/index_reads.rs`,
`components/store/src/store/policy_profiles/fence/batch.rs`,
`components/server-runtime/src/server/startup_phases.rs`.

- Verified-by: `test:components/store/src/store/sqlite/startup/index_reads/tests.rs::both_reads_give_the_same_index`
- Verified-by: `test:components/store/src/store/sqlite/startup/index_reads/tests.rs::a_commit_during_the_reads_discards_them`
- Verified-by: `test:components/store/src/store/sqlite/startup/index_reads/tests.rs::a_writer_finds_a_connection_during_the_reads`
- Verified-by: `test:components/store/src/store/sqlite/startup/index_reads/tests.rs::any_failed_read_fails_the_index`
- Verified-by: `test:components/store/src/store/policy_profiles/fence/batch.rs::a_bad_row_refuses_only_its_own_session`
- Verified-by: `test:components/server-runtime/src/server/startup_phases.rs::each_phase_begins_where_the_last_one_ended`
