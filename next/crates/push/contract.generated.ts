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

let newer = false;
/** Reads an answer of a service that can be newer than this page. A field that
 * only the newer one knows is left out; everything else is checked as always. */
export function fromService<T>(read: () => T): T {
  newer = true;
  try {
    return read();
  } finally {
    newer = false;
  }
}

declare const brand: unique symbol;

export type T_Choices = { readonly input: T_Flag; readonly error: T_Flag; readonly completed: T_Flag };

export function decodeChoices(raw: unknown): T_Choices | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["input", "error", "completed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "input")) return new Refusal("input", "required");
  const v_input = decodeFlag(raw["input"]);
  if (v_input instanceof Refusal) return v_input.at("input");
  if (!Object.hasOwn(raw, "error")) return new Refusal("error", "required");
  const v_error = decodeFlag(raw["error"]);
  if (v_error instanceof Refusal) return v_error.at("error");
  if (!Object.hasOwn(raw, "completed")) return new Refusal("completed", "required");
  const v_completed = decodeFlag(raw["completed"]);
  if (v_completed instanceof Refusal) return v_completed.at("completed");
  return { input: v_input, error: v_error, completed: v_completed };
}

export type T_Choose = { readonly tag: T_ChooseTag; readonly operation: T_Id; readonly endpoint: T_Endpoint; readonly choices: T_Choices };

export function decodeChoose(raw: unknown): T_Choose | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "endpoint", "choices"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeChooseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "endpoint")) return new Refusal("endpoint", "required");
  const v_endpoint = decodeEndpoint(raw["endpoint"]);
  if (v_endpoint instanceof Refusal) return v_endpoint.at("endpoint");
  if (!Object.hasOwn(raw, "choices")) return new Refusal("choices", "required");
  const v_choices = decodeChoices(raw["choices"]);
  if (v_choices instanceof Refusal) return v_choices.at("choices");
  return { tag: v_tag, operation: v_operation, endpoint: v_endpoint, choices: v_choices };
}

export type T_ChooseTag = "choose";

export function decodeChooseTag(raw: unknown): T_ChooseTag | Refusal {
  return raw === "choose" ? raw : refusal;
}

export type T_Chosen = { readonly tag: T_ChosenTag; readonly choices: T_Choices };

export function decodeChosen(raw: unknown): T_Chosen | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "choices"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeChosenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "choices")) return new Refusal("choices", "required");
  const v_choices = decodeChoices(raw["choices"]);
  if (v_choices instanceof Refusal) return v_choices.at("choices");
  return { tag: v_tag, choices: v_choices };
}

export type T_ChosenTag = "chosen";

export function decodeChosenTag(raw: unknown): T_ChosenTag | Refusal {
  return raw === "chosen" ? raw : refusal;
}

export type T_Contract = { readonly command: T_Request; readonly state: T_Replies; readonly effects: T_Notice };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state", "effects"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeReplies(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "effects")) return new Refusal("effects", "required");
  const v_effects = decodeNotice(raw["effects"]);
  if (v_effects instanceof Refusal) return v_effects.at("effects");
  return { command: v_command, state: v_state, effects: v_effects };
}

export type T_Endpoint = string & { readonly [brand]: "Push.Endpoint" };

export function isEndpoint(raw: unknown): raw is T_Endpoint {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 2048;
}
export function makeEndpoint(raw: unknown): T_Endpoint | Refusal {
  return isEndpoint(raw) ? raw : new Refusal("", "Endpoint", raw);
}

export function decodeEndpoint(raw: unknown): T_Endpoint | Refusal {
  return makeEndpoint(raw);
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Push.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 128 && "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:-".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : new Refusal("", "Id", raw);
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Key = string & { readonly [brand]: "Push.Key" };

export function isKey(raw: unknown): raw is T_Key {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 128;
}
export function makeKey(raw: unknown): T_Key | Refusal {
  return isKey(raw) ? raw : new Refusal("", "Key", raw);
}

export function decodeKey(raw: unknown): T_Key | Refusal {
  return makeKey(raw);
}

export type T_Keys = { readonly auth: T_Key; readonly p256dh: T_Key };

export function decodeKeys(raw: unknown): T_Keys | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["auth", "p256dh"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "auth")) return new Refusal("auth", "required");
  const v_auth = decodeKey(raw["auth"]);
  if (v_auth instanceof Refusal) return v_auth.at("auth");
  if (!Object.hasOwn(raw, "p256dh")) return new Refusal("p256dh", "required");
  const v_p256dh = decodeKey(raw["p256dh"]);
  if (v_p256dh instanceof Refusal) return v_p256dh.at("p256dh");
  return { auth: v_auth, p256dh: v_p256dh };
}

