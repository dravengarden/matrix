namespace Session;

alias Key = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:/-", 256>;
alias Body = Text<65536>;
alias Count = Int<0, 9007199254740991>;
alias Flag = Bool;
alias Keys = List<Key, 128>;
alias Options = List<Key, 16>;
alias Digest = Token<"0123456789abcdef", "0123456789abcdef", 64>;

// Inputs are bound by the service to an authenticated caller and one actor.
enum Sender { person, agent }
model Submission { id: Key; text: Body; by: Sender; notify?: Key; }
model Provider { id: Key; digest: Digest; enabled: Flag; }
model Admission { held: Flag; spaced: Flag; brake: Flag; }
alias CreateTag = "create";
model Create { tag: CreateTag; session: Key; provider: Provider; admission: Admission; first?: Submission; }
alias SubmitTag = "submit";
model Submit { tag: SubmitTag; prompt: Submission; }
alias StartTag = "start";
model Start { tag: StartTag; admission: Admission; }
alias StopTag = "stop";
model Stop { tag: StopTag; prompt: Key; }
alias ResumeTag = "resume";
model Resume { tag: ResumeTag; by: Sender; }
alias AnswerTag = "approve";
model Approve { tag: AnswerTag; by: Sender; epoch: Count; sequence: Count; request: Key; option: Key; }
alias RestartTag = "restart";
model Restart { tag: RestartTag; restored: Flag; }
union Command { Create, Submit, Start, Stop, Resume, Approve, Restart }

model Source { session: Key; epoch: Count; sequence: Count; attempt_id: Key; }
alias EchoTag = "echo";
model Echo { tag: EchoTag; source: Source; }
alias FinishedTag = "finished";
model Finished { tag: FinishedTag; source: Source; text: Body; }
alias QuestionTag = "question";
model Question { tag: QuestionTag; source: Source; request: Key; text: Body; options: Options; }
alias ExitTag = "exit";
model Exit { tag: ExitTag; source: Source; }
union Worker { Echo, Finished, Question, Exit }

enum Location { waiting, delivered, kept }
model Prompt { submission: Submission; location: Location; check_original?: Flag; attempt_id?: Key; reason: Body; reply?: Body; }
enum Progress { closed, pending, confirmed, uncertain, refused }
model Decision { question: Question; answer_id?: Key; option?: Key; progress: Progress; reason: Body; }
model Notice { id: Key; target: Key; prompt: Key; text: Body; progress: Progress; reason: Body; }
alias Prompts = List<Prompt, 128>;
alias Decisions = List<Decision, 128>;
alias Notices = List<Notice, 128>;

// Temporary generated port for the session-core double. No text crosses it.
enum Phase { cold, starting, ready, writing, running, uncertain }
model Cursor {
  phase: Phase; queue: Keys; stopped: Flag; epoch: Count; through: Count; missing_until: Count;
  attempt_id?: Key; current?: Key; stop_id?: Key; starts: Count;
}
enum Operation { submit, start, stop, resume, written, not_written, uncertain, echo, finished, question, exit, restart, timeout }
model Step { operation: Operation; attempt_id: Key; item?: Key; source?: Source; }
model CoreCall { state: Cursor; step: Step; next: Key; admission?: Admission; }
enum Action { start_worker, write_prompt, stop }
enum Code { accepted, duplicate, held, spacing, brake, stopped, busy, limit, stale, gap, uncertain }
model CoreReply { state: Cursor; code: Code; action?: Action; }
model State {
  session: Key; provider: Provider; cursor: Cursor; prompts: Prompts; decisions: Decisions;
  notices: Notices; reason: Body; restored: Flag;
}
model Contract { state: State; command: Command; }

model StartPayload { session: Key; epoch: Count; attempt_id: Key; provider: Provider; }
model WritePayload { session: Key; epoch: Count; attempt_id: Key; prompt: Submission; }
model StopPayload { session: Key; epoch: Count; attempt_id: Key; running: Key; }
model NotifyPayload { session: Key; target: Key; prompt: Key; text: Body; }
