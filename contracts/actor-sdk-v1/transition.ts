import {
  isSha256,
  type ActorMessage,
  type BudgetReservation,
  type EffectIntent,
  type Json,
  type ObjectRef,
  type ResourceChange,
  type ResourceRequest,
  type TransitionEnvelope,
  type WakeTimer,
} from "./types.ts";

function describe(value: unknown): string {
  try {
    if (typeof value === "object" || typeof value === "string") return JSON.stringify(value);
    if (value === undefined) return "undefined";
    if (typeof value === "function") return value.toString();
    if (
      typeof value === "number" ||
      typeof value === "boolean" ||
      typeof value === "symbol" ||
      typeof value === "bigint"
    )
      return String(value);
    return "[unserializable value]";
  } catch {
    return "[unserializable value]";
  }
}

/** Catch this to repair one specific input. value preserves the original invalid data. */
export class ActorSdkValidationError extends Error {
  readonly field: string;
  readonly constraint: string;
  readonly value: unknown;
  constructor(field: string, constraint: string, value: unknown) {
    super(`${field} must ${constraint}, received ${describe(value)}`);
    this.field = field;
    this.constraint = constraint;
    this.value = value;
    this.name = "ActorSdkValidationError";
  }
}
export function validateIdentifier(field: string, value: string): void {
  if (typeof value !== "string" || value.trim() === "")
    throw new ActorSdkValidationError(field, "be a nonblank string", value);
}
export function validateNonnegativeInteger(field: string, value: number): void {
  if (!Number.isSafeInteger(value) || value < 0)
    throw new ActorSdkValidationError(field, "be a non-negative safe integer", value);
}
export function validateObjectRef(ref: ObjectRef, field = "object"): void {
  if (!isSha256(ref?.sha256))
    throw new ActorSdkValidationError(
      field + ".sha256",
      "be 64 lowercase hexadecimal digits",
      ref?.sha256,
    );
  validateNonnegativeInteger(field + ".sizeBytes", ref.sizeBytes);
  if (ref.contentType !== undefined) validateIdentifier(field + ".contentType", ref.contentType);
}

/** Reject lossy JSON conversions and compare requests independently of object key order. */
export function canonicalJson(
  value: unknown,
  field = "envelope",
  parents: Set<object> = new Set<object>(),
): string {
  if (
    value === null ||
    typeof value === "boolean" ||
    typeof value === "string" ||
    Number.isFinite(value)
  )
    return JSON.stringify(value);
  if (
    typeof value !== "object" ||
    parents.has(value) ||
    (!Array.isArray(value) &&
      Object.getPrototypeOf(value) !== Object.prototype &&
      Object.getPrototypeOf(value) !== null)
  )
    throw new ActorSdkValidationError(field, "be acyclic plain JSON", value);
  parents.add(value);
  const encoded = Array.isArray(value)
    ? "[" +
      Array.from(value, (item, i) => canonicalJson(item, `${field}[${i}]`, parents)).join(",") +
      "]"
    : "{" +
      Object.keys(value)
        .sort()
        .map(
          (key) =>
            JSON.stringify(key) +
            ":" +
            canonicalJson(Reflect.get(value, key), field !== "" ? field + "." + key : key, parents),
        )
        .join(",") +
      "}";
  parents.delete(value);
  return encoded;
}

function unique(keys: Set<string>, field: string, key: string) {
  validateIdentifier(field, key);
  if (keys.has(key))
    throw new ActorSdkValidationError(field, "be unique within this transition", key);
  keys.add(key);
}

