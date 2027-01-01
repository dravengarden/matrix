// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Id, decodeId, type T_Count, decodeCount, type T_Configs, decodeConfigs, type T_Directory, decodeDirectory, type T_SkillPatch, decodeSkillPatch, type T_SessionPolicy, decodeSessionPolicy } from "./contract.part1.generated.ts";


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
