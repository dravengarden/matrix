// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, brand, record, refusal, type T_Flag, decodeFlag, type T_Id, decodeId, type T_Indexes, decodeIndexes, type T_Count, decodeCount, type T_Original, decodeOriginal, type T_Providers, decodeProviders, type T_Review, decodeReview, type T_Delegation, decodeDelegation, type T_Configs, decodeConfigs, type T_Directory, decodeDirectory } from "./contract.part1.generated.ts";


export type T_Place = string & { readonly [brand]: "Preferences.Place" };

export function isPlace(raw: unknown): raw is T_Place {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4096;
}
export function makePlace(raw: unknown): T_Place | Refusal {
  return isPlace(raw) ? raw : new Refusal("", "Place", raw);
}

export function decodePlace(raw: unknown): T_Place | Refusal {
  return makePlace(raw);
}

export type T_Reader = { readonly enabled: T_Flag; readonly default_mode: T_Id };

export function decodeReader(raw: unknown): T_Reader | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["enabled", "default_mode"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "default_mode")) return new Refusal("default_mode", "required");
  const v_default_mode = decodeId(raw["default_mode"]);
  if (v_default_mode instanceof Refusal) return v_default_mode.at("default_mode");
  return { enabled: v_enabled, default_mode: v_default_mode };
}

export type T_ReaderAgain = { readonly units: T_Indexes };

export function decodeReaderAgain(raw: unknown): T_ReaderAgain | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["units"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "units")) return new Refusal("units", "required");
  const v_units = decodeIndexes(raw["units"]);
  if (v_units instanceof Refusal) return v_units.at("units");
  return { units: v_units };
}

export type T_ReaderFocus = { readonly reader: T_Id; readonly seq: T_Count; readonly visible: T_Indexes; readonly nearby: T_Indexes };

export function decodeReaderFocus(raw: unknown): T_ReaderFocus | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["reader", "seq", "visible", "nearby"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "reader")) return new Refusal("reader", "required");
  const v_reader = decodeId(raw["reader"]);
  if (v_reader instanceof Refusal) return v_reader.at("reader");
  if (!Object.hasOwn(raw, "seq")) return new Refusal("seq", "required");
  const v_seq = decodeCount(raw["seq"]);
  if (v_seq instanceof Refusal) return v_seq.at("seq");
  if (!Object.hasOwn(raw, "visible")) return new Refusal("visible", "required");
  const v_visible = decodeIndexes(raw["visible"]);
  if (v_visible instanceof Refusal) return v_visible.at("visible");
  if (!Object.hasOwn(raw, "nearby")) return new Refusal("nearby", "required");
  const v_nearby = decodeIndexes(raw["nearby"]);
  if (v_nearby instanceof Refusal) return v_nearby.at("nearby");
  return { reader: v_reader, seq: v_seq, visible: v_visible, nearby: v_nearby };
}

export type T_ReaderDocument = { readonly library: T_Place; readonly path: T_Place; readonly lineage: T_Id; readonly revision: T_Count; readonly source: T_Original; readonly frontmatter?: T_Flag; readonly mode: T_Id; readonly focus: T_ReaderFocus };

export function decodeReaderDocument(raw: unknown): T_ReaderDocument | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["library", "path", "lineage", "revision", "source", "frontmatter", "mode", "focus"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "library")) return new Refusal("library", "required");
  const v_library = decodePlace(raw["library"]);
  if (v_library instanceof Refusal) return v_library.at("library");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodePlace(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "lineage")) return new Refusal("lineage", "required");
  const v_lineage = decodeId(raw["lineage"]);
  if (v_lineage instanceof Refusal) return v_lineage.at("lineage");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeOriginal(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  const v_frontmatter = Object.hasOwn(raw, "frontmatter") ? decodeFlag(raw["frontmatter"]) : undefined;
  if (v_frontmatter instanceof Refusal) return v_frontmatter.at("frontmatter");
  if (!Object.hasOwn(raw, "mode")) return new Refusal("mode", "required");
  const v_mode = decodeId(raw["mode"]);
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  if (!Object.hasOwn(raw, "focus")) return new Refusal("focus", "required");
  const v_focus = decodeReaderFocus(raw["focus"]);
  if (v_focus instanceof Refusal) return v_focus.at("focus");
  return { library: v_library, path: v_path, lineage: v_lineage, revision: v_revision, source: v_source, ...(v_frontmatter === undefined ? {} : { frontmatter: v_frontmatter }), mode: v_mode, focus: v_focus };
}

