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

declare const brand: unique symbol;

export type T_AppCode = string & { readonly [brand]: "SignIn.AppCode" };

export function isAppCode(raw: unknown): raw is T_AppCode {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 43;
}
export function makeAppCode(raw: unknown): T_AppCode | Refusal {
  return isAppCode(raw) ? raw : new Refusal("", "AppCode", raw);
}

export function decodeAppCode(raw: unknown): T_AppCode | Refusal {
  return makeAppCode(raw);
}

export type T_AppExchange = { readonly code: T_AppCode; readonly verifier: T_Verifier };

export function decodeAppExchange(raw: unknown): T_AppExchange | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["code", "verifier"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "code")) return new Refusal("code", "required");
  const v_code = decodeAppCode(raw["code"]);
  if (v_code instanceof Refusal) return v_code.at("code");
  if (!Object.hasOwn(raw, "verifier")) return new Refusal("verifier", "required");
  const v_verifier = decodeVerifier(raw["verifier"]);
  if (v_verifier instanceof Refusal) return v_verifier.at("verifier");
  return { code: v_code, verifier: v_verifier };
}

export type T_AppFlag = string & { readonly [brand]: "SignIn.AppFlag" };

export function isAppFlag(raw: unknown): raw is T_AppFlag {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1;
}
export function makeAppFlag(raw: unknown): T_AppFlag | Refusal {
  return isAppFlag(raw) ? raw : new Refusal("", "AppFlag", raw);
}

export function decodeAppFlag(raw: unknown): T_AppFlag | Refusal {
  return makeAppFlag(raw);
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

export type T_SignInQuery = { readonly app?: T_AppFlag; readonly challenge?: T_AppCode };

export function decodeSignInQuery(raw: unknown): T_SignInQuery | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["app", "challenge"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_app = Object.hasOwn(raw, "app") ? decodeAppFlag(raw["app"]) : undefined;
  if (v_app instanceof Refusal) return v_app.at("app");
  const v_challenge = Object.hasOwn(raw, "challenge") ? decodeAppCode(raw["challenge"]) : undefined;
  if (v_challenge instanceof Refusal) return v_challenge.at("challenge");
  return { ...(v_app === undefined ? {} : { app: v_app }), ...(v_challenge === undefined ? {} : { challenge: v_challenge }) };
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

export type T_Verifier = string & { readonly [brand]: "SignIn.Verifier" };

export function isVerifier(raw: unknown): raw is T_Verifier {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 128;
}
export function makeVerifier(raw: unknown): T_Verifier | Refusal {
  return isVerifier(raw) ? raw : new Refusal("", "Verifier", raw);
}

export function decodeVerifier(raw: unknown): T_Verifier | Refusal {
  return makeVerifier(raw);
}
