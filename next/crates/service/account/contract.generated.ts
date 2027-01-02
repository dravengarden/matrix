// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Id, decodeId, type T_ExtensionInstall, decodeExtensionInstall, type T_ExtensionRemoval, decodeExtensionRemoval, type T_Flag, decodeFlag, type T_Detail, decodeDetail, type T_CardName, decodeCardName, type T_Count, decodeCount, array, type T_Holds, decodeHolds, type T_AccountReading, decodeAccountReading, type T_CapacityRows, decodeCapacityRows, brand } from "./contract.part1.generated.ts";


export type T_ExtensionAction = { readonly target: T_Id; readonly install?: T_ExtensionInstall; readonly removal?: T_ExtensionRemoval };

export function decodeExtensionAction(raw: unknown): T_ExtensionAction | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["target", "install", "removal"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeId(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_install = Object.hasOwn(raw, "install") ? decodeExtensionInstall(raw["install"]) : undefined;
  if (v_install instanceof Refusal) return v_install.at("install");
  const v_removal = Object.hasOwn(raw, "removal") ? decodeExtensionRemoval(raw["removal"]) : undefined;
  if (v_removal instanceof Refusal) return v_removal.at("removal");
  return { target: v_target, ...(v_install === undefined ? {} : { install: v_install }), ...(v_removal === undefined ? {} : { removal: v_removal }) };
}

export type T_InstallAnswer = { readonly session: T_Id; readonly operation: T_Id; readonly binding: T_Id; readonly install: T_Flag };

export function decodeInstallAnswer(raw: unknown): T_InstallAnswer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "binding", "install"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "binding")) return new Refusal("binding", "required");
  const v_binding = decodeId(raw["binding"]);
  if (v_binding instanceof Refusal) return v_binding.at("binding");
  if (!Object.hasOwn(raw, "install")) return new Refusal("install", "required");
  const v_install = decodeFlag(raw["install"]);
  if (v_install instanceof Refusal) return v_install.at("install");
  return { session: v_session, operation: v_operation, binding: v_binding, install: v_install };
}

export type T_InstallSource = "catalog" | "url" | "file";

export function decodeInstallSource(raw: unknown): T_InstallSource | Refusal {
  return raw === "catalog" || raw === "url" || raw === "file" ? raw : new Refusal("", "catalog | url | file", raw);
}

export type T_InstallKind = "workspace_extension" | "machine_browser";

export function decodeInstallKind(raw: unknown): T_InstallKind | Refusal {
  return raw === "workspace_extension" || raw === "machine_browser" ? raw : new Refusal("", "workspace_extension | machine_browser", raw);
}

export type T_InstallCard = { readonly session: T_Id; readonly operation: T_Id; readonly binding: T_Id; readonly machine: T_Id; readonly title: T_Detail; readonly reason: T_CardName; readonly source: T_InstallSource; readonly address: T_CardName; readonly kind: T_InstallKind; readonly plugin: T_Id; readonly version: T_Detail; readonly publisher: T_Detail; readonly key: T_Detail; readonly known: T_Flag; readonly digest: T_Id; readonly replaces?: T_Detail; readonly replaces_publisher?: T_Detail; readonly replaces_unknown?: T_Flag; readonly fetched?: T_CardName; readonly sessions: T_Count; readonly asked_ms: T_Count; readonly until_ms: T_Count };

