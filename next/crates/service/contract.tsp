namespace Service;

alias Id = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-", 128>;
alias Count = Int<0, 9007199254740991>;
model PageCursor { position: Count; }
alias Body = Text<8192>;
alias PromptText = Text<262144>;
alias UploadDigest = Token<"0123456789abcdef","0123456789abcdef",64>;
enum UploadKind { image, file }
alias UploadName = NonBlankText<255>;
model UploadPart { `type`: UploadKind; digest: UploadDigest; name: UploadName; }
alias Attachments = List<UploadPart, 8>;
model UploadReceipt { digest: UploadDigest; bytes: Count; media: Detail; }
alias Detail = Text<512>;
// The service itself refuses more than 8192 characters, with a reason.
alias AnswerInput = Text<65536>;
alias CreateTag = "create";
alias PromptTag = "prompt";
alias StopTag = "stop";
alias ApproveTag = "approve";
alias CloseTag = "close";
alias ClosedTag = "closed";
alias LookupTag = "lookup";
alias ListTag = "list";
alias HistoryTag = "history";
alias ReasonsTag = "reasons";
model AgentRef { id: Id; revision: Count; }
alias LinkedSources = List<Id, 32>;
model LinkedSource { session: Id; before: Count; available: CallFlag; }
alias SourceRows = List<LinkedSource, 32>;
model LinkedView { sources: SourceRows; claimed: CallFlag; }
model Create { tag: CreateTag; title?: Title; agent?: AgentRef; sources?: LinkedSources; operation: Id; session: Id; provider: Id; project?: Id; first?: PromptText; `model`?: Detail; effort?: Detail; mode?: Id; }
alias StoppedQueue = List<Id, 128>;
enum QueueAction { send_all, drop }
model Editing { id: Id; token: Id; }
enum LeaseAction { acquire, renew, release }
model QueueLease { session: Id; editing: Editing; owner: Id; action: LeaseAction; }
model QueueView { prompts: StoppedQueue; editing?: Editing; }
model QueueChoice { action: QueueAction; prompts: StoppedQueue; }
alias OwnHolds = List<Id, 8>;
// What its author knew at the press, the same in every copy. `held`: Send &
// pause, only for a paused queue. `pause_mark`: the last hold they had seen.
// `own_holds`: the last ones they pressed themselves, answered or not.
model Prompt { tag: PromptTag; operation: Id; session: Id; text: PromptText; content?: Attachments; after_stop?: QueueChoice; front?: CallFlag; wrap?: DeliveryTarget; draft?: DraftMark; held?: CallFlag; pause_mark?: UploadDigest; own_holds?: OwnHolds; }
alias WithdrawTag = "withdraw";
model Withdraw { tag: WithdrawTag; operation: Id; session: Id; prompt: Id; to_draft?: CallFlag; }
alias ReplaceTag = "replace";
model Replace { tag: ReplaceTag; operation: Id; session: Id; prompt: Id; text: Body; }
alias ReorderTag = "reorder";
model Reorder { tag: ReorderTag; operation: Id; session: Id; expected: StoppedQueue; prompts: StoppedQueue; }
alias SendNowTag = "send_now";
model SendNow { tag: SendNowTag; operation: Id; session: Id; prompt: Id; wrap?: DeliveryTarget; }
alias ClearTag = "clear";
model Clear { tag: ClearTag; operation: Id; session: Id; expected: StoppedQueue; }
alias PauseTag = "pause";
model Pause { tag: PauseTag; operation: Id; session: Id; paused: CallFlag; pause_mark?: UploadDigest; }
alias ClearConversationTag = "clear_conversation";
model ClearConversation { tag: ClearConversationTag; operation: Id; session: Id; }
alias SaveDraftTag = "save_draft";
// One state of one draft. Another device cannot replace or send it unseen.
model DraftMark { id: Id; revision: Count; }
model MoveDraft { session: Id; to_session: Id; draft: DraftMark; operation: Id; }
enum DraftDelivery { back, front }
model DraftSchedule { fire_at_ms: Count; delivery: DraftDelivery; }
model TimeDraft { operation: Id; session: Id; draft?: DraftMark; text?: PromptText; content?: Attachments; schedule?: DraftSchedule; }
model SaveDraft { tag: SaveDraftTag; operation: Id; session: Id; text: PromptText; content?: Attachments; draft?: DraftMark; }
alias DropDraftTag = "drop_draft";
model DropDraft { tag: DropDraftTag; operation: Id; session: Id; draft: DraftMark; }
alias DraftsTag = "drafts";
model Drafts { tag: DraftsTag; session: Id; after?: PageCursor; expected?: Count; }
model Draft { id: Id; revision: Count; text: PromptText; content?: Attachments; schedule?: DraftSchedule; missed_in_trash?: CallFlag; }
alias DraftRows = List<Draft, 32>;
model DraftPage { tag: DraftsTag; session: Id; items: DraftRows; next?: PageCursor; }
model Stop { tag: StopTag; operation: Id; session: Id; prompt: Id; turn_only?: CallFlag; }
model Approve { tag: ApproveTag; operation: Id; session: Id; epoch: Count; sequence: Count; request: Id; option: Id; answer?: AnswerInput; position?: Count; }
model Close { tag: CloseTag; session: Id; operation: Id; }
model Closed { tag: ClosedTag; session: Id; operation: Id; }
union CloseResult { Closed, Accepted, Problem }
model Lookup { tag: LookupTag; session: Id; operation: Id; }
model ListSessions { tag: ListTag; after?: PageCursor; }
model History { tag: HistoryTag; session: Id; after?: PageCursor; }
model Reasons { tag: ReasonsTag; session: Id; after?: PageCursor; }
alias ResumeTag = "resume";
model Resume { tag: ResumeTag; operation: Id; session: Id; pause_mark?: UploadDigest; }
alias ReplyTag = "reply";
model ReadReply { tag: ReplyTag; session: Id; reference: Detail; offset: Count; }
model ReplyPage { tag: ReplyTag; session: Id; reference: Detail; offset: Count; text: Body; next: Count; }
alias ReevaluateTag = "reevaluate";
model Reevaluate { tag: ReevaluateTag; operation: Id; session: Id; input_id: Detail; }
alias DismissTag = "dismiss";
model Dismiss { tag: DismissTag; operation: Id; session: Id; input_id: Detail; }
alias EndWorkerTag = "end_worker";
model EndWorker { tag: EndWorkerTag; operation: Id; session: Id; attempt_id: Id; }
alias EndAnywayTag = "end_anyway";
model EndAnyway { tag: EndAnywayTag; operation: Id; session: Id; end_id: Id; }
alias SetOptionTag = "set_option";
alias OptionValue = Json<512>;
model SetOption { tag: SetOptionTag; operation: Id; session: Id; option: Id; `value`: OptionValue; }
alias RenameTag = "rename";
alias Title = NonBlankText<160>;
alias TrashTag = "trash";
model Trash { tag: TrashTag; operation: Id; session: Id; children?: CallFlag; }
alias RestoreTag = "restore";
alias RestoreShownTag = "restore_shown";
// Without a version it restores whatever is there. An undo names the move it takes back.
model Restore { tag: RestoreTag; operation: Id; session: Id; version?: Count; }
model RestoreShown { tag: RestoreShownTag; operation: Id; session: Id; }
model Rename { tag: RenameTag; operation: Id; session: Id; title: Title; }
alias InfoTag = "info";
model Info { tag: InfoTag; session: Id; }
model SessionInfo { tag: InfoTag; session: Id; machine?: Id; account: Id; source?: Body; directory?: Body; }
alias HibernateTag = "hibernate";
model AutoPolicy { enabled: CallFlag; revision: Count; }
model UpdateWish { source: Detail; target: Detail; epoch: Count; when_idle?: CallFlag; }
model UpdatePlan { source: Detail; target: Detail; epoch: Count; current: Detail; version: Detail; scheduled: CallFlag; }
model Hibernate { tag: HibernateTag; automatic?: AutoPolicy; update?: UpdateWish; reload?: CallFlag; operation: Id; session: Id; }
alias MuteTag = "mute";
model Mute { tag: MuteTag; operation: Id; session: Id; muted: CallFlag; }
alias ForkTag = "fork";
model Fork { tag: ForkTag; operation: Id; session: Id; source: Id; message?: Detail; target?: ForkTarget; }
model ForkTarget { agent?: AgentRef; before?: Count; provider?: Id; account?: Id; project?: Id; linked?: CallFlag; inherit?: CallFlag; `model`?: Detail; effort?: Detail; tree?: CopiedTree; }
// The worktree with which a copy begins: as it is, or at its last commit.
enum CopiedTree { whole, committed }
model Forked { session: Id; before: Count; }
union Request { Fork, ClearConversation, SaveDraft, DropDraft, Drafts, SendNow, Clear, Pause, Mute, Hibernate, Info, Trash, Restore, RestoreShown, Rename, SetOption, Steer, EndAnyway, EndWorker, Dismiss, Reevaluate, ReadReply, Resume, Create, Prompt, Withdraw, Replace, Reorder, Stop, Approve, Lookup, ListSessions, History, Reasons }

