namespace Account;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Count = Int<0, 9007199254740991>;
alias Body = Text<8192>;
alias Detail = Text<512>;
alias StatusTag = "status";
alias OpenTag = "open";
alias LoginTag = "login";
alias ReleaseTag = "release";
alias HandoverTag = "handover";
alias BrakeSeenTag = "brake_seen";
model AccountStatus { tag: StatusTag; }
model OpenAccount { tag: OpenTag; number: Count; approval: Detail; }
model ConfirmLogin { tag: LoginTag; generation: Count; }
model ReleaseHold { tag: ReleaseTag; id: Id; reason: Body; }
alias StepJson = NonBlankText<60000>;
model Handover { tag: HandoverTag; number: Count; step: StepJson; }
model BrakeSeen { tag: BrakeSeenTag; }
union AccountCommand { AccountStatus, OpenAccount, ConfirmLogin, ReleaseHold, Handover, BrakeSeen }
alias Flag = Bool;
model AccountHold { id: Id; reason: Body; releasable: Flag; group?: Body; }
alias Holds = List<AccountHold, 1024>;
model AccountView { owner: Id; login_confirmed: Flag; brake_unseen: Flag; holds: Holds; }
model Contract { command: AccountCommand; state: AccountView; }