export function decodeInstallCard(raw: unknown): T_InstallCard | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "binding", "machine", "title", "reason", "source", "address", "kind", "plugin", "version", "publisher", "key", "known", "digest", "replaces", "replaces_publisher", "replaces_unknown", "fetched", "sessions", "asked_ms", "until_ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "binding")) return new Refusal("binding", "required");
  const v_binding = decodeId(raw["binding"]);
  if (v_binding instanceof Refusal) return v_binding.at("binding");
  if (!Object.hasOwn(raw, "machine")) return new Refusal("machine", "required");
  const v_machine = decodeId(raw["machine"]);
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeCardName(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeInstallSource(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "address")) return new Refusal("address", "required");
  const v_address = decodeCardName(raw["address"]);
  if (v_address instanceof Refusal) return v_address.at("address");
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeInstallKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "plugin")) return new Refusal("plugin", "required");
  const v_plugin = decodeId(raw["plugin"]);
  if (v_plugin instanceof Refusal) return v_plugin.at("plugin");
  if (!Object.hasOwn(raw, "version")) return new Refusal("version", "required");
  const v_version = decodeDetail(raw["version"]);
  if (v_version instanceof Refusal) return v_version.at("version");
  if (!Object.hasOwn(raw, "publisher")) return new Refusal("publisher", "required");
  const v_publisher = decodeDetail(raw["publisher"]);
  if (v_publisher instanceof Refusal) return v_publisher.at("publisher");
  if (!Object.hasOwn(raw, "key")) return new Refusal("key", "required");
  const v_key = decodeDetail(raw["key"]);
  if (v_key instanceof Refusal) return v_key.at("key");
  if (!Object.hasOwn(raw, "known")) return new Refusal("known", "required");
  const v_known = decodeFlag(raw["known"]);
  if (v_known instanceof Refusal) return v_known.at("known");
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeId(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  const v_replaces = Object.hasOwn(raw, "replaces") ? decodeDetail(raw["replaces"]) : undefined;
  if (v_replaces instanceof Refusal) return v_replaces.at("replaces");
  const v_replaces_publisher = Object.hasOwn(raw, "replaces_publisher") ? decodeDetail(raw["replaces_publisher"]) : undefined;
  if (v_replaces_publisher instanceof Refusal) return v_replaces_publisher.at("replaces_publisher");
  const v_replaces_unknown = Object.hasOwn(raw, "replaces_unknown") ? decodeFlag(raw["replaces_unknown"]) : undefined;
  if (v_replaces_unknown instanceof Refusal) return v_replaces_unknown.at("replaces_unknown");
  const v_fetched = Object.hasOwn(raw, "fetched") ? decodeCardName(raw["fetched"]) : undefined;
  if (v_fetched instanceof Refusal) return v_fetched.at("fetched");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeCount(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  if (!Object.hasOwn(raw, "asked_ms")) return new Refusal("asked_ms", "required");
  const v_asked_ms = decodeCount(raw["asked_ms"]);
  if (v_asked_ms instanceof Refusal) return v_asked_ms.at("asked_ms");
  if (!Object.hasOwn(raw, "until_ms")) return new Refusal("until_ms", "required");
  const v_until_ms = decodeCount(raw["until_ms"]);
  if (v_until_ms instanceof Refusal) return v_until_ms.at("until_ms");
  return { session: v_session, operation: v_operation, binding: v_binding, machine: v_machine, title: v_title, reason: v_reason, source: v_source, address: v_address, kind: v_kind, plugin: v_plugin, version: v_version, publisher: v_publisher, key: v_key, known: v_known, digest: v_digest, ...(v_replaces === undefined ? {} : { replaces: v_replaces }), ...(v_replaces_publisher === undefined ? {} : { replaces_publisher: v_replaces_publisher }), ...(v_replaces_unknown === undefined ? {} : { replaces_unknown: v_replaces_unknown }), ...(v_fetched === undefined ? {} : { fetched: v_fetched }), sessions: v_sessions, asked_ms: v_asked_ms, until_ms: v_until_ms };
}

export type T_InstallCards = readonly T_InstallCard[];

export function decodeInstallCards(raw: unknown): T_InstallCards | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_InstallCard>();
  for (const item of raw) {
    const value = decodeInstallCard(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_InstallQuestions = { readonly cards: T_InstallCards };

export function decodeInstallQuestions(raw: unknown): T_InstallQuestions | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["cards"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "cards")) return new Refusal("cards", "required");
  const v_cards = decodeInstallCards(raw["cards"]);
  if (v_cards instanceof Refusal) return v_cards.at("cards");
  return { cards: v_cards };
}

export type T_MachineRow = { readonly machine: T_Id; readonly connected: T_Flag; readonly since_ms: T_Count; readonly version?: T_Detail; readonly generation?: T_Id; readonly maximum?: T_Count; readonly used: T_Count };

export function decodeMachineRow(raw: unknown): T_MachineRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["machine", "connected", "since_ms", "version", "generation", "maximum", "used"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "machine")) return new Refusal("machine", "required");
  const v_machine = decodeId(raw["machine"]);
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "connected")) return new Refusal("connected", "required");
  const v_connected = decodeFlag(raw["connected"]);
  if (v_connected instanceof Refusal) return v_connected.at("connected");
  if (!Object.hasOwn(raw, "since_ms")) return new Refusal("since_ms", "required");
  const v_since_ms = decodeCount(raw["since_ms"]);
  if (v_since_ms instanceof Refusal) return v_since_ms.at("since_ms");
  const v_version = Object.hasOwn(raw, "version") ? decodeDetail(raw["version"]) : undefined;
  if (v_version instanceof Refusal) return v_version.at("version");
  const v_generation = Object.hasOwn(raw, "generation") ? decodeId(raw["generation"]) : undefined;
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  const v_maximum = Object.hasOwn(raw, "maximum") ? decodeCount(raw["maximum"]) : undefined;
  if (v_maximum instanceof Refusal) return v_maximum.at("maximum");
  if (!Object.hasOwn(raw, "used")) return new Refusal("used", "required");
  const v_used = decodeCount(raw["used"]);
  if (v_used instanceof Refusal) return v_used.at("used");
  return { machine: v_machine, connected: v_connected, since_ms: v_since_ms, ...(v_version === undefined ? {} : { version: v_version }), ...(v_generation === undefined ? {} : { generation: v_generation }), ...(v_maximum === undefined ? {} : { maximum: v_maximum }), used: v_used };
}

export type T_MachineRows = readonly T_MachineRow[];