alias ReadyTag = "ready";
alias UnknownTag = "unknown";
model Ready { tag: ReadyTag; }
model Unknown { tag: UnknownTag; attempt_id: Id; link: Detail; reason?: Detail; }
alias HeldTag = "held";
alias PendingTag = "waiting";
alias StartingTag = "starting";
alias RefusedTag = "refused";
alias HeldReason = NonBlankText<512>;
model Held { tag: HeldTag; reason: HeldReason; }
model Pending { tag: PendingTag; reason: HeldReason; }
model Starting { tag: StartingTag; attempt_id: Id; reason: HeldReason; }
model Refused { tag: RefusedTag; reason: HeldReason; }
union Start { Ready, Unknown, Held, Pending, Starting, Refused }
enum IssueState { waiting, held }
model InputIssue { input_id: Detail; state: IssueState; reason: HeldReason; }
enum WorkerState { available, ending, ended, `unknown` }
model WorkerView { attempt_id: Id; state: WorkerState; reason?: Detail; }
alias TranscriptLimit = Int<1, 128>;
model TranscriptAsk { session: Id; before?: Count; after?: Count; limit?: TranscriptLimit; }
alias FrameText = Text<33554432>;
model Event { card?: PinMeta; position: Count; prompt?: Id; answer?: AnswerInput; frame: FrameText; }
alias Events = List<Event, 128>;
model Transcript { events: Events; first: Count; last: Count; }
// What is said in a conversation, newest first. "before" goes on where a
// part of a very long one ended.
alias SearchText = NonBlankText<256>;
model TranscriptSearch { session: Id; text: SearchText; before?: Count; }
enum FoundBy { session, notice }
model FoundMessage { position: Count; person: CallFlag; by?: FoundBy; text: Detail; }
alias FoundMessages = List<FoundMessage, 30>;
model SearchResult { found: FoundMessages; before?: Count; }
// The open conversation as it grows: one line for every change, with the
// frames after "after" and the state of the messages when that changed.
model FollowAsk { session: Id; after: Count; finished?: Count; }
model Followed { page: Transcript; record?: RecordPage; order?: Count; }
alias FileQuery = Text<256>;
model FilesAsk { session: Id; query: FileQuery; }
alias FileName = NonBlankText<1024>;
alias FileNames = List<FileName, 20>;
model Files { files: FileNames; }
alias FilePath = Text<1024>;
model TreeAsk { session: Id; path: FilePath; }
model TreeEntry { name: FileName; directory: CallFlag; }
alias TreeEntries = List<TreeEntry, 500>;
model Tree { entries: TreeEntries; truncated: CallFlag; }
model FileAsk { session: Id; path: FileName; offset?: Count; revision?: Detail; }
alias FileText = Text<524288>;
model FilePart { size: Count; revision: Detail; text: FileText; media?: Detail; binary?: CallFlag; limited?: CallFlag; next?: Count; }
alias GitParents = List<UploadDigest, 64>;
model CommitRow { oid: UploadDigest; parents: GitParents; author: FilePath; date: Detail; subject: Body; }
alias CommitRows = List<CommitRow, 64>;
model ExplainAsk { session: Id; reuse?: Id; }
model ExplainPoint { message?: Detail; reuse?: Id; }
alias ResourceName = NonBlankText<256>;
alias ResourceNumber = NonBlankText<24>;
alias ResourceFilter = NonBlankText<64>;
alias ResourcePage = Int<1,1000>;
model ExtensionResource {
  plugin: ResourceName; version: ResourceName; digest: ResourceName; remote: ResourceName; view: ResourceName;
  item?: ResourceNumber; filter?: ResourceFilter; page: ResourcePage;
}
model ExtensionAsk { session: Id; resource?: ExtensionResource; }
alias PullName = NonBlankText<201>;
alias PullAccount = NonBlankText<100>;
alias PullRelation = NonBlankText<32>;
alias PullState = NonBlankText<16>;
model PullQuery { relation: PullRelation; state: PullState; current: CallFlag; account?: PullAccount; }
model PullRead { repository_id?: ResourceNumber; revision?: ResourceName; repository?: PullName; }
model PullAsk { session: Id; resource: ExtensionResource; discovery?: PullQuery; review?: PullRead; }
model LogAsk { session: Id; after?: UploadDigest; }
model WorktreeHead { path: FileName; head: UploadDigest; branch?: FileName; }
alias WorktreeHeads = List<WorktreeHead, 500>;
model LogPage { worktrees?: WorktreeHeads; commits: CommitRows; truncated: CallFlag; head: UploadDigest; branch?: FileName; }
model CommitAsk { session: Id; oid: UploadDigest; }
model CommitPath { path: FileName; status: ChangeStatus; }
alias CommitPaths = List<CommitPath, 500>;
model CommitInfo { oid: UploadDigest; parents: GitParents; author: FilePath; email: FilePath; date: Detail; message: PromptText; files: CommitPaths; truncated: CallFlag; }
model PatchAsk { session: Id; oid: UploadDigest; path: FileName; }
model ChangesAsk { session: Id; base: CallFlag; }
enum ChangeStatus { modified, added, deleted, renamed, untracked, conflicted }
model Change { path: FileName; old?: FileName; status: ChangeStatus; added?: Count; removed?: Count; mark: Id; }
alias ChangeEntries = List<Change, 500>;
model Changes { entries: ChangeEntries; truncated: CallFlag; hidden: Count; base: CallFlag; revision: Id; }
model DiffAsk { session: Id; path: FileName; old?: FileName; base: CallFlag; context: Count; whitespace: CallFlag; }
model FileDiff { text: FileText; limited: CallFlag; mark: Id; }
// Folders of the session list. One person has one arrangement on all devices.
alias FolderName = NonBlankText<320>;
alias FolderProject = NonBlankText<255>;
enum DefaultField { project, machine, runtime_machine, default_agent_id, provider, preset, review_directory, language_servers }
alias DefaultText = NonBlankText<1024>;
model FolderSetting { field: DefaultField; value?: DefaultText; }
alias FolderSettings = List<FolderSetting, 8>;
alias InheritedFields = List<DefaultField, 8>;
alias SidebarDetachTag = "sidebar_detach";
model SidebarDetach { tag: SidebarDetachTag; session: Id; detached: CallFlag; }
alias FolderDefaultsTag = "defaults";
model FolderDefaults { tag: FolderDefaultsTag; id: Id; values: FolderSettings; inherit: InheritedFields; }
model Folder { trashed_ms?: Count; trash_batch?: Id; id: Id; name: FolderName; parent?: Id; project?: FolderProject; defaults?: FolderSettings; }
alias FolderList = List<Folder, 256>;
alias FolderIds = List<Id, 256>;
model FolderPlace { session: Id; folder?: Id; }
alias FolderPlaces = List<FolderPlace, 4096>;
alias RowKey = NonBlankText<512>;
alias RowKeys = List<RowKey, 4096>;
alias PlacedSessions = List<Id, 4096>;
alias LibraryDraftId = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-", 128>;
model LiftedDraft { id: LibraryDraftId; revision: Count; metadata_revision: Count; }
alias LiftedDrafts = List<LiftedDraft, 4096>;
model Folders { lifted_drafts?: LiftedDrafts; detached?: PlacedSessions; revision: Count; folders: FolderList; places: FolderPlaces; sessions: RowKeys; rows: RowKeys; }
alias FolderCreateTag = "create";
model FolderCreate { tag: FolderCreateTag; id: Id; name: FolderName; parent?: Id; project?: FolderProject; defaults?: FolderSettings; }
alias FolderRenameTag = "rename";
model FolderRename { tag: FolderRenameTag; id: Id; name: FolderName; }
alias FolderMoveTag = "move";
model FolderMove { tag: FolderMoveTag; id: Id; parent?: Id; }
alias FolderSortTag = "sort";
model FolderSort { tag: FolderSortTag; parent?: Id; order: FolderIds; }
alias FolderBindTag = "bind";
model FolderBind { tag: FolderBindTag; id: Id; project?: FolderProject; }
alias FolderFileTag = "file";
model FolderFile { tag: FolderFileTag; sessions: PlacedSessions; folder?: Id; }
alias FolderRemoveTag = "remove";
model FolderRemove { tag: FolderRemoveTag; id: Id; }
// named: the order holds only some. In the list of sessions they change places
// among themselves, in the list of rows they go first. The rest stays as it is.
alias SortSessionsTag = "sort_sessions";
model SortSessions { tag: SortSessionsTag; order: RowKeys; named?: CallFlag; }
alias SortRowsTag = "sort_rows";
model SortRows { tag: SortRowsTag; order: RowKeys; named?: CallFlag; }
alias FolderTrashTag = "folder_trash";
model FolderTrash { tag: FolderTrashTag; id: Id; revision: Count; only?: CallFlag; }
alias FolderRestoreTag = "folder_restore";
model FolderRestore { tag: FolderRestoreTag; id: Id; revision: Count; receipt?: Id; }
union FolderChange { FolderTrash, FolderRestore, SidebarDetach, FolderDefaults, FolderCreate, FolderRename, FolderMove, FolderSort, FolderBind, FolderFile, FolderRemove, SortSessions, SortRows }
model FolderAsk { operation: Id; change: FolderChange; }
// Permanent deletion from Trash, for the signed-in person only. The plan names every
// session, also those that another one started, each with the number of the move to
// the Trash and the number of its whole content that the person saw. Anything else in it refuses the whole plan.
model TrashItem { session: Id; version: Count; content: Count; }
alias TrashItems = List<TrashItem, 1000>;
model TrashDraft { id: Id; revision: Count; trashed_ms: Count; }
alias TrashDrafts = List<TrashDraft, 500>;
model TrashFolder { id: Id; batch: Id; trashed_ms: Count; }
alias TrashFolders = List<TrashFolder, 256>;
model FolderPlan { revision: Count; items: TrashFolders; }
alias EraseTag = "erase";
model Erase { tag: EraseTag; operation: Id; sessions: TrashItems; drafts?: TrashDrafts; folders?: FolderPlan; }
// What became of a plan. One that did not arrive until now never will.
alias ErasedTag = "erased";
model Erased { tag: ErasedTag; operation: Id; }
alias KeepForTag = "keep_for";
model KeepFor { tag: KeepForTag; operation: Id; revision: Count; days: Count; }
alias GoneTag = "gone";
model Gone { tag: GoneTag; sessions: PlacedSessions; }
union TrashAsk { Erase, Erased, KeepFor, Gone }
// A deleted session. A copy still shows the part it began with.
model GoneItem { session: Id; archived: CallFlag; forked?: Forked; }
alias GoneItems = List<GoneItem, 4096>;
model KeptItem { session: Id; reason: Detail; }
alias KeptItems = List<KeptItem, 1000>;
model DraftGone { id: Id; revision: Count; }
alias DraftsGone = List<DraftGone, 500>;
model Retention { revision: Count; days: Count; }
model TrashState { done?: CallFlag; gone: GoneItems; drafts?: DraftsGone; kept: KeptItems; retention?: Retention; }
// `age_ms` comes with a beat when the state shown is not the one of now.
model Notice { session?: Id; library?: CallFlag; beat?: CallFlag; order?: Count; age_ms?: Count; }
enum Activity { idle, busy, starting, stopping }
model UsageContext { used: Count; size: Count; observed_at_ms?: Count; }
alias SessionOptions = Json<8192>;
enum CallPurpose { task, review }
enum CallState { open, finished, failed, stopped, unclear, needs_person }
enum CallNotice { none, owed, queued, dropped }
alias CallFlag = Bool;
model CallStart { risk?: Id; reason?: Detail; preset?: Id; provider: Id; account?: Id; project?: Id; purpose: CallPurpose; title: Detail; text: Body; commit?: Id; base?: Id; }
model ReviewStart { session: Id; operation: Id; request: CallStart; }
model ReviewRead { session: Id; before?: Count; result?: CallResult; }
enum HandoffAction { read, stage, send, resume }
model Handoff { session: Id; action: HandoffAction; revision?: Count; operation?: Id; text?: PromptText; target?: ForkTarget; machine?: Id; sources?: LinkedSources; draft?: DraftMark; }
model HandoffView { available: LinkedSources; revision: Count; applied: Count; target?: ForkTarget; machine?: Id; sources: LinkedSources; operation?: Id; destination?: Id; resumed: CallFlag; }
model WorkRead { session: Id; }
// What the sessions that this one started or asked are doing, and what they
// ask the person. "children" are the rows that the page folds below it. An
// input without a frame is too large to show here: open its session.
alias AskedSessions = List<Id, 128>;
model DelegatedAsk { session: Id; children: AskedSessions; }
model DelegatedWatch { child: Id; prompt: Id; created: CallFlag; running: CallFlag; offline: CallFlag; started: Count; task?: Id; idle_told?: Count; }
alias DelegatedWatches = List<DelegatedWatch, 256>;
model DelegatedInput { child: Id; request: Id; position: Count; since: Count; frame?: FrameText; }
alias DelegatedInputs = List<DelegatedInput, 64>;
model Delegated { watches: DelegatedWatches; inputs: DelegatedInputs; }
model SideExchange { question: AnswerInput; answer: PromptText; }
alias SideHistory = List<SideExchange, 64>;
model SideAsk { session: Id; operation: Id; worker: Detail; question: AnswerInput; history?: SideHistory; }
model SideControl { session: Id; operation: Id; worker: Detail; discard: CallFlag; }
model SideRead { session: Id; operation?: Id; }
enum SideState { ready, pending, answered, refused, unclear }
model SideReply { state: SideState; worker?: Detail; operation?: Id; question?: AnswerInput; answer?: PromptText; streaming?: CallFlag; multi_turn?: CallFlag; cancel?: CallFlag; status?: Detail; partial?: PromptText; cancelled?: CallFlag; synthetic?: CallFlag; }
model WorkStop { session: Id; operation: Id; worker: Detail; position: Count; slot: Count; }
enum WorkKind { tool, terminal, subagent }
enum WorkStatus { queued, starting, running, waiting_input, stopping }
model WorkRow { kind: WorkKind; status: WorkStatus; position: Count; slot: Count; title: Detail; changed: Count; fresh: CallFlag; stop: CallFlag; }
alias WorkRows = List<WorkRow, 256>;
model WorkList { worker: Detail; position: Count; background?: Count; rows: WorkRows; truncated: CallFlag; }
model CallContinue { call: Id; text: Body; }
model CallGet { call: Id; }
model CallList { after?: Count; }
model CallResult { call: Id; offset?: Count; chars?: Count; }
model CallCancel { call: Id; }
alias CallDomain = "calls";
model CallReceipt { domain: CallDomain; operation: Id; }
model Call { call: Id; child: Id; purpose: CallPurpose; state: CallState; reason?: Detail; approval_waiting: CallFlag; created_ms?: Count; ended_ms?: Count; error?: Id; }
model CallPage { calls: Calls; next?: Count; }
alias Calls = List<Call, 64>;
/** `earlier`: messages before the answer that are not part of it. */
model CallText { text: Body; next?: Count; state?: CallState; earlier?: Count; }
model SelectionRequest {
  task?: Id; root?: FileName; base?: UploadDigest; files: SelectedPaths; focus?: Body;
  provider?: Id; notify?: CallFlag; risk?: Id; title?: Detail;
}
alias SelectedPaths = List<FileName, 1>;
model CapturedSelection { path: FileName; blob: UploadDigest; base: UploadDigest; commit: UploadDigest; }
model ReviewSelection { task: Id; captured: CapturedSelection; }
model FileBlobAsk { session: Id; path: FileName; }
model FileBlob { path: FileName; oid: UploadDigest; }
model ReviewFinding { severity: Id; file: FileName; line_start: Count; line_end: Count; title: Detail; body: Body; }
alias ReviewFindings = List<ReviewFinding, 64>;
model ReviewCompletion { review_complete: CallFlag; verdict: Id; summary: Body; findings: ReviewFindings; }
model CallView { preset?: Id; selection?: ReviewSelection; id: Id; purpose: CallPurpose; state: CallState; notice: CallNotice; notice_reason?: Detail; error?: Id; }
model CallOrigin { call: Id; child: Id; }
alias SteerTag = "steer";
model DeliveryTarget { worker_epoch: Detail; turn_id: Detail; }
enum SourceKind { queued, draft }
model SteerSource { kind: SourceKind; id: Id; revision?: Count; }
model Steer { tag: SteerTag; consume_source?: SteerSource; operation: Id; session: Id; prompt: Id; text: Body; checkpoint?: CallFlag; target?: DeliveryTarget; }
model SteerTarget { prompt: Id; checkpoint?: CallFlag; target?: DeliveryTarget; }
/** A person can start the session again: now, after the release of its account, or it is under way. */
enum Again { offered, held, going }
/** Why its account is on hold. The page says by them what a person does first. */
alias HoldReasons = List<Detail, 16>;
enum SteerState { waiting, sending, taken, not_delivered, unclear }
/** `from_session` as in Entry. */
model SteerView { operation: Id; text: Body; state: SteerState; reason?: Detail; from_session?: Id; }
alias Steers = List<SteerView, 128>;
model Watching { count: Count; oldest: Count; inputs?: Count; }
model SplitPlace { runtime: Id; files: Id; }
/** How the last run of a session ended, if it is neither rest nor a finished turn. */
enum Broken { interrupted, failed_start }
/** A Provider release switch under way. An empty `from` is not known any more. */
model Updating { source: Detail; target: Detail; automatic: CallFlag; since: Count; }
/** The file that an agent asked last to show. A higher revision is a new wish. */
model ShownFile { path: FileName; line?: Count; revision: Count; }
// Calls that wait until the owner allows their preset once.
model CallAsk { id: Id; agent: Id; purpose: Id; summary: Detail; preset: Id; }
alias AskRows = List<CallAsk, 8>;
alias AskIds = List<Id, 32>;
model CallAsks { items: AskRows; ids: AskIds; revision: Count; until_ms: Count; }
enum AskDecision { once, decline }
model PersonDecision { session: Id; decision: AskDecision; presented: AskIds; }
model Summary { shown?: ShownFile; call_asks?: CallAsks; task?: Id; passive?: Count; broken?: Broken; updating?: Updating; split_place?: SplitPlace; background?: Count; watching?: Watching; review_model?: Id; order?: Count; automation?: Detail; automation_state?: Id; trash_root?: Count; trash_kept?: CallFlag; trash_kept_reason?: Detail; trash_version?: Count; trash_content?: Count; trash_waited_ms?: Count; policy_revision?: Count; memory_notice?: Detail; automatic?: AutoPolicy; agent?: AgentRef; update?: UpdatePlan; login_scope?: Id; handoff_version?: Count; fork_account?: Id; continued_from?: Id; handoff_resumed?: CallFlag; parent?: Id; call?: CallView; calls_open?: Count; steer?: SteerTarget; wrap?: DeliveryTarget; options?: SessionOptions; mode?: Id; trashed_ms?: Count; files?: CallFlag; tree?: CallFlag; folder?: FileName; changes?: CallFlag; repository?: CallFlag; extensions?: CallFlag; installs?: Count; pulls?: CallFlag; worktree?: FileName; calls?: CallFlag; commands?: Count; muted?: CallFlag; forked?: Forked; paused?: CallFlag; drafts?: Count; clear?: CallFlag; again?: Again; holds?: HoldReasons; title: Detail; created_ms: Count; changed_ms: Count; last: Count; activity: Activity; approvals: Count; questions: Count; queued: Count; context?: UsageContext; session: Id; provider: Id; project?: Id; start: Start; issue?: InputIssue; worker?: WorkerView; }
alias Sessions = List<Summary, 200>;

