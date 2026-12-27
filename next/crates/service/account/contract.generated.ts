// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
  readonly field: string;
  readonly rule: string;
  readonly value: unknown;
  constructor(field: string = "", rule: string = "invalid type", value?: unknown) {
    this.field = field;
    this.rule = rule;
    this.value = value;
  }
  at(field: string): Refusal {
    return new Refusal(field + (this.field === "" ? "" : "." + this.field), this.rule, this.value);
  }
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_AccountCommand = T_AccountStatus | T_OpenAccount | T_ConfirmLogin | T_ReleaseHold | T_Handover | T_BrakeSeen;

export function decodeAccountCommand(raw: unknown): T_AccountCommand | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "status": return decodeAccountStatus(raw);
    case "open": return decodeOpenAccount(raw);
    case "login": return decodeConfirmLogin(raw);
    case "release": return decodeReleaseHold(raw);
    case "handover": return decodeHandover(raw);
    case "brake_seen": return decodeBrakeSeen(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_AccountHold = { readonly id: T_Id; readonly reason: T_Body; readonly releasable: T_Flag; readonly group?: T_Body };

export function decodeAccountHold(raw: unknown): T_AccountHold | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "reason", "releasable", "group"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  if (!Object.hasOwn(raw, "releasable")) return new Refusal("releasable", "required");
  const v_releasable = decodeFlag(raw["releasable"]);
  if (v_releasable instanceof Refusal) return v_releasable.at("releasable");
  const v_group = Object.hasOwn(raw, "group") ? decodeBody(raw["group"]) : undefined;
  if (v_group instanceof Refusal) return v_group.at("group");
  return { id: v_id, reason: v_reason, releasable: v_releasable, ...(v_group === undefined ? {} : { group: v_group }) };
}

export type T_AccountStatus = { readonly tag: T_StatusTag };

export function decodeAccountStatus(raw: unknown): T_AccountStatus | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStatusTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_AccountView = { readonly owner: T_Id; readonly login_confirmed: T_Flag; readonly brake_unseen: T_Flag; readonly holds: T_Holds };

export function decodeAccountView(raw: unknown): T_AccountView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["owner", "login_confirmed", "brake_unseen", "holds"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "owner")) return new Refusal("owner", "required");
  const v_owner = decodeId(raw["owner"]);
  if (v_owner instanceof Refusal) return v_owner.at("owner");
  if (!Object.hasOwn(raw, "login_confirmed")) return new Refusal("login_confirmed", "required");
  const v_login_confirmed = decodeFlag(raw["login_confirmed"]);
  if (v_login_confirmed instanceof Refusal) return v_login_confirmed.at("login_confirmed");
  if (!Object.hasOwn(raw, "brake_unseen")) return new Refusal("brake_unseen", "required");
  const v_brake_unseen = decodeFlag(raw["brake_unseen"]);
  if (v_brake_unseen instanceof Refusal) return v_brake_unseen.at("brake_unseen");
  if (!Object.hasOwn(raw, "holds")) return new Refusal("holds", "required");
  const v_holds = decodeHolds(raw["holds"]);
  if (v_holds instanceof Refusal) return v_holds.at("holds");
  return { owner: v_owner, login_confirmed: v_login_confirmed, brake_unseen: v_brake_unseen, holds: v_holds };
}

export type T_Body = string & { readonly [brand]: "Account.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 8192;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : new Refusal("", "Body", raw);
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_BrakeSeen = { readonly tag: T_BrakeSeenTag };

export function decodeBrakeSeen(raw: unknown): T_BrakeSeen | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeBrakeSeenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_BrakeSeenTag = "brake_seen";

export function decodeBrakeSeenTag(raw: unknown): T_BrakeSeenTag | Refusal {
  return raw === "brake_seen" ? raw : refusal;
}

export type T_ConfirmLogin = { readonly tag: T_LoginTag; readonly generation: T_Count };

export function decodeConfirmLogin(raw: unknown): T_ConfirmLogin | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "generation"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeLoginTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "generation")) return new Refusal("generation", "required");
  const v_generation = decodeCount(raw["generation"]);
  if (v_generation instanceof Refusal) return v_generation.at("generation");
  return { tag: v_tag, generation: v_generation };
}