export function decodeMachineRows(raw: unknown): T_MachineRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_MachineRow>();
  for (const item of raw) {
    const value = decodeMachineRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Reasons = readonly T_Detail[];

export function decodeReasons(raw: unknown): T_Reasons | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_Detail>();
  for (const item of raw) {
    const value = decodeDetail(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_WaitingMachines = readonly T_Id[];

export function decodeWaitingMachines(raw: unknown): T_WaitingMachines | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SignOut = { readonly waiting?: T_WaitingMachines };

export function decodeSignOut(raw: unknown): T_SignOut | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["waiting"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_waiting = Object.hasOwn(raw, "waiting") ? decodeWaitingMachines(raw["waiting"]) : undefined;
  if (v_waiting instanceof Refusal) return v_waiting.at("waiting");
  return { ...(v_waiting === undefined ? {} : { waiting: v_waiting }) };
}

export type T_ProviderRow = { readonly label: T_Id; readonly provider: T_Id; readonly primary: T_Flag; readonly signed_in: T_Flag; readonly generation: T_Count; readonly holds: T_Reasons; readonly release?: T_Holds; readonly pending: T_Flag; readonly can_login: T_Flag; readonly can_logout: T_Flag; readonly uncertain: T_Flag; readonly sign_out?: T_SignOut };

export function decodeProviderRow(raw: unknown): T_ProviderRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["label", "provider", "primary", "signed_in", "generation", "holds", "release", "pending", "can_login", "can_logout", "uncertain", "sign_out"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "label")) return new Refusal("label", "required");
  const v_label = decodeId(raw["label"]);
  if (v_label instanceof Refusal) return v_label.at("label");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "primary")) return new Refusal("primary", "required");
  const v_primary = decodeFlag(raw["primary"]);
  if (v_primary instanceof Refusal) return v_primary.at("primary");
  if (!Object.hasOwn(raw, "signed_in")) return new Refusal("signed_in", "required");
  const v_signed_in = decodeFlag(raw["signed_in"]);
  if (v_signed_in instanceof Refusal) return v_signed_in.at("signed_in");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  if (!Object.hasOwn(raw, "holds")) return new Refusal("holds", "required");
  const v_holds = decodeReasons(raw["holds"]);
  if (v_holds instanceof Refusal) return v_holds.at("holds");
  const v_release = Object.hasOwn(raw, "release") ? decodeHolds(raw["release"]) : undefined;
  if (v_release instanceof Refusal) return v_release.at("release");
  if (!Object.hasOwn(raw, "pending")) return new Refusal("pending", "required");
  const v_pending = decodeFlag(raw["pending"]);
  if (v_pending instanceof Refusal) return v_pending.at("pending");
  if (!Object.hasOwn(raw, "can_login")) return new Refusal("can_login", "required");
  const v_can_login = decodeFlag(raw["can_login"]);
  if (v_can_login instanceof Refusal) return v_can_login.at("can_login");
  if (!Object.hasOwn(raw, "can_logout")) return new Refusal("can_logout", "required");
  const v_can_logout = decodeFlag(raw["can_logout"]);
  if (v_can_logout instanceof Refusal) return v_can_logout.at("can_logout");
  if (!Object.hasOwn(raw, "uncertain")) return new Refusal("uncertain", "required");
  const v_uncertain = decodeFlag(raw["uncertain"]);
  if (v_uncertain instanceof Refusal) return v_uncertain.at("uncertain");
  const v_sign_out = Object.hasOwn(raw, "sign_out") ? decodeSignOut(raw["sign_out"]) : undefined;
  if (v_sign_out instanceof Refusal) return v_sign_out.at("sign_out");
  return { label: v_label, provider: v_provider, primary: v_primary, signed_in: v_signed_in, generation: v_generation, holds: v_holds, ...(v_release === undefined ? {} : { release: v_release }), pending: v_pending, can_login: v_can_login, can_logout: v_can_logout, uncertain: v_uncertain, ...(v_sign_out === undefined ? {} : { sign_out: v_sign_out }) };
}

export type T_ProviderRows = readonly T_ProviderRow[];