alias ApprovalTag = "approval";
alias QueuedTag = "queued";
model Approval { tag: ApprovalTag; epoch: Count; sequence: Count; request: Id; question: Body; reference?: Detail; options: Options; }
alias Options = List<Id, 16>;
model Queued { tag: QueuedTag; }
alias UnavailableTag = "unavailable";
model Unavailable { tag: UnavailableTag; reason: Detail; }
union Wait { Approval, Queued, Unknown, Unavailable }
alias WaitingTag = "waiting";
alias DeliveredTag = "delivered";
alias KeptTag = "kept";
model Waiting { tag: WaitingTag; reason: Wait; }
model Delivered { tag: DeliveredTag; reply: Body; reference?: Detail; }
model Kept { tag: KeptTag; reason: Detail; }
alias SendingTag = "sending";
alias RunningTag = "running";
alias EndedTag = "ended";
model Sending { tag: SendingTag; attempt_id: Id; }
model Running { tag: RunningTag; approval?: Approval; }
model Ended { tag: EndedTag; reason: HeldReason; }
union Visible { Held, Waiting, Delivered, Kept, Sending, Running, Ended, Unknown }
/** `from_session` is the session that sent the message, one of the same person. */
model Entry { origin?: CallOrigin; from_session?: Id; steers?: Steers; prompt: Id; text: PromptText; content?: Attachments; state: Visible; moved?: CallFlag; }
alias Entries = List<Entry, 32>;

