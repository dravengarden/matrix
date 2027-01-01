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

export type T_BrowserGrant = { readonly current: T_Current; readonly expires_ms: T_Milliseconds };

export function decodeBrowserGrant(raw: unknown): T_BrowserGrant | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["current", "expires_ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "current")) return new Refusal("current", "required");
  const v_current = decodeCurrent(raw["current"]);
  if (v_current instanceof Refusal) return v_current.at("current");
  if (!Object.hasOwn(raw, "expires_ms")) return new Refusal("expires_ms", "required");
  const v_expires_ms = decodeMilliseconds(raw["expires_ms"]);
  if (v_expires_ms instanceof Refusal) return v_expires_ms.at("expires_ms");
  return { current: v_current, expires_ms: v_expires_ms };
}

export type T_BrowserGrants = readonly T_BrowserGrant[];

export function decodeBrowserGrants(raw: unknown): T_BrowserGrants | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_BrowserGrant>();
  for (const item of raw) {
    const value = decodeBrowserGrant(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_BrowserInventory = { readonly sessions: T_BrowserGrants };

export function decodeBrowserInventory(raw: unknown): T_BrowserInventory | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sessions"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeBrowserGrants(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  return { sessions: v_sessions };
}

export type T_BrowserSession = { readonly person: T_Subject; readonly expires_ms: T_Milliseconds };

export function decodeBrowserSession(raw: unknown): T_BrowserSession | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["person", "expires_ms"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "person")) return new Refusal("person", "required");
  const v_person = decodeSubject(raw["person"]);
  if (v_person instanceof Refusal) return v_person.at("person");
  if (!Object.hasOwn(raw, "expires_ms")) return new Refusal("expires_ms", "required");
  const v_expires_ms = decodeMilliseconds(raw["expires_ms"]);
  if (v_expires_ms instanceof Refusal) return v_expires_ms.at("expires_ms");
  return { person: v_person, expires_ms: v_expires_ms };
}

export type T_CallbackUri = string & { readonly [brand]: "SignIn.CallbackUri" };

export function isCallbackUri(raw: unknown): raw is T_CallbackUri {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 2048;
}
export function makeCallbackUri(raw: unknown): T_CallbackUri | Refusal {
  return isCallbackUri(raw) ? raw : new Refusal("", "CallbackUri", raw);
}

export function decodeCallbackUri(raw: unknown): T_CallbackUri | Refusal {
  return makeCallbackUri(raw);
}

export type T_Contract = { readonly state: T_BrowserSession };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeBrowserSession(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { state: v_state };
}

export type T_Current = boolean;

export function decodeCurrent(raw: unknown): T_Current | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Issuer = string & { readonly [brand]: "SignIn.Issuer" };

export function isIssuer(raw: unknown): raw is T_Issuer {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 256;
}
export function makeIssuer(raw: unknown): T_Issuer | Refusal {
  return isIssuer(raw) ? raw : new Refusal("", "Issuer", raw);
}

export function decodeIssuer(raw: unknown): T_Issuer | Refusal {
  return makeIssuer(raw);
}

export type T_KeyId = string & { readonly [brand]: "SignIn.KeyId" };

export function isKeyId(raw: unknown): raw is T_KeyId {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 43;
}
export function makeKeyId(raw: unknown): T_KeyId | Refusal {
  return isKeyId(raw) ? raw : new Refusal("", "KeyId", raw);
}

export function decodeKeyId(raw: unknown): T_KeyId | Refusal {
  return makeKeyId(raw);
}

export type T_Milliseconds = number & { readonly [brand]: "SignIn.Milliseconds" };

export function isMilliseconds(raw: unknown): raw is T_Milliseconds {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeMilliseconds(raw: unknown): T_Milliseconds | Refusal {
  return isMilliseconds(raw) ? raw : new Refusal("", "Milliseconds", raw);
}

export function decodeMilliseconds(raw: unknown): T_Milliseconds | Refusal {
  return makeMilliseconds(raw);
}

export type T_PrincipalId = string & { readonly [brand]: "SignIn.PrincipalId" };

export function isPrincipalId(raw: unknown): raw is T_PrincipalId {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 22;
}
export function makePrincipalId(raw: unknown): T_PrincipalId | Refusal {
  return isPrincipalId(raw) ? raw : new Refusal("", "PrincipalId", raw);
}

export function decodePrincipalId(raw: unknown): T_PrincipalId | Refusal {
  return makePrincipalId(raw);
}

export type T_Protocol = "v4" | "v1";

export function decodeProtocol(raw: unknown): T_Protocol | Refusal {
  return raw === "v4" || raw === "v1" ? raw : new Refusal("", "v4 | v1", raw);
}

export type T_Subject = string & { readonly [brand]: "SignIn.Subject" };

export function isSubject(raw: unknown): raw is T_Subject {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 512;
}
export function makeSubject(raw: unknown): T_Subject | Refusal {
  return isSubject(raw) ? raw : new Refusal("", "Subject", raw);
}

export function decodeSubject(raw: unknown): T_Subject | Refusal {
  return makeSubject(raw);
}

export type T_V1Profile = { readonly issuer: T_Issuer; readonly principal_id: T_PrincipalId; readonly kid: T_KeyId; readonly callback_uri: T_CallbackUri; readonly subject: T_Subject };

export function decodeV1Profile(raw: unknown): T_V1Profile | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["issuer", "principal_id", "kid", "callback_uri", "subject"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "issuer")) return new Refusal("issuer", "required");
  const v_issuer = decodeIssuer(raw["issuer"]);
  if (v_issuer instanceof Refusal) return v_issuer.at("issuer");
  if (!Object.hasOwn(raw, "principal_id")) return new Refusal("principal_id", "required");
  const v_principal_id = decodePrincipalId(raw["principal_id"]);
  if (v_principal_id instanceof Refusal) return v_principal_id.at("principal_id");
  if (!Object.hasOwn(raw, "kid")) return new Refusal("kid", "required");
  const v_kid = decodeKeyId(raw["kid"]);
  if (v_kid instanceof Refusal) return v_kid.at("kid");
  if (!Object.hasOwn(raw, "callback_uri")) return new Refusal("callback_uri", "required");
  const v_callback_uri = decodeCallbackUri(raw["callback_uri"]);
  if (v_callback_uri instanceof Refusal) return v_callback_uri.at("callback_uri");
  if (!Object.hasOwn(raw, "subject")) return new Refusal("subject", "required");
  const v_subject = decodeSubject(raw["subject"]);
  if (v_subject instanceof Refusal) return v_subject.at("subject");
  return { issuer: v_issuer, principal_id: v_principal_id, kid: v_kid, callback_uri: v_callback_uri, subject: v_subject };
}
