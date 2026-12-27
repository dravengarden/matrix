# Crash recordings

Disposable guest, host 02e74dc3922948a73e0529daf150fd40747a4a50
with join 978ae1d66436c22401b1bf4cbd3c22fedbc382b2. Run the
real-program codex-frames suite with the Machine copy and release worker.
Only the ACP peer and account data are synthetic. Each line rewraps an
observed inner frame in its runtime envelope. Executable paths are normalized.
These are selected observations, not complete streams. core_command travels
to the Machine. Other frames travel from the Machine. Replays are retained.

* idle and busy kill the release worker with SIGKILL on an open Machine line.
  Both show the real epoch before the broker placeholder. The negative ACK
  answers HibernateSession, not DrainCrashedWorker.
* local-gap drops only the Unix stream. The same process returns Running
  with the same epoch.
* uncertain reports an ACP error during a turn. uncertain-inventory.json
  contains the individual worker from the next welcome. Its sequence belongs
  to the effect and differs from the event position.

A recording of a stalled session describes this build's behavior. It does
not prescribe the recovery action for later builds.