alias AcceptedTag = "accepted";
alias ListingTag = "listing";
alias RecordTag = "record";
alias ErrorTag = "error";
model Accepted { tag: AcceptedTag; session: Id; operation: Id; start?: Start; stopping?: Detail; }
model Listing { tag: ListingTag; sessions: Sessions; next?: PageCursor; }
model RecordPage { tag: RecordTag; summary: Summary; items: Entries; next?: PageCursor; stopped_queue?: QueueView; queue?: QueueView; pause_mark?: UploadDigest; }
model Problem { tag: ErrorTag; field: Detail; rule: Detail; value: Detail; }
alias LookupResultTag = "lookup_result";
model LookupResult { tag: LookupResultTag; operation: Id; record: RecordPage; not_written?: Detail; }
alias StoredTag = "stored";
model Stored { tag: StoredTag; session: Id; operation: Id; trash_version?: Count; }
union Response { SessionInfo, DraftPage, Stored, ReplyPage, Accepted, LookupResult, Listing, RecordPage, Problem }
model Contract { command: Request; state: Response; }
model PinMessage { session: Id; first: Count; last: Count; }
model PinRead { id: Id; }
model Presentation { path: FileName; revision: Detail; summary?: Body; agent_title: CallFlag; feedback: CallFlag; }
model PinMeta { presentation?: Presentation; unpinned?: CallFlag; id: Id; session: Id; first: Count; last: Count; digest: UploadDigest; title: Detail; created: Count; }
model PinDetail { doc: PinMeta; text: PromptText; }
alias PinRows = List<PinMeta, 128>;
model PinList { docs: PinRows; }

