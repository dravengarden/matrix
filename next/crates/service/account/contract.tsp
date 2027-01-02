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
alias LoginCode = SecretText<4096>;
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
model QuotaRefresh { last_ms: Count; next_ms: Count; busy: Flag; failed?: Id; }
model AccountReading { label: Id; since_ms?: Count; quota?: Quota; refresh?: QuotaRefresh; turn?: TurnReading; observed?: ObservedWindows; }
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
// A question of an agent for an extension. `binding` names everything on the card.
enum InstallKind { workspace_extension, machine_browser }
enum InstallSource { catalog, url, file }
alias CardName = Text<2048>;
model InstallCard { session: Id; operation: Id; binding: Id; machine: Id; title: Detail; reason: CardName; source: InstallSource; address: CardName; kind: InstallKind; plugin: Id; version: Detail; publisher: Detail; key: Detail; known: Flag; digest: Id; replaces?: Detail; replaces_publisher?: Detail; replaces_unknown?: Flag; fetched?: CardName; sessions: Count; asked_ms: Count; until_ms: Count; }
alias InstallCards = List<InstallCard, 8>;
model InstallQuestions { cards: InstallCards; }
model InstallAnswer { session: Id; operation: Id; binding: Id; install: Flag; }
model ExtensionAction { target: Id; install?: ExtensionInstall; removal?: ExtensionRemoval; }

