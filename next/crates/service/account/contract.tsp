namespace Account;
alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Count = Int<0, 9007199254740991>;
alias Body = Text<8192>;
alias Detail = Text<512>;
alias StatusTag = "status";
alias OpenTag = "open";
alias AdoptTag = "adopt";
alias BeginTag = "begin_login";
alias QueryTag = "login_status";
alias CancelTag = "cancel_login";
alias LoginCode = Text<4096>;
alias CodeTag = "submit_login_code";
alias ReleaseTag = "release";
alias HandoverTag = "handover";
alias BrakeSeenTag = "brake_seen";
model AccountStatus { tag: StatusTag; }
model OpenAccount { tag: OpenTag; number: Count; approval: Detail; }
model AdoptLogin { tag: AdoptTag; account_id: Id; generation: Count; request_id: Id; }
model BeginLogin { tag: BeginTag; operation: Id; }
model LoginStatus { tag: QueryTag; request_id?: Id; }
model CancelLogin { tag: CancelTag; request_id: Id; }
model SubmitLoginCode { tag: CodeTag; request_id: Id; code: LoginCode; }
model ReleaseHold { tag: ReleaseTag; id: Id; reason: Body; }
alias StepJson = NonBlankText<60000>;
model Handover { tag: HandoverTag; number: Count; step: StepJson; }
model BrakeSeen { tag: BrakeSeenTag; }
alias LogoutTag = "logout";
model Logout { tag: LogoutTag; operation: Id; generation: Count; }
union AccountCommand { Logout, AccountStatus, OpenAccount, AdoptLogin, BeginLogin, LoginStatus, CancelLogin, SubmitLoginCode, ReleaseHold, Handover, BrakeSeen }
alias Flag = Bool;
model AccountHold { id: Id; reason: Body; releasable: Flag; group?: Body; }
alias Holds = List<AccountHold, 1024>;
model LoginView { request_id: Id; generation: Count; state: Id; detail?: Detail; verification_url?: Body; user_code?: Detail; input_required?: Flag; expires_at_ms: Count; }
model AccountView { login?: LoginView; owner: Id; handover?: Count; import_gate?: Id; login_confirmed: Flag; brake_unseen: Flag; holds: Holds; }
model Contract { command: AccountCommand; state: AccountView; }
model TurnReading { read_ms: Count; total: Count; context_size?: Count; input?: Count; output?: Count; cached?: Count; reasoning?: Count; }
model ObservedTotals { turns: Count; measured: Count; hits_known: Count; input?: Count; output?: Count; cached?: Count; covered_input?: Count; }
model ObservedWindows { at: Count; today: ObservedTotals; day: ObservedTotals; week: ObservedTotals; month: ObservedTotals; }
alias Percentage = Int<0, 100>;
model Meter { used: Percentage; reset?: Count; }
model Limit { id: Id; name: Detail; used: Percentage; reset?: Count; minutes?: Count; }
alias Limits = List<Limit, 64>;
model Quota { read_ms: Count; short?: Meter; week?: Meter; limits?: Limits; }
model AccountReading { label: Id; since_ms?: Count; quota?: Quota; turn?: TurnReading; observed?: ObservedWindows; }
alias Readings = List<AccountReading, 1024>;
model SettingsSnapshot { about?: Detail; capacity?: CapacityRows; machines?: MachineRows; providers?: ProviderRows; usage?: Readings; }
alias Reasons = List<Detail, 1024>;
alias WaitingMachines = List<Id, 1024>;
model SignOut { waiting?: WaitingMachines; }
model ProviderRow { label: Id; provider: Id; primary: Flag; signed_in: Flag; generation: Count; holds: Reasons; release?: Holds; pending: Flag; can_login: Flag; can_logout: Flag; uncertain: Flag; sign_out?: SignOut; }
alias ProviderRows = List<ProviderRow, 1024>;
model MachineRow { machine: Id; connected: Flag; since_ms: Count; version?: Detail; generation?: Id; maximum?: Count; used: Count; }
alias MachineRows = List<MachineRow, 1024>;
alias Holders = List<Id, 65536>;
model CapacityRow { label: Id; machine: Id; maximum: Count; holders: Holders; }
alias CapacityRows = List<CapacityRow, 1024>;
model ExperimentRegistry { enabled: Flag; total: Count; }
model ExtensionInstall { operation_id: Id; version: Detail; digest: Id; }
model ExtensionRemoval { plan_id: Id; confirm_active_sessions: Flag; }
model ExtensionAction { target: Id; install?: ExtensionInstall; removal?: ExtensionRemoval; }