// Passive link policy. Equal bounds select a fixed level.
alias LinkLevel = Int<0, 2>;
model LinkBounds { min?: LinkLevel; max?: LinkLevel; }
alias LinkTimeout = Int<1000, 60000>;
model LinkStep { frames: TranscriptLimit; timeout_ms: LinkTimeout; }
model LinkTable {
  min: LinkLevel; max: LinkLevel;
  weak: LinkStep; ordinary: LinkStep; fast: LinkStep;
  weak_ms: Count; fast_ms: Count; weak_bps: Count; fast_bps: Count;
}
model DocumentRead { trashed: CallFlag; before?: Count; }
model DocumentList { docs: PinRows; before?: Count; }

alias ChildNames = List<Detail, 200>;
model ChildLookup { session: Id; ids: ChildNames; }
model ChildRead { session: Id; child: Detail; before?: Count; after?: Count; }
model ChildEvent { position: Count; changed: Count; worker: Detail; sequence: Count; data: FrameText; }
alias ChildEvents = List<ChildEvent, 200>;
model ChildPage { events: ChildEvents; more: CallFlag; }
model PersonStop { session: Id; call: Id; operation: Id; }
alias VisibilityIds = List<Id, 100>;
model VisibilityRead { session: Id; call_ids: VisibilityIds; }
model PersonDismiss { session: Id; operation: Id; call_ids: VisibilityIds; dismissed: CallFlag; }
model VisibilityResult { call_ids: VisibilityIds; }