export type T_Contract = { readonly command: T_AccountCommand; readonly state: T_AccountView };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeAccountCommand(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeAccountView(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_Count = number & { readonly [brand]: "Account.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : new Refusal("", "Count", raw);
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Detail = string & { readonly [brand]: "Account.Detail" };

export function isDetail(raw: unknown): raw is T_Detail {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 512;
}
export function makeDetail(raw: unknown): T_Detail | Refusal {
  return isDetail(raw) ? raw : new Refusal("", "Detail", raw);
}

export function decodeDetail(raw: unknown): T_Detail | Refusal {
  return makeDetail(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Handover = { readonly tag: T_HandoverTag; readonly number: T_Count; readonly step: T_StepJson };

export function decodeHandover(raw: unknown): T_Handover | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "number", "step"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHandoverTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "number")) return new Refusal("number", "required");
  const v_number = decodeCount(raw["number"]);
  if (v_number instanceof Refusal) return v_number.at("number");
  if (!Object.hasOwn(raw, "step")) return new Refusal("step", "required");
  const v_step = decodeStepJson(raw["step"]);
  if (v_step instanceof Refusal) return v_step.at("step");
  return { tag: v_tag, number: v_number, step: v_step };
}

export type T_HandoverTag = "handover";

export function decodeHandoverTag(raw: unknown): T_HandoverTag | Refusal {
  return raw === "handover" ? raw : refusal;
}

export type T_Holds = readonly T_AccountHold[];

export function decodeHolds(raw: unknown): T_Holds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1024) return new Refusal("", "length <= 1024", raw.length);
  const values = new Array<T_AccountHold>();
  for (const item of raw) {
    const value = decodeAccountHold(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Id = string & { readonly [brand]: "Account.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_LoginTag = "login";

export function decodeLoginTag(raw: unknown): T_LoginTag | Refusal {
  return raw === "login" ? raw : refusal;
}

export type T_OpenAccount = { readonly tag: T_OpenTag; readonly number: T_Count; readonly approval: T_Detail };

export function decodeOpenAccount(raw: unknown): T_OpenAccount | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "number", "approval"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeOpenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "number")) return new Refusal("number", "required");
  const v_number = decodeCount(raw["number"]);
  if (v_number instanceof Refusal) return v_number.at("number");
  if (!Object.hasOwn(raw, "approval")) return new Refusal("approval", "required");
  const v_approval = decodeDetail(raw["approval"]);
  if (v_approval instanceof Refusal) return v_approval.at("approval");
  return { tag: v_tag, number: v_number, approval: v_approval };
}

export type T_OpenTag = "open";

export function decodeOpenTag(raw: unknown): T_OpenTag | Refusal {
  return raw === "open" ? raw : refusal;
}

export type T_ReleaseHold = { readonly tag: T_ReleaseTag; readonly id: T_Id; readonly reason: T_Body };

export function decodeReleaseHold(raw: unknown): T_ReleaseHold | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "reason"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReleaseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, id: v_id, reason: v_reason };
}

export type T_ReleaseTag = "release";

export function decodeReleaseTag(raw: unknown): T_ReleaseTag | Refusal {
  return raw === "release" ? raw : refusal;
}

export type T_StatusTag = "status";

export function decodeStatusTag(raw: unknown): T_StatusTag | Refusal {
  return raw === "status" ? raw : refusal;
}

export type T_StepJson = string & { readonly [brand]: "Account.StepJson" };

export function isStepJson(raw: unknown): raw is T_StepJson {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 60000;
}
export function makeStepJson(raw: unknown): T_StepJson | Refusal {
  return isStepJson(raw) ? raw : new Refusal("", "StepJson", raw);
}

export function decodeStepJson(raw: unknown): T_StepJson | Refusal {
  return makeStepJson(raw);
}
