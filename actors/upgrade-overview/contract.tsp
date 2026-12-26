namespace UpgradeOverview;
alias Time = Int<0, 9007199254740991>;
alias Facts = List<Fact, 4096>;
model Command { nowMs: Time; facts: Facts; }
model Contract { command: Command; }

alias Label = Text<65536>;
alias Flag = Bool;
alias MaybeLabel = Nullable<Label>;
alias MaybeTime = Nullable<Time>;
alias Labels = List<Label, 4096>;
alias Filter = Nullable<Labels>;
model Filters { machines: Filter; plugins: Filter; drift_status: Filter; layers: Filter; }
model Range { from_ms: Time; to_ms: Time; duration_ms: Time; bucket_ms: Time; source: Label; window: Label; canonical: Label; }
alias MaybeRange = Nullable<Range>;
model Window { from_ms: Time; to_ms: Time; source: Label; range: MaybeRange; }
alias MaybeWindow = Nullable<Window>;
enum StatusFilter { all, attention }
model Query { compact: Flag; status: StatusFilter; filters: Filters; include_operations: Flag; operations_window: MaybeWindow; operations_limit: MaybeTime; }
model Freeze { frozen: Flag; reason: MaybeLabel; frozen_at_ms: MaybeTime; }
model Errors { components: MaybeLabel; plugins: MaybeLabel; }
model Platform { os: Label; architecture: Label; }
alias Platforms = List<Platform, 128>;
model Release { plugin_id: Label; plugin_kind: Label; plugin_version: Label; publisher: Label; ready: Flag; artifact_digest: MaybeLabel; min_plugin_sdk: MaybeLabel; supported_platforms: Platforms; }
alias Releases = List<Release, 4096>;
model Manifest { id: Label; version: Label; publisher: Label; }
alias Manifests = List<Manifest, 4096>;
model CatalogPlugin { plugin_id: Label; plugin_kind: Label; latest_ready_version: MaybeLabel; latest_ready_digest: MaybeLabel; min_plugin_sdk: MaybeLabel; supported_platforms: Platforms; }
alias Catalog = List<CatalogPlugin, 4096>;
model Coverage { total: Time; ready: Time; expected: Time; covered: Time; missing_plugin_ids: Labels; }
model Service { component_release: Label; controller_version: Label; convergence_freeze: Freeze; desired_manifest_errors: Errors; catalog_coverage: Coverage; }

enum Plan { none, install, upgrade, remove, ahead, leases, kept, no_platform }
enum Admission { ready, incompatible, no_target }
enum Installation { active, missing, installing, uninstalling, failed, incompatible }
enum Drift { current, update_available, missing_desired, extra_undesired, ahead_of_catalog, draining_leases, sdk_incompatible, no_admission_target, no_platform_release, unmanaged, digest_mismatch, installing, uninstalling, failed, incompatible }
model Inventory { plugin_id: Label; plugin_kind: Label; state: Installation; plugin_version: Label; generation_digest: Label; rollback_generation_digest?: Label; active_session_leases: Time; }
alias Installed = List<Inventory, 4096>;
model Observation { plugin_id: Label; plan: Plan; admission?: Admission; }
alias Observations = List<Observation, 4096>;
enum Lifecycle { installing, uninstalling, needs_reconcile }
model Fence { machine_id: Label; plugin_id: Label; state: Lifecycle; }
alias Fences = List<Fence, 4096>;
model Plugin { plugin_id: Label; plugin_kind?: Label; desired?: Flag; state: Installation; installed_version?: Label; generation_digest?: Label; rollback_generation_digest?: Label; latest_ready_version?: Label; latest_ready_digest?: Label; min_plugin_sdk?: Label; active_session_leases: Time; drift_status: Drift; requires_reconciliation: Flag; }
alias Plugins = List<Plugin, 4096>;