export type T_ReaderUsage = { readonly destination: T_Id; readonly model_name: T_Id; readonly stopped?: T_Id; readonly day_micros: T_Count; readonly day_limit_micros: T_Count; readonly month_micros: T_Count; readonly month_limit_micros: T_Count };

export function decodeReaderUsage(raw: unknown): T_ReaderUsage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["destination", "model_name", "stopped", "day_micros", "day_limit_micros", "month_micros", "month_limit_micros"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "destination")) return new Refusal("destination", "required");
  const v_destination = decodeId(raw["destination"]);
  if (v_destination instanceof Refusal) return v_destination.at("destination");
  if (!Object.hasOwn(raw, "model_name")) return new Refusal("model_name", "required");
  const v_model_name = decodeId(raw["model_name"]);
  if (v_model_name instanceof Refusal) return v_model_name.at("model_name");
  const v_stopped = Object.hasOwn(raw, "stopped") ? decodeId(raw["stopped"]) : undefined;
  if (v_stopped instanceof Refusal) return v_stopped.at("stopped");
  if (!Object.hasOwn(raw, "day_micros")) return new Refusal("day_micros", "required");
  const v_day_micros = decodeCount(raw["day_micros"]);
  if (v_day_micros instanceof Refusal) return v_day_micros.at("day_micros");
  if (!Object.hasOwn(raw, "day_limit_micros")) return new Refusal("day_limit_micros", "required");
  const v_day_limit_micros = decodeCount(raw["day_limit_micros"]);
  if (v_day_limit_micros instanceof Refusal) return v_day_limit_micros.at("day_limit_micros");
  if (!Object.hasOwn(raw, "month_micros")) return new Refusal("month_micros", "required");
  const v_month_micros = decodeCount(raw["month_micros"]);
  if (v_month_micros instanceof Refusal) return v_month_micros.at("month_micros");
  if (!Object.hasOwn(raw, "month_limit_micros")) return new Refusal("month_limit_micros", "required");
  const v_month_limit_micros = decodeCount(raw["month_limit_micros"]);
  if (v_month_limit_micros instanceof Refusal) return v_month_limit_micros.at("month_limit_micros");
  return { destination: v_destination, model_name: v_model_name, ...(v_stopped === undefined ? {} : { stopped: v_stopped }), day_micros: v_day_micros, day_limit_micros: v_day_limit_micros, month_micros: v_month_micros, month_limit_micros: v_month_limit_micros };
}

export type T_ReaderView = { readonly dataset: T_Id; readonly revision: T_Count; readonly values: T_Reader; readonly destination: T_Id };

export function decodeReaderView(raw: unknown): T_ReaderView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "revision", "values", "destination"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "values")) return new Refusal("values", "required");
  const v_values = decodeReader(raw["values"]);
  if (v_values instanceof Refusal) return v_values.at("values");
  if (!Object.hasOwn(raw, "destination")) return new Refusal("destination", "required");
  const v_destination = decodeId(raw["destination"]);
  if (v_destination instanceof Refusal) return v_destination.at("destination");
  return { dataset: v_dataset, revision: v_revision, values: v_values, destination: v_destination };
}

export type T_ReaderWrite = { readonly dataset: T_Id; readonly operation: T_Id; readonly expected_revision: T_Count; readonly values: T_Reader };

