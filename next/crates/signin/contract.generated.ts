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