/** Validate a proposal and return its canonical JSON for harness replay comparison. */
export function validateTransition(t: TransitionEnvelope<unknown>): string {
  validateIdentifier("actorId", t?.actorId);
  validateIdentifier("opId", t.opId);
  validateNonnegativeInteger("expectedVersion", t.expectedVersion);
  for (const key of [
    "objects",
    "messages",
    "wakes",
    "events",
    "effects",
    "resources",
    "reservations",
  ] as const) {
    if (!Array.isArray(t[key])) throw new ActorSdkValidationError(key, "be an array", t[key]);
  }
  if (t.state !== undefined) canonicalJson(t.state, "state");
  t.events.forEach((event, i) => canonicalJson(event, `events[${i}]`));
  const objects = t.objects.map((object, i) => {
    validateObjectRef(object, `objects[${i}]`);
    const { contentType, ...rest } = object;
    return contentType === undefined ? rest : object;
  });
  t.messages.forEach((message, i) => {
    validateIdentifier(`messages[${i}].recipient`, message?.recipient);
    canonicalJson(message.payload, `messages[${i}].payload`);
  });
  t.wakes.forEach((wake, i) => {
    validateNonnegativeInteger(`wakes[${i}].atMs`, wake?.atMs);
    canonicalJson(wake.payload, `wakes[${i}].payload`);
  });
  const effects = new Set<string>();
  t.effects.forEach((effect, i) => {
    unique(effects, `effects[${i}].effectId`, effect?.effectId);
    if (!["idempotent", "authoritative", "unverifiable"].includes(effect.class))
      throw new ActorSdkValidationError(
        `effects[${i}].class`,
        "be idempotent, authoritative or unverifiable",
        effect.class,
      );
    canonicalJson(effect.payload, `effects[${i}].payload`);
  });
  const reservations = new Set<string>();
  t.reservations.forEach((hold, i) => {
    const field = `reservations[${i}]`;
    unique(reservations, field + ".effectId", hold?.effectId);
    if (!effects.has(hold.effectId))
      throw new ActorSdkValidationError(
        field + ".effectId",
        "reference a proposed effect",
        hold.effectId,
      );
    validateNonnegativeInteger(field + ".reservedMinor", hold.reservedMinor);
  });
  const bindings = new Set<string>();
  const resourceIds = new Set<string>();
  t.resources.forEach((change, i) => {
    const field = `resources[${i}]`;
    const kind = change?.type;
    if (kind === "bind") {
      const b = change.binding;
      unique(bindings, field + ".binding.bindingKey", b?.bindingKey);
      unique(resourceIds, field + ".binding.resourceId", b.resourceId);
      validateIdentifier(field + ".binding.kind", b.kind);
      validateNonnegativeInteger(field + ".binding.expiresAtMs", b.expiresAtMs);
      canonicalJson(b.metadata, field + ".binding.metadata");
    } else if (kind === "release") {
      unique(bindings, field + ".bindingKey", change.bindingKey);
      unique(resourceIds, field + ".resourceId", change.resourceId);
      if (!Number.isSafeInteger(change.generation) || change.generation < 1)
        throw new ActorSdkValidationError(
          field + ".generation",
          "be a positive safe integer",
          change.generation,
        );
    } else throw new ActorSdkValidationError(field + ".type", "be bind or release", kind);
  });
  // Only declared optional fields can be omitted. Undefined payloads remain invalid.
  const { state, ...rest } = t;
  return canonicalJson({ ...(state === undefined ? rest : t), objects }, "");
}

/** Collect one atomic proposal. build() validates and detaches all caller-owned data. */
export class TransitionBuilder<TState = Json> {
  private readonly events: Json[] = [];
  private readonly messages: ActorMessage[] = [];
  private readonly wakes: WakeTimer[] = [];
  private readonly effects: EffectIntent[] = [];
  private readonly resources: ResourceChange[] = [];
  private readonly reservations: BudgetReservation[] = [];
  private readonly objects: ObjectRef[] = [];
  private update: { state?: TState } = {};
  private readonly actorId: string;
  private readonly expectedVersion: number;
  private readonly opId: string;
  constructor(actorId: string, expectedVersion: number, opId: string) {
    this.actorId = actorId;
    this.expectedVersion = expectedVersion;
    this.opId = opId;
  }
  setState(state: TState): this {
    this.update = { state };
    return this;
  }
  appendLog(event: Json): this {
    this.events.push(event);
    return this;
  }
  emitMessage(message: ActorMessage): this {
    this.messages.push(message);
    return this;
  }
  scheduleWake(wake: WakeTimer): this {
    this.wakes.push(wake);
    return this;
  }
  reserveEffect(effect: EffectIntent): this {
    this.effects.push(effect);
    return this;
  }
  bindResource(binding: ResourceRequest): this {
    this.resources.push({ type: "bind", binding });
    return this;
  }
  releaseResource(resourceId: string, bindingKey: string, generation: number): this {
    this.resources.push({ type: "release", resourceId, bindingKey, generation });
    return this;
  }
  reserveBudget(hold: BudgetReservation): this {
    this.reservations.push(hold);
    return this;
  }
  referenceObject(object: ObjectRef): this {
    this.objects.push(object);
    return this;
  }
  build(): TransitionEnvelope<TState> {
    const proposal = {
      actorId: this.actorId,
      expectedVersion: this.expectedVersion,
      opId: this.opId,
      ...this.update,
      events: this.events,
      messages: this.messages,
      wakes: this.wakes,
      effects: this.effects,
      resources: this.resources,
      reservations: this.reservations,
      objects: this.objects,
    };
    validateTransition(proposal);
    return structuredClone(proposal);
  }
}
export function transition<TState = Json>(
  actorId: string,
  expectedVersion: number,
  opId: string,
): TransitionBuilder<TState> {
  return new TransitionBuilder<TState>(actorId, expectedVersion, opId);
}
