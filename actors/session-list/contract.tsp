namespace SessionList;
alias Time = Int<0, 9007199254740991>;
alias Stamp = Int<-9007199254740991, 9007199254740991>;
alias TextValue = Text<1048576>;
alias Id = Text<4096>;
alias Flag = Bool;
alias Schedules = List<Stamp, 4096>;
alias Facts = List<Fact, 1>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }

enum Status { starting, running, busy, exited, crashed, interrupted }
enum WaitKind { start_turn, transient, stopped }
enum Action { reload }
model Lifecycle { status: Status; detail?: TextValue; }
model Offer {
  version: Id; digest: Id; when_idle: Flag; on_open: Flag; remaining_ms?: Time;
}
model Session {
  id: Id; title: TextValue; status: Status;
  pinned: Flag; failed: Flag; paused: Flag; schedules: Schedules;
  history?: TextValue; left_out_reason?: TextValue;
  resource_wait?: TextValue; resource_wait_kind?: WaitKind; resource_wait_action?: Action;
  last?: Lifecycle; generation: Id; updating: Flag; offer?: Offer;
}
alias Sessions = List<Session, 4096>;
alias Order = List<Id, 4096>;
model Fact { order: Order; sessions: Sessions; left_out: Rows; }

model Available {
  version: Id; digest: Id; when_idle?: Flag; automatic_at_ms?: Stamp; on_open?: Flag;
}
model Row {
  id: Id; startup_failed?: Flag; history_unavailable?: TextValue;
  title: TextValue; status: Status; paused: Flag; worker_pinned?: Flag;
  provider_update_available?: Available;
  resource_wait?: TextValue; resource_wait_kind?: WaitKind; resource_wait_action?: Action;
  next_schedule_ms?: Stamp;
}
alias Rows = List<Row, 8192>;
model Answer { sessions: Rows; }