export type T_Kind = "approval" | "question" | "finished" | "failed" | "limit";

export function decodeKind(raw: unknown): T_Kind | Refusal {
  return raw === "approval" || raw === "question" || raw === "finished" || raw === "failed" || raw === "limit" ? raw : new Refusal("", "approval | question | finished | failed | limit", raw);
}

export type T_Notice = { readonly session: T_Id; readonly kind: T_Kind };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "kind"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  return { session: v_session, kind: v_kind };
}

export type T_ReadChoices = { readonly tag: T_ChosenTag; readonly endpoint: T_Endpoint };

export function decodeReadChoices(raw: unknown): T_ReadChoices | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "endpoint"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeChosenTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "endpoint")) return new Refusal("endpoint", "required");
  const v_endpoint = decodeEndpoint(raw["endpoint"]);
  if (v_endpoint instanceof Refusal) return v_endpoint.at("endpoint");
  return { tag: v_tag, endpoint: v_endpoint };
}

export type T_Remove = { readonly tag: T_RemoveTag; readonly operation: T_Id; readonly endpoint: T_Endpoint };

export function decodeRemove(raw: unknown): T_Remove | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "endpoint"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRemoveTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "endpoint")) return new Refusal("endpoint", "required");
  const v_endpoint = decodeEndpoint(raw["endpoint"]);
  if (v_endpoint instanceof Refusal) return v_endpoint.at("endpoint");
  return { tag: v_tag, operation: v_operation, endpoint: v_endpoint };
}

export type T_RemoveTag = "remove";

export function decodeRemoveTag(raw: unknown): T_RemoveTag | Refusal {
  return raw === "remove" ? raw : refusal;
}

export type T_Replies = { readonly stored: T_Stored; readonly chosen: T_Chosen; readonly key: T_ServerKey };

export function decodeReplies(raw: unknown): T_Replies | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["stored", "chosen", "key"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "stored")) return new Refusal("stored", "required");
  const v_stored = decodeStored(raw["stored"]);
  if (v_stored instanceof Refusal) return v_stored.at("stored");
  if (!Object.hasOwn(raw, "chosen")) return new Refusal("chosen", "required");
  const v_chosen = decodeChosen(raw["chosen"]);
  if (v_chosen instanceof Refusal) return v_chosen.at("chosen");
  if (!Object.hasOwn(raw, "key")) return new Refusal("key", "required");
  const v_key = decodeServerKey(raw["key"]);
  if (v_key instanceof Refusal) return v_key.at("key");
  return { stored: v_stored, chosen: v_chosen, key: v_key };
}

export type T_Request = T_Subscribe | T_Remove | T_Choose | T_ReadChoices;

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "subscribe": return decodeSubscribe(raw);
    case "remove": return decodeRemove(raw);
    case "choose": return decodeChoose(raw);
    case "chosen": return decodeReadChoices(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_ServerKey = { readonly public_key: T_Key };

export function decodeServerKey(raw: unknown): T_ServerKey | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["public_key"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "public_key")) return new Refusal("public_key", "required");
  const v_public_key = decodeKey(raw["public_key"]);
  if (v_public_key instanceof Refusal) return v_public_key.at("public_key");
  return { public_key: v_public_key };
}

export type T_Stored = { readonly tag: T_StoredTag; readonly operation: T_Id };

export function decodeStored(raw: unknown): T_Stored | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeStoredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { tag: v_tag, operation: v_operation };
}

export type T_StoredTag = "stored";

export function decodeStoredTag(raw: unknown): T_StoredTag | Refusal {
  return raw === "stored" ? raw : refusal;
}

export type T_Subscribe = { readonly tag: T_SubscribeTag; readonly operation: T_Id; readonly endpoint: T_Endpoint; readonly keys: T_Keys };

export function decodeSubscribe(raw: unknown): T_Subscribe | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "endpoint", "keys"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSubscribeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "endpoint")) return new Refusal("endpoint", "required");
  const v_endpoint = decodeEndpoint(raw["endpoint"]);
  if (v_endpoint instanceof Refusal) return v_endpoint.at("endpoint");
  if (!Object.hasOwn(raw, "keys")) return new Refusal("keys", "required");
  const v_keys = decodeKeys(raw["keys"]);
  if (v_keys instanceof Refusal) return v_keys.at("keys");
  return { tag: v_tag, operation: v_operation, endpoint: v_endpoint, keys: v_keys };
}

export type T_SubscribeTag = "subscribe";

export function decodeSubscribeTag(raw: unknown): T_SubscribeTag | Refusal {
  return raw === "subscribe" ? raw : refusal;
}