model Id { kind: Label; slot?: Label; }
alias Ids = List<Id, 4096>;
model Desired { id: Id; version: Label; }
alias Targets = List<Desired, 4096>;
model Update { latest_version: Label; available: Flag; source: Label; checked_at_ms: Time; installable: Flag; }
enum Progress { pending, draining, retrying, verifying, blocked, frozen }
model Convergence { id: Id; state: Progress; attempts: Time; next_attempt_at_ms?: Time; detail?: Label; }
alias Convergences = List<Convergence, 4096>;
enum Condition { missing, downloading, staged, active, draining, rolling_back, failed }
model ComponentFact { id: Id; state: Condition; version: Label; generation: Label; digest: Label; rollback_generation?: Label; active_leases: Time; update?: Update; superseded: Flag; }
alias Components = List<ComponentFact, 4096>;
model Component { id: Id; state: Condition; version: Label; generation: Label; digest: Label; rollback_generation?: Label; active_leases: Time; update?: Update; convergence?: Convergence; attention: Flag; }
alias Rows = List<Component, 4096>;
alias Pair = List<Time, 2>;
model Sdk { plugin_sdk_version: Label; manifest_schema: Pair; package_schema: Pair; release_schema: Pair; }
alias MaybeSdk = Nullable<Sdk>;
model MachineFact {
 id: Label; display_name: Label; platform: Label; architecture: Label; local: Flag; status: Label; connected: Flag; plugin_lifecycle: Label; plugin_sdk: MaybeSdk; active_sessions: Time;
 components: Components; convergence: Convergences; pending_updates: Ids;
 plugins: Installed; declared: Filter; observations: Observations;
}
alias Fleet = List<MachineFact, 4096>;
model Counts { plugins_outdated: Time; plugins_missing: Time; plugins_extra: Time; components_attention: Time; blocked: Time; draining: Time; requires_reconciliation: Time; }
model Machine {
 id: Label; display_name: Label; platform: Label; architecture: Label; local: Flag; status: Label; connected: Flag; plugin_lifecycle: Label; plugin_sdk: MaybeSdk; active_sessions: Time;
 active_acp_generation: MaybeLabel; components: Rows; plugins: Plugins; summary: Counts;
}
alias Machines = List<Machine, 4096>;

enum Kind { install, uninstall }
enum Initiator { self, other_product, admin, host_operator }
enum Problem { interrupted, preconditions_changed, authentication_sync_failed, transport_not_sent, machine_rejected, unknown_machine_outcome, storage_failure, machine_unavailable, compensation_failed, worker_recovery_unverified }
alias MaybeProblem = Nullable<Problem>;
model Operation { kind: Kind; operation_id: Label; machine_id: Label; plugin_id: Label; target_version: Label; generation_digest: Label; phase: Label; terminal: Flag; needs_attention: Flag; initiator: Initiator; problem: MaybeProblem; created_at_ms: Time; updated_at_ms: Time; }
alias Operations = List<Operation, 4096>;
model HistoryRow { row: Operation; cursor: Label; }
alias History = List<HistoryRow, 4096>;
enum Status { busy, starting, running, exited, crashed, interrupted }
model Session { session_id: Label; title: Label; machine_id: Label; provider: Label; from_version: Label; to_version: Label; from_digest: Label; to_digest: Label; status: Status; when_idle: Flag; on_open: Flag; }
alias Sessions = List<Session, 4096>;
model Trailing { total: Time; busy: Time; idle: Time; exited: Time; other: Time; when_idle: Time; items: Sessions; }

model Fact {
 generated_at_ms: Time; query: Query; component_release: Label; controller_version: Label; convergence_freeze: Freeze; desired_manifest_errors: Errors;
 catalog: Releases; enabled: Manifests; desired: Targets; loaded_at_ms: Time;
 machines: Fleet; fences: Fences; history: History; unresolved: Operations; unresolved_total: Time; trailing: Sessions;
}
model Summary {
 machines_total: Time; machines_online: Time; operations_attention: Time; unresolved_operations: Time; trailing_sessions: Time;
 plugins_outdated: Time; plugins_missing: Time; plugins_extra: Time; components_attention: Time; blocked: Time; draining: Time; requires_reconciliation: Time;
}
model Omitted { plugins: Time; components: Time; operations: Time; trailing_sessions: Time; machines: Time; catalog_plugins: Time; }
alias Schema = "matrix.upgrade-overview/v1";
model Answer {
 schema: Schema; generated_at_ms: Time; service: Service; summary: Summary; machines: Machines; catalog_plugins?: Catalog;
 operations?: Operations; unresolved_operations: Operations; trailing_sessions: Trailing; resolved_query: Query;
 operations_next_cursor: MaybeLabel; next_hint?: Label; truncated: Flag; omitted: Omitted;
}