export function decodeReaderWrite(raw: unknown): T_ReaderWrite | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "operation", "expected_revision", "values"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "expected_revision")) return new Refusal("expected_revision", "required");
  const v_expected_revision = decodeCount(raw["expected_revision"]);
  if (v_expected_revision instanceof Refusal) return v_expected_revision.at("expected_revision");
  if (!Object.hasOwn(raw, "values")) return new Refusal("values", "required");
  const v_values = decodeReader(raw["values"]);
  if (v_values instanceof Refusal) return v_values.at("values");
  return { dataset: v_dataset, operation: v_operation, expected_revision: v_expected_revision, values: v_values };
}

export type T_SessionRules = { readonly codex_preset?: T_Id; readonly antigravity_preset?: T_Id; readonly memory_tools?: T_Flag; readonly memory_recall?: T_Flag; readonly enabled?: T_Flag; readonly self_calls?: T_Flag; readonly targets?: T_Providers; readonly preferred?: T_Id; readonly per_turn?: T_Count };

export function decodeSessionRules(raw: unknown): T_SessionRules | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["codex_preset", "antigravity_preset", "memory_tools", "memory_recall", "enabled", "self_calls", "targets", "preferred", "per_turn"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_codex_preset = Object.hasOwn(raw, "codex_preset") ? decodeId(raw["codex_preset"]) : undefined;
  if (v_codex_preset instanceof Refusal) return v_codex_preset.at("codex_preset");
  const v_antigravity_preset = Object.hasOwn(raw, "antigravity_preset") ? decodeId(raw["antigravity_preset"]) : undefined;
  if (v_antigravity_preset instanceof Refusal) return v_antigravity_preset.at("antigravity_preset");
  const v_memory_tools = Object.hasOwn(raw, "memory_tools") ? decodeFlag(raw["memory_tools"]) : undefined;
  if (v_memory_tools instanceof Refusal) return v_memory_tools.at("memory_tools");
  const v_memory_recall = Object.hasOwn(raw, "memory_recall") ? decodeFlag(raw["memory_recall"]) : undefined;
  if (v_memory_recall instanceof Refusal) return v_memory_recall.at("memory_recall");
  const v_enabled = Object.hasOwn(raw, "enabled") ? decodeFlag(raw["enabled"]) : undefined;
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  const v_self_calls = Object.hasOwn(raw, "self_calls") ? decodeFlag(raw["self_calls"]) : undefined;
  if (v_self_calls instanceof Refusal) return v_self_calls.at("self_calls");
  const v_targets = Object.hasOwn(raw, "targets") ? decodeProviders(raw["targets"]) : undefined;
  if (v_targets instanceof Refusal) return v_targets.at("targets");
  const v_preferred = Object.hasOwn(raw, "preferred") ? decodeId(raw["preferred"]) : undefined;
  if (v_preferred instanceof Refusal) return v_preferred.at("preferred");
  const v_per_turn = Object.hasOwn(raw, "per_turn") ? decodeCount(raw["per_turn"]) : undefined;
  if (v_per_turn instanceof Refusal) return v_per_turn.at("per_turn");
  return { ...(v_codex_preset === undefined ? {} : { codex_preset: v_codex_preset }), ...(v_antigravity_preset === undefined ? {} : { antigravity_preset: v_antigravity_preset }), ...(v_memory_tools === undefined ? {} : { memory_tools: v_memory_tools }), ...(v_memory_recall === undefined ? {} : { memory_recall: v_memory_recall }), ...(v_enabled === undefined ? {} : { enabled: v_enabled }), ...(v_self_calls === undefined ? {} : { self_calls: v_self_calls }), ...(v_targets === undefined ? {} : { targets: v_targets }), ...(v_preferred === undefined ? {} : { preferred: v_preferred }), ...(v_per_turn === undefined ? {} : { per_turn: v_per_turn }) };
}