enum DeliveryMode { steer, tool_boundary, next_turn }
model DeliveryPolicy { mode: DeliveryMode; revision: Count; }
model PolicyRequest { session: Id; policy?: DeliveryPolicy; }
alias DraftIds = List<Id, 100>;
model DraftOrder { session: Id; expected: Count; order: DraftIds; }
// A fixed-rate interval of zero is manual, unless a cron expression with its
// IANA time zone stands beside it. A zero window skips missed slots.
model AutomationPlan { title: Detail; account: Id; machine: Id; project: Id; text: PromptText; every_ms: Count; window_ms: Count; cron?: Detail; timezone?: Detail; preset?: Detail; }
enum AutomationAction { list, show, stage, challenge, challenge_reject, challenge_resume, challenge_archive, approve, reject, archive, pause, resume, run, seen }
model AutomationCommand { action: AutomationAction; id?: Id; operation?: Id; expected?: Count; plan?: AutomationPlan; run?: Id; token?: Id; before?: Count; }
model AutomationInfo { proposal?: Count; id: Id; title: Detail; revision: Count; state: Id; due?: Count; }
model AutomationRun { session: Id; title: Detail; revision: Count; created: Count; due?: Count; state: Id; seen?: Count; position: Count; error?: Id; }
alias AutomationRows = List<AutomationInfo, 64>;
alias AutomationRuns = List<AutomationRun, 32>;
model AutomationResult { proposed_plan?: AutomationPlan; proposed_digest?: UploadDigest; runs_a_day?: Count; runs_with?: Detail; paused_why?: Detail; rows: AutomationRows; runs: AutomationRuns; plan?: AutomationPlan; token?: Id; digest?: UploadDigest; fresh: CallFlag; }
