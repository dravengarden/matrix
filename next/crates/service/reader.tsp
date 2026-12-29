// Only the offline reader sees these records. They describe decisions made
// by the service, not commands a session Pack can accept from a caller.
alias Person = "person";
alias ReserveSteerTag = "reserve_steer";
model ReserveSteer { tag: ReserveSteerTag; by: Person; prompt: Key; }

// resume::Restart evaluates several steps and records one original input.
// The nested Start includes its tag, unlike an ordinary RestartGate.
model ColdResume { tag: ResumeTag; by: Person; now?: Key; start: Start; }
model ColdSubmit { tag: SubmitTag; front?: Flag; prompt: Submission; start: Start; after_stop?: QueueChoice; }
union NativeCommand { ReserveSteer, ColdResume, ColdSubmit }
