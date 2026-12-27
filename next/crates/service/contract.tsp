namespace Service;

alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Body = Text<8192>;
alias Detail = Text<512>;
alias CreateTag = "create";
alias PromptTag = "prompt";
alias StopTag = "stop";
alias ApproveTag = "approve";
alias ListTag = "list";
alias HistoryTag = "history";
alias ReasonsTag = "reasons";
model Create { tag: CreateTag; operation: Id; session: Id; provider: Id; }
model Prompt { tag: PromptTag; operation: Id; session: Id; text: Body; }
model Stop { tag: StopTag; operation: Id; session: Id; prompt: Id; }
model Approve { tag: ApproveTag; operation: Id; session: Id; request: Id; option: Id; }
model ListSessions { tag: ListTag; }
model History { tag: HistoryTag; session: Id; }
model Reasons { tag: ReasonsTag; session: Id; }
union Request { Create, Prompt, Stop, Approve, ListSessions, History, Reasons }

alias ReadyTag = "ready";
alias UnknownTag = "unknown";
model Ready { tag: ReadyTag; }
model Unknown { tag: UnknownTag; link: Detail; }
union Start { Ready, Unknown }
model Summary { session: Id; provider: Id; start: Start; }
alias Sessions = List<Summary, 64>;

alias ApprovalTag = "approval";
alias QueuedTag = "queued";
model Approval { tag: ApprovalTag; request: Id; options: Options; }
alias Options = List<Id, 16>;
model Queued { tag: QueuedTag; }
union Wait { Approval, Queued, Unknown }
alias WaitingTag = "waiting";
alias DeliveredTag = "delivered";
alias KeptTag = "kept";
model Waiting { tag: WaitingTag; reason: Wait; }
model Delivered { tag: DeliveredTag; reply: Body; }
model Kept { tag: KeptTag; reason: Detail; }
union Visible { Waiting, Delivered, Kept }
model Entry { prompt: Id; text: Body; state: Visible; }
alias Entries = List<Entry, 32>;

alias AcceptedTag = "accepted";
alias ListingTag = "listing";
alias RecordTag = "record";
alias ErrorTag = "error";
model Accepted { tag: AcceptedTag; session: Id; operation: Id; start?: Start; }
model Listing { tag: ListingTag; sessions: Sessions; }
model RecordPage { tag: RecordTag; summary: Summary; items: Entries; }
model Problem { tag: ErrorTag; field: Detail; rule: Detail; value: Detail; }
union Response { Accepted, Listing, RecordPage, Problem }
model Contract { command: Request; state: Response; }