export function decodeProviderRows(raw: unknown): T_ProviderRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_ProviderRow>();
  for (const item of raw) {
    const value = decodeProviderRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Readings = readonly T_AccountReading[];

export function decodeReadings(raw: unknown): T_Readings | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_AccountReading>();
  for (const item of raw) {
    const value = decodeAccountReading(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SettingsSnapshot = { readonly about?: T_Detail; readonly capacity?: T_CapacityRows; readonly machines?: T_MachineRows; readonly providers?: T_ProviderRows; readonly usage?: T_Readings };

export function decodeSettingsSnapshot(raw: unknown): T_SettingsSnapshot | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["about", "capacity", "machines", "providers", "usage"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_about = Object.hasOwn(raw, "about") ? decodeDetail(raw["about"]) : undefined;
  if (v_about instanceof Refusal) return v_about.at("about");
  const v_capacity = Object.hasOwn(raw, "capacity") ? decodeCapacityRows(raw["capacity"]) : undefined;
  if (v_capacity instanceof Refusal) return v_capacity.at("capacity");
  const v_machines = Object.hasOwn(raw, "machines") ? decodeMachineRows(raw["machines"]) : undefined;
  if (v_machines instanceof Refusal) return v_machines.at("machines");
  const v_providers = Object.hasOwn(raw, "providers") ? decodeProviderRows(raw["providers"]) : undefined;
  if (v_providers instanceof Refusal) return v_providers.at("providers");
  const v_usage = Object.hasOwn(raw, "usage") ? decodeReadings(raw["usage"]) : undefined;
  if (v_usage instanceof Refusal) return v_usage.at("usage");
  return { ...(v_about === undefined ? {} : { about: v_about }), ...(v_capacity === undefined ? {} : { capacity: v_capacity }), ...(v_machines === undefined ? {} : { machines: v_machines }), ...(v_providers === undefined ? {} : { providers: v_providers }), ...(v_usage === undefined ? {} : { usage: v_usage }) };
}

export type T_UiDigest = string & { readonly [brand]: "Account.UiDigest" };

export function isUiDigest(raw: unknown): raw is T_UiDigest {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 64 && "0123456789abcdef".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "0123456789abcdef".includes(c));
}
export function makeUiDigest(raw: unknown): T_UiDigest | Refusal {
  return isUiDigest(raw) ? raw : new Refusal("", "UiDigest", raw);
}

export function decodeUiDigest(raw: unknown): T_UiDigest | Refusal {
  return makeUiDigest(raw);
}

export type T_UiSurface = "desktop" | "mobile" | "tablet" | "other";

export function decodeUiSurface(raw: unknown): T_UiSurface | Refusal {
  return raw === "desktop" || raw === "mobile" || raw === "tablet" || raw === "other" ? raw : new Refusal("", "desktop | mobile | tablet | other", raw);
}

export type T_UiBuild = string & { readonly [brand]: "Account.UiBuild" };

export function isUiBuild(raw: unknown): raw is T_UiBuild {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-".includes(c));
}
export function makeUiBuild(raw: unknown): T_UiBuild | Refusal {
  return isUiBuild(raw) ? raw : new Refusal("", "UiBuild", raw);
}

export function decodeUiBuild(raw: unknown): T_UiBuild | Refusal {
  return makeUiBuild(raw);
}

export type T_UiIndex = number & { readonly [brand]: "Account.UiIndex" };

export function isUiIndex(raw: unknown): raw is T_UiIndex {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 63;
}
export function makeUiIndex(raw: unknown): T_UiIndex | Refusal {
  return isUiIndex(raw) ? raw : new Refusal("", "UiIndex", raw);
}

export function decodeUiIndex(raw: unknown): T_UiIndex | Refusal {
  return makeUiIndex(raw);
}

export type T_UiCode = "delivery_dot_anomaly_dot_current_turn_failed" | "delivery_dot_anomaly_dot_delayed" | "delivery_dot_anomaly_dot_failed" | "delivery_dot_anomaly_dot_outbox_persist_failed" | "delivery_dot_anomaly_dot_parked" | "delivery_dot_anomaly_dot_send_error" | "delivery_dot_anomaly_dot_settle_skipped" | "delivery_dot_anomaly_dot_timeout" | "delivery_dot_current_turn" | "delivery_dot_echo_dot_reconcile" | "delivery_dot_outbox_dot_persist" | "delivery_dot_send_dot_attempt" | "delivery_dot_send_dot_blocked" | "delivery_dot_send_dot_captured" | "delivery_dot_settle" | "delivery_dot_ws_dot_dispatch" | "draft_dot_anomaly_dot_idb_write_failed" | "draft_dot_anomaly_dot_restore_orphan_refs" | "draft_dot_anomaly_dot_server_action_failed" | "draft_dot_anomaly_dot_source_vanished" | "draft_dot_anomaly_dot_storage_quota_fallback" | "draft_dot_buffer_dot_transition" | "draft_dot_local_dot_clear" | "draft_dot_local_dot_discard" | "draft_dot_local_dot_persist" | "draft_dot_local_dot_restore" | "draft_dot_server_dot_action" | "network_dot_anomaly_dot_bootstrap_failed" | "network_dot_anomaly_dot_bootstrap_slow" | "network_dot_anomaly_dot_bootstrap_timeout" | "network_dot_anomaly_dot_delivery_options_failed" | "network_dot_anomaly_dot_half_open_recovery" | "network_dot_anomaly_dot_history_page_failed" | "network_dot_anomaly_dot_history_page_slow" | "network_dot_anomaly_dot_image_load_failed" | "network_dot_anomaly_dot_image_load_slow" | "network_dot_anomaly_dot_replica_failed" | "network_dot_anomaly_dot_review_read_failed" | "network_dot_anomaly_dot_ws_bootstrap_timeout" | "network_dot_anomaly_dot_ws_close_abnormal" | "network_dot_anomaly_dot_ws_connect_timeout" | "network_dot_anomaly_dot_ws_error" | "network_dot_anomaly_dot_ws_probe_timeout" | "network_dot_connectivity" | "network_dot_http_completed" | "network_dot_http_failed" | "network_dot_load_dot_bootstrap" | "network_dot_load_dot_delivery_options" | "network_dot_load_dot_history_page" | "network_dot_load_dot_image" | "network_dot_load_dot_replica" | "network_dot_load_dot_review" | "network_dot_ws_dot_lifecycle" | "queue_dot_anomaly_dot_edit_hold_lost" | "queue_dot_anomaly_dot_hydrate_failed" | "queue_dot_anomaly_dot_mutation_failed" | "queue_dot_anomaly_dot_orphan_rescued" | "queue_dot_anomaly_dot_parked_stale_edit" | "queue_dot_anomaly_dot_resync_stale" | "queue_dot_edit_hold" | "queue_dot_mutation" | "queue_dot_outbox_dot_hydrate" | "queue_dot_sync_patch" | "richtext_dot_anomaly_dot_caret_repair" | "richtext_dot_anomaly_dot_caret_zero_after_paste" | "richtext_dot_anomaly_dot_caret_zero_after_swap" | "richtext_dot_anomaly_dot_caret_zero_unexpected" | "richtext_dot_anomaly_dot_cursor_missing" | "richtext_dot_anomaly_dot_focus_lost_after_swap" | "richtext_dot_anomaly_dot_ime_session" | "richtext_dot_anomaly_dot_mdlive_error" | "richtext_dot_anomaly_dot_mdlive_slow" | "richtext_dot_anomaly_dot_slow_update" | "richtext_dot_cm6_dot_activity" | "richtext_dot_cm6_dot_focus" | "richtext_dot_cm6_dot_step" | "richtext_dot_cm6_dot_transaction" | "richtext_dot_command" | "richtext_dot_host_swap" | "richtext_dot_ime_dot_session" | "richtext_dot_mdlive_dot_composing_defer" | "richtext_dot_mdlive_dot_composing_resume" | "richtext_dot_mdlive_dot_rebuild" | "richtext_dot_mdlive_dot_summary" | "richtext_dot_mode_dot_source" | "richtext_dot_paste" | "richtext_dot_remote_sync" | "richtext_dot_vim_dot_mode" | "signals_dot_action_completed" | "signals_dot_action_failed" | "signals_dot_client_dropped" | "signals_dot_continuity_dot_blank_page" | "signals_dot_continuity_dot_layout_jump" | "signals_dot_continuity_dot_placeholder_flash" | "signals_dot_continuity_dot_placeholder_reentry" | "signals_dot_spool_unavailable" | "signals_dot_unknown_code" | "transcript_dot_scroll_dot_anchor" | "transcript_dot_scroll_dot_anomaly_dot_detach_snapback" | "transcript_dot_scroll_dot_anomaly_dot_follow_drift" | "transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered" | "transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck" | "transcript_dot_scroll_dot_anomaly_dot_restore_timeout" | "transcript_dot_scroll_dot_anomaly_dot_scrollback_failed" | "transcript_dot_scroll_dot_anomaly_dot_stalled_swipe" | "transcript_dot_scroll_dot_anomaly_dot_unexpected_jump" | "transcript_dot_scroll_dot_follow" | "transcript_dot_scroll_dot_gesture" | "transcript_dot_scroll_dot_gesture_start" | "transcript_dot_scroll_dot_live_window" | "transcript_dot_scroll_dot_scrollback" | "transcript_dot_scroll_dot_viewport_restore" | "transcript_dot_viewport_restore_dot_offset_fallback" | "transcript_dot_viewport_restore_dot_timeout";

export function decodeUiCode(raw: unknown): T_UiCode | Refusal {
  return raw === "delivery_dot_anomaly_dot_current_turn_failed" || raw === "delivery_dot_anomaly_dot_delayed" || raw === "delivery_dot_anomaly_dot_failed" || raw === "delivery_dot_anomaly_dot_outbox_persist_failed" || raw === "delivery_dot_anomaly_dot_parked" || raw === "delivery_dot_anomaly_dot_send_error" || raw === "delivery_dot_anomaly_dot_settle_skipped" || raw === "delivery_dot_anomaly_dot_timeout" || raw === "delivery_dot_current_turn" || raw === "delivery_dot_echo_dot_reconcile" || raw === "delivery_dot_outbox_dot_persist" || raw === "delivery_dot_send_dot_attempt" || raw === "delivery_dot_send_dot_blocked" || raw === "delivery_dot_send_dot_captured" || raw === "delivery_dot_settle" || raw === "delivery_dot_ws_dot_dispatch" || raw === "draft_dot_anomaly_dot_idb_write_failed" || raw === "draft_dot_anomaly_dot_restore_orphan_refs" || raw === "draft_dot_anomaly_dot_server_action_failed" || raw === "draft_dot_anomaly_dot_source_vanished" || raw === "draft_dot_anomaly_dot_storage_quota_fallback" || raw === "draft_dot_buffer_dot_transition" || raw === "draft_dot_local_dot_clear" || raw === "draft_dot_local_dot_discard" || raw === "draft_dot_local_dot_persist" || raw === "draft_dot_local_dot_restore" || raw === "draft_dot_server_dot_action" || raw === "network_dot_anomaly_dot_bootstrap_failed" || raw === "network_dot_anomaly_dot_bootstrap_slow" || raw === "network_dot_anomaly_dot_bootstrap_timeout" || raw === "network_dot_anomaly_dot_delivery_options_failed" || raw === "network_dot_anomaly_dot_half_open_recovery" || raw === "network_dot_anomaly_dot_history_page_failed" || raw === "network_dot_anomaly_dot_history_page_slow" || raw === "network_dot_anomaly_dot_image_load_failed" || raw === "network_dot_anomaly_dot_image_load_slow" || raw === "network_dot_anomaly_dot_replica_failed" || raw === "network_dot_anomaly_dot_review_read_failed" || raw === "network_dot_anomaly_dot_ws_bootstrap_timeout" || raw === "network_dot_anomaly_dot_ws_close_abnormal" || raw === "network_dot_anomaly_dot_ws_connect_timeout" || raw === "network_dot_anomaly_dot_ws_error" || raw === "network_dot_anomaly_dot_ws_probe_timeout" || raw === "network_dot_connectivity" || raw === "network_dot_http_completed" || raw === "network_dot_http_failed" || raw === "network_dot_load_dot_bootstrap" || raw === "network_dot_load_dot_delivery_options" || raw === "network_dot_load_dot_history_page" || raw === "network_dot_load_dot_image" || raw === "network_dot_load_dot_replica" || raw === "network_dot_load_dot_review" || raw === "network_dot_ws_dot_lifecycle" || raw === "queue_dot_anomaly_dot_edit_hold_lost" || raw === "queue_dot_anomaly_dot_hydrate_failed" || raw === "queue_dot_anomaly_dot_mutation_failed" || raw === "queue_dot_anomaly_dot_orphan_rescued" || raw === "queue_dot_anomaly_dot_parked_stale_edit" || raw === "queue_dot_anomaly_dot_resync_stale" || raw === "queue_dot_edit_hold" || raw === "queue_dot_mutation" || raw === "queue_dot_outbox_dot_hydrate" || raw === "queue_dot_sync_patch" || raw === "richtext_dot_anomaly_dot_caret_repair" || raw === "richtext_dot_anomaly_dot_caret_zero_after_paste" || raw === "richtext_dot_anomaly_dot_caret_zero_after_swap" || raw === "richtext_dot_anomaly_dot_caret_zero_unexpected" || raw === "richtext_dot_anomaly_dot_cursor_missing" || raw === "richtext_dot_anomaly_dot_focus_lost_after_swap" || raw === "richtext_dot_anomaly_dot_ime_session" || raw === "richtext_dot_anomaly_dot_mdlive_error" || raw === "richtext_dot_anomaly_dot_mdlive_slow" || raw === "richtext_dot_anomaly_dot_slow_update" || raw === "richtext_dot_cm6_dot_activity" || raw === "richtext_dot_cm6_dot_focus" || raw === "richtext_dot_cm6_dot_step" || raw === "richtext_dot_cm6_dot_transaction" || raw === "richtext_dot_command" || raw === "richtext_dot_host_swap" || raw === "richtext_dot_ime_dot_session" || raw === "richtext_dot_mdlive_dot_composing_defer" || raw === "richtext_dot_mdlive_dot_composing_resume" || raw === "richtext_dot_mdlive_dot_rebuild" || raw === "richtext_dot_mdlive_dot_summary" || raw === "richtext_dot_mode_dot_source" || raw === "richtext_dot_paste" || raw === "richtext_dot_remote_sync" || raw === "richtext_dot_vim_dot_mode" || raw === "signals_dot_action_completed" || raw === "signals_dot_action_failed" || raw === "signals_dot_client_dropped" || raw === "signals_dot_continuity_dot_blank_page" || raw === "signals_dot_continuity_dot_layout_jump" || raw === "signals_dot_continuity_dot_placeholder_flash" || raw === "signals_dot_continuity_dot_placeholder_reentry" || raw === "signals_dot_spool_unavailable" || raw === "signals_dot_unknown_code" || raw === "transcript_dot_scroll_dot_anchor" || raw === "transcript_dot_scroll_dot_anomaly_dot_detach_snapback" || raw === "transcript_dot_scroll_dot_anomaly_dot_follow_drift" || raw === "transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered" || raw === "transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck" || raw === "transcript_dot_scroll_dot_anomaly_dot_restore_timeout" || raw === "transcript_dot_scroll_dot_anomaly_dot_scrollback_failed" || raw === "transcript_dot_scroll_dot_anomaly_dot_stalled_swipe" || raw === "transcript_dot_scroll_dot_anomaly_dot_unexpected_jump" || raw === "transcript_dot_scroll_dot_follow" || raw === "transcript_dot_scroll_dot_gesture" || raw === "transcript_dot_scroll_dot_gesture_start" || raw === "transcript_dot_scroll_dot_live_window" || raw === "transcript_dot_scroll_dot_scrollback" || raw === "transcript_dot_scroll_dot_viewport_restore" || raw === "transcript_dot_viewport_restore_dot_offset_fallback" || raw === "transcript_dot_viewport_restore_dot_timeout" ? raw : new Refusal("", "delivery_dot_anomaly_dot_current_turn_failed | delivery_dot_anomaly_dot_delayed | delivery_dot_anomaly_dot_failed | delivery_dot_anomaly_dot_outbox_persist_failed | delivery_dot_anomaly_dot_parked | delivery_dot_anomaly_dot_send_error | delivery_dot_anomaly_dot_settle_skipped | delivery_dot_anomaly_dot_timeout | delivery_dot_current_turn | delivery_dot_echo_dot_reconcile | delivery_dot_outbox_dot_persist | delivery_dot_send_dot_attempt | delivery_dot_send_dot_blocked | delivery_dot_send_dot_captured | delivery_dot_settle | delivery_dot_ws_dot_dispatch | draft_dot_anomaly_dot_idb_write_failed | draft_dot_anomaly_dot_restore_orphan_refs | draft_dot_anomaly_dot_server_action_failed | draft_dot_anomaly_dot_source_vanished | draft_dot_anomaly_dot_storage_quota_fallback | draft_dot_buffer_dot_transition | draft_dot_local_dot_clear | draft_dot_local_dot_discard | draft_dot_local_dot_persist | draft_dot_local_dot_restore | draft_dot_server_dot_action | network_dot_anomaly_dot_bootstrap_failed | network_dot_anomaly_dot_bootstrap_slow | network_dot_anomaly_dot_bootstrap_timeout | network_dot_anomaly_dot_delivery_options_failed | network_dot_anomaly_dot_half_open_recovery | network_dot_anomaly_dot_history_page_failed | network_dot_anomaly_dot_history_page_slow | network_dot_anomaly_dot_image_load_failed | network_dot_anomaly_dot_image_load_slow | network_dot_anomaly_dot_replica_failed | network_dot_anomaly_dot_review_read_failed | network_dot_anomaly_dot_ws_bootstrap_timeout | network_dot_anomaly_dot_ws_close_abnormal | network_dot_anomaly_dot_ws_connect_timeout | network_dot_anomaly_dot_ws_error | network_dot_anomaly_dot_ws_probe_timeout | network_dot_connectivity | network_dot_http_completed | network_dot_http_failed | network_dot_load_dot_bootstrap | network_dot_load_dot_delivery_options | network_dot_load_dot_history_page | network_dot_load_dot_image | network_dot_load_dot_replica | network_dot_load_dot_review | network_dot_ws_dot_lifecycle | queue_dot_anomaly_dot_edit_hold_lost | queue_dot_anomaly_dot_hydrate_failed | queue_dot_anomaly_dot_mutation_failed | queue_dot_anomaly_dot_orphan_rescued | queue_dot_anomaly_dot_parked_stale_edit | queue_dot_anomaly_dot_resync_stale | queue_dot_edit_hold | queue_dot_mutation | queue_dot_outbox_dot_hydrate | queue_dot_sync_patch | richtext_dot_anomaly_dot_caret_repair | richtext_dot_anomaly_dot_caret_zero_after_paste | richtext_dot_anomaly_dot_caret_zero_after_swap | richtext_dot_anomaly_dot_caret_zero_unexpected | richtext_dot_anomaly_dot_cursor_missing | richtext_dot_anomaly_dot_focus_lost_after_swap | richtext_dot_anomaly_dot_ime_session | richtext_dot_anomaly_dot_mdlive_error | richtext_dot_anomaly_dot_mdlive_slow | richtext_dot_anomaly_dot_slow_update | richtext_dot_cm6_dot_activity | richtext_dot_cm6_dot_focus | richtext_dot_cm6_dot_step | richtext_dot_cm6_dot_transaction | richtext_dot_command | richtext_dot_host_swap | richtext_dot_ime_dot_session | richtext_dot_mdlive_dot_composing_defer | richtext_dot_mdlive_dot_composing_resume | richtext_dot_mdlive_dot_rebuild | richtext_dot_mdlive_dot_summary | richtext_dot_mode_dot_source | richtext_dot_paste | richtext_dot_remote_sync | richtext_dot_vim_dot_mode | signals_dot_action_completed | signals_dot_action_failed | signals_dot_client_dropped | signals_dot_continuity_dot_blank_page | signals_dot_continuity_dot_layout_jump | signals_dot_continuity_dot_placeholder_flash | signals_dot_continuity_dot_placeholder_reentry | signals_dot_spool_unavailable | signals_dot_unknown_code | transcript_dot_scroll_dot_anchor | transcript_dot_scroll_dot_anomaly_dot_detach_snapback | transcript_dot_scroll_dot_anomaly_dot_follow_drift | transcript_dot_scroll_dot_anomaly_dot_prepend_jump_recovered | transcript_dot_scroll_dot_anomaly_dot_render_pause_stuck | transcript_dot_scroll_dot_anomaly_dot_restore_timeout | transcript_dot_scroll_dot_anomaly_dot_scrollback_failed | transcript_dot_scroll_dot_anomaly_dot_stalled_swipe | transcript_dot_scroll_dot_anomaly_dot_unexpected_jump | transcript_dot_scroll_dot_follow | transcript_dot_scroll_dot_gesture | transcript_dot_scroll_dot_gesture_start | transcript_dot_scroll_dot_live_window | transcript_dot_scroll_dot_scrollback | transcript_dot_scroll_dot_viewport_restore | transcript_dot_viewport_restore_dot_offset_fallback | transcript_dot_viewport_restore_dot_timeout", raw);
}

export type T_UiLevel = "warning" | "error" | "critical";

export function decodeUiLevel(raw: unknown): T_UiLevel | Refusal {
  return raw === "warning" || raw === "error" || raw === "critical" ? raw : new Refusal("", "warning | error | critical", raw);
}

export type T_UiFailure = { readonly index: T_UiIndex; readonly ts_ms: T_Count; readonly code: T_UiCode; readonly level: T_UiLevel; readonly trace_id?: T_UiDigest };

export function decodeUiFailure(raw: unknown): T_UiFailure | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["index", "ts_ms", "code", "level", "trace_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "index")) return new Refusal("index", "required");
  const v_index = decodeUiIndex(raw["index"]);
  if (v_index instanceof Refusal) return v_index.at("index");
  if (!Object.hasOwn(raw, "ts_ms")) return new Refusal("ts_ms", "required");
  const v_ts_ms = decodeCount(raw["ts_ms"]);
  if (v_ts_ms instanceof Refusal) return v_ts_ms.at("ts_ms");
  if (!Object.hasOwn(raw, "code")) return new Refusal("code", "required");
  const v_code = decodeUiCode(raw["code"]);
  if (v_code instanceof Refusal) return v_code.at("code");
  if (!Object.hasOwn(raw, "level")) return new Refusal("level", "required");
  const v_level = decodeUiLevel(raw["level"]);
  if (v_level instanceof Refusal) return v_level.at("level");
  const v_trace_id = Object.hasOwn(raw, "trace_id") ? decodeUiDigest(raw["trace_id"]) : undefined;
  if (v_trace_id instanceof Refusal) return v_trace_id.at("trace_id");
  return { index: v_index, ts_ms: v_ts_ms, code: v_code, level: v_level, ...(v_trace_id === undefined ? {} : { trace_id: v_trace_id }) };
}

export type T_UiFailures = readonly T_UiFailure[];

export function decodeUiFailures(raw: unknown): T_UiFailures | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_UiFailure>();
  for (const item of raw) {
    const value = decodeUiFailure(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_UiBatch = { readonly digest: T_UiDigest; readonly surface: T_UiSurface; readonly build: T_UiBuild; readonly items: T_UiFailures };

export function decodeUiBatch(raw: unknown): T_UiBatch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["digest", "surface", "build", "items"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUiDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "surface")) return new Refusal("surface", "required");
  const v_surface = decodeUiSurface(raw["surface"]);
  if (v_surface instanceof Refusal) return v_surface.at("surface");
  if (!Object.hasOwn(raw, "build")) return new Refusal("build", "required");
  const v_build = decodeUiBuild(raw["build"]);
  if (v_build instanceof Refusal) return v_build.at("build");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeUiFailures(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  return { digest: v_digest, surface: v_surface, build: v_build, items: v_items };
}

export type T_UiRecord = { readonly digest: T_UiDigest; readonly surface: T_UiSurface; readonly build: T_UiBuild; readonly item: T_UiFailure };

export function decodeUiRecord(raw: unknown): T_UiRecord | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["digest", "surface", "build", "item"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUiDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "surface")) return new Refusal("surface", "required");
  const v_surface = decodeUiSurface(raw["surface"]);
  if (v_surface instanceof Refusal) return v_surface.at("surface");
  if (!Object.hasOwn(raw, "build")) return new Refusal("build", "required");
  const v_build = decodeUiBuild(raw["build"]);
  if (v_build instanceof Refusal) return v_build.at("build");
  if (!Object.hasOwn(raw, "item")) return new Refusal("item", "required");
  const v_item = decodeUiFailure(raw["item"]);
  if (v_item instanceof Refusal) return v_item.at("item");
  return { digest: v_digest, surface: v_surface, build: v_build, item: v_item };
}

export type T_UiRecords = readonly T_UiRecord[];

export function decodeUiRecords(raw: unknown): T_UiRecords | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_UiRecord>();
  for (const item of raw) {
    const value = decodeUiRecord(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_UiHistory = { readonly items: T_UiRecords; readonly truncated: T_Flag };

export function decodeUiHistory(raw: unknown): T_UiHistory | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["items", "truncated"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeUiRecords(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { items: v_items, truncated: v_truncated };
}