export type T_SessionPolicy = { readonly session: T_Id; readonly provider: T_Id; readonly base: T_Count; readonly revision: T_Count; readonly rules?: T_SessionRules };

export function decodeSessionPolicy(raw: unknown): T_SessionPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "provider", "base", "revision", "rules"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCount(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_rules = Object.hasOwn(raw, "rules") ? decodeSessionRules(raw["rules"]) : undefined;
  if (v_rules instanceof Refusal) return v_rules.at("rules");
  return { session: v_session, provider: v_provider, base: v_base, revision: v_revision, ...(v_rules === undefined ? {} : { rules: v_rules }) };
}

export type T_SkillPatch = { readonly review?: T_Review; readonly delegation?: T_Delegation };

export function decodeSkillPatch(raw: unknown): T_SkillPatch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["review", "delegation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_review = Object.hasOwn(raw, "review") ? decodeReview(raw["review"]) : undefined;
  if (v_review instanceof Refusal) return v_review.at("review");
  const v_delegation = Object.hasOwn(raw, "delegation") ? decodeDelegation(raw["delegation"]) : undefined;
  if (v_delegation instanceof Refusal) return v_delegation.at("delegation");
  return { ...(v_review === undefined ? {} : { review: v_review }), ...(v_delegation === undefined ? {} : { delegation: v_delegation }) };
}

export type T_SkillRead = { readonly dataset: T_Id; readonly revision: T_Count; readonly configs: T_Configs; readonly defaults: T_Configs; readonly skills: T_Directory };

export function decodeSkillRead(raw: unknown): T_SkillRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "revision", "configs", "defaults", "skills"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "configs")) return new Refusal("configs", "required");
  const v_configs = decodeConfigs(raw["configs"]);
  if (v_configs instanceof Refusal) return v_configs.at("configs");
  if (!Object.hasOwn(raw, "defaults")) return new Refusal("defaults", "required");
  const v_defaults = decodeConfigs(raw["defaults"]);
  if (v_defaults instanceof Refusal) return v_defaults.at("defaults");
  if (!Object.hasOwn(raw, "skills")) return new Refusal("skills", "required");
  const v_skills = decodeDirectory(raw["skills"]);
  if (v_skills instanceof Refusal) return v_skills.at("skills");
  return { dataset: v_dataset, revision: v_revision, configs: v_configs, defaults: v_defaults, skills: v_skills };
}

export type T_SkillWrite = { readonly dataset: T_Id; readonly operation: T_Id; readonly expected_revision: T_Count; readonly changes: T_SkillPatch };

export function decodeSkillWrite(raw: unknown): T_SkillWrite | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["dataset", "operation", "expected_revision", "changes"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "dataset")) return new Refusal("dataset", "required");
  const v_dataset = decodeId(raw["dataset"]);
  if (v_dataset instanceof Refusal) return v_dataset.at("dataset");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "expected_revision")) return new Refusal("expected_revision", "required");
  const v_expected_revision = decodeCount(raw["expected_revision"]);
  if (v_expected_revision instanceof Refusal) return v_expected_revision.at("expected_revision");
  if (!Object.hasOwn(raw, "changes")) return new Refusal("changes", "required");
  const v_changes = decodeSkillPatch(raw["changes"]);
  if (v_changes instanceof Refusal) return v_changes.at("changes");
  return { dataset: v_dataset, operation: v_operation, expected_revision: v_expected_revision, changes: v_changes };
}

export type T_ToolRead = { readonly session: T_Id; readonly change?: T_SessionPolicy };

export function decodeToolRead(raw: unknown): T_ToolRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "change"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_change = Object.hasOwn(raw, "change") ? decodeSessionPolicy(raw["change"]) : undefined;
  if (v_change instanceof Refusal) return v_change.at("change");
  return { session: v_session, ...(v_change === undefined ? {} : { change: v_change }) };
}