// Content-free history. Each dot in a UI signal code becomes _dot_.
enum UiCode {
  delivery_dot_anomaly_dot_current_turn_failed,
  delivery_dot_anomaly_dot_delayed,
  delivery_dot_anomaly_dot_failed,
  delivery_dot_anomaly_dot_outbox_persist_failed,
  delivery_dot_anomaly_dot_parked,
  delivery_dot_anomaly_dot_send_error,
  delivery_dot_anomaly_dot_settle_skipped,
  delivery_dot_anomaly_dot_timeout,
  delivery_dot_current_turn,
  delivery_dot_echo_dot_reconcile,
  delivery_dot_outbox_dot_persist,
  delivery_dot_send_dot_attempt,
  delivery_dot_send_dot_blocked,
  delivery_dot_send_dot_captured,
  delivery_dot_settle,
  delivery_dot_ws_dot_dispatch,
  draft_dot_anomaly_dot_idb_write_failed,
  draft_dot_anomaly_dot_restore_orphan_refs,
  draft_dot_anomaly_dot_server_action_failed,
  draft_dot_anomaly_dot_source_vanished,
  draft_dot_anomaly_dot_storage_quota_fallback,
  draft_dot_buffer_dot_transition,
  draft_dot_local_dot_clear,
  draft_dot_local_dot_discard,
  draft_dot_local_dot_persist,
  draft_dot_local_dot_restore,
  draft_dot_server_dot_action,
  network_dot_anomaly_dot_bootstrap_failed,
  network_dot_anomaly_dot_bootstrap_slow,
  network_dot_anomaly_dot_bootstrap_timeout,
  network_dot_anomaly_dot_delivery_options_failed,
  network_dot_anomaly_dot_half_open_recovery,
  network_dot_anomaly_dot_history_page_failed,
  network_dot_anomaly_dot_history_page_slow,
  network_dot_anomaly_dot_image_load_failed,
  network_dot_anomaly_dot_image_load_slow,
  network_dot_anomaly_dot_replica_failed,
  network_dot_anomaly_dot_review_read_failed,
  network_dot_anomaly_dot_ws_bootstrap_timeout,
  network_dot_anomaly_dot_ws_close_abnormal,
  network_dot_anomaly_dot_ws_connect_timeout,
  network_dot_anomaly_dot_ws_error,
  network_dot_anomaly_dot_ws_probe_timeout,
  network_dot_connectivity,
  network_dot_http_completed,
  network_dot_http_failed,
  network_dot_load_dot_bootstrap,
  network_dot_load_dot_delivery_options,
  network_dot_load_dot_history_page,
  network_dot_load_dot_image,
  network_dot_load_dot_replica,
  network_dot_load_dot_review,
  network_dot_ws_dot_lifecycle,
  queue_dot_anomaly_dot_edit_hold_lost,
  queue_dot_anomaly_dot_hydrate_failed,
  queue_dot_anomaly_dot_mutation_failed,
  queue_dot_anomaly_dot_orphan_rescued,
  queue_dot_anomaly_dot_parked_stale_edit,
  queue_dot_anomaly_dot_resync_stale,
  queue_dot_edit_hold,
  queue_dot_mutation,
  queue_dot_outbox_dot_hydrate,
  queue_dot_sync_patch,
  richtext_dot_anomaly_dot_caret_repair,
  richtext_dot_anomaly_dot_caret_zero_after_paste,
  richtext_dot_anomaly_dot_caret_zero_after_swap,
  richtext_dot_anomaly_dot_caret_zero_unexpected,
  richtext_dot_anomaly_dot_cursor_missing,
  richtext_dot_anomaly_dot_focus_lost_after_swap,
  richtext_dot_anomaly_dot_ime_session,
  richtext_dot_anomaly_dot_mdlive_error,
  richtext_dot_anomaly_dot_mdlive_slow,
  richtext_dot_anomaly_dot_slow_update,
  richtext_dot_cm6_dot_activity,
  richtext_dot_cm6_dot_focus,
  richtext_dot_cm6_dot_step,
  richtext_dot_cm6_dot_transaction,
  richtext_dot_command,
  richtext_dot_host_swap,
  richtext_dot_ime_dot_session,
  richtext_dot_mdlive_dot_composing_defer,
  richtext_dot_mdlive_dot_composing_resume,
  richtext_dot_mdlive_dot_rebuild,
  richtext_dot_mdlive_dot_summary,
  richtext_dot_mode_dot_source,
  richtext_dot_paste,
  richtext_dot_remote_sync,
  richtext_dot_vim_dot_mode,
  signals_dot_action_completed,
  signals_dot_action_failed,
  signals_dot_client_dropped,
  signals_dot_continuity_dot_blank_page,
  signals_dot_continuity_dot_layout_jump,
  signals_dot_continuity_dot_placeholder_flash,
  signals_dot_continuity_dot_placeholder_reentry,
  signals_dot_spool_unavailable,
  signals_dot_unknown_code,
  transcript_dot_scroll_dot_anchor,
  transcript_dot_scroll_dot_anomaly_dot_detach_snapback,
  transcript_dot_scroll_dot_anomaly_dot_follow_drift,
  transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered,
  transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck,
  transcript_dot_scroll_dot_anomaly_dot_restore_timeout,
  transcript_dot_scroll_dot_anomaly_dot_scrollback_failed,
  transcript_dot_scroll_dot_anomaly_dot_stalled_swipe,
  transcript_dot_scroll_dot_anomaly_dot_unexpected_jump,
  transcript_dot_scroll_dot_follow,
  transcript_dot_scroll_dot_gesture,
  transcript_dot_scroll_dot_gesture_start,
  transcript_dot_scroll_dot_live_window,
  transcript_dot_scroll_dot_scrollback,
  transcript_dot_scroll_dot_viewport_restore,
  transcript_dot_viewport_restore_dot_offset_fallback,
  transcript_dot_viewport_restore_dot_timeout
}
enum UiLevel { warning, error, critical }
enum UiSurface { desktop, mobile, tablet, other }
alias UiDigest = Token<"0123456789abcdef", "0123456789abcdef", 64>;
alias UiBuild = Token<"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-", 128>;
alias UiIndex = Int<0, 63>;
model UiFailure { index: UiIndex; ts_ms: Count; code: UiCode; level: UiLevel; trace_id?: UiDigest; }
alias UiFailures = List<UiFailure, 64>;
model UiBatch { digest: UiDigest; surface: UiSurface; build: UiBuild; items: UiFailures; }
model UiRecord { digest: UiDigest; surface: UiSurface; build: UiBuild; item: UiFailure; }
alias UiRecords = List<UiRecord, 1024>;
model UiHistory { items: UiRecords; truncated: Flag; }
