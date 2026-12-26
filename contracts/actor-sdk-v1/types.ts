/** Actor Packs exchange plain JSON. Publish binary data separately and pin its ObjectRef. */
export type Json =
  | null
  | boolean
  | number
  | string
  | readonly Json[]
  | { readonly [key: string]: Json };
export interface ObjectRef {
  /** SHA-256 of the published bytes, encoded as 64 lowercase hexadecimal digits. */
  readonly sha256: string;
  readonly sizeBytes: number;
  readonly contentType?: string | undefined;
}

/** Initial state belongs to one actor in one Home. Version starts at zero. */
export interface ActorSpec<TState> {
  readonly actorId: string;
  readonly initialState: TState;
}
export interface ActorSnapshot<TState> {
  readonly actorId: string;
  readonly version: number;
  readonly state: TState;
}

/** One record per committed operation, including operations with no application events. */
export interface LogEntry {
  readonly opId: string;
  readonly version: number;
  readonly events: readonly Json[];
  readonly atMs: number;
}
export interface ActorMessage {
  readonly recipient: string;
  readonly payload: Json;
}
/** UTC milliseconds. Equal deadlines fire in insertion order. */
export interface WakeTimer {
  readonly atMs: number;
  readonly payload: Json;
}

/** Classes 1, 2 and 3 respectively. The Provider determines the recovery contract. */
export type EffectClass = "idempotent" | "authoritative" | "unverifiable";
export type ExecutionState = "prepared" | "running" | "stopped" | "worker_lost" | "abandoned";
export type EffectOutcome =
  | "not_sent"
  | "applied"
  | "not_applied"
  | "unknown"
  | "partially_applied";
export type ReceiptOutcome = Exclude<EffectOutcome, "not_sent" | "unknown">;
export interface EffectIntent {
  /** Stable across all attempts and reconciliations. */
  readonly effectId: string;
  readonly class: EffectClass;
  readonly payload: Json;
}
/** One hold per effect, in integer host accounting units. */
export interface BudgetReservation {
  readonly effectId: string;
  readonly reservedMinor: number;
}
export interface BudgetSettlement {
  readonly reservedMinor: number;
  readonly actualMinor: number;
  readonly refundMinor: number;
  readonly overrunMinor: number;
}
/** Execution and external outcome are independent. Only settlement releases a hold. */
export interface EffectRecord extends EffectIntent, BudgetReservation {
  readonly execution: ExecutionState;
  readonly outcome: EffectOutcome;
  /** Sticky across attempts, including after authoritative non-application evidence. */
  readonly mayHaveSent: boolean;
  readonly attemptGeneration: number;
  readonly sentGeneration: number | null;
  readonly settlement: BudgetSettlement | null;
}

/** resourceId identifies the resource across scopes. Each rebind advances its generation. */
export interface ResourceRequest {
  readonly bindingKey: string;
  readonly kind: string;
  readonly resourceId: string;
  readonly expiresAtMs: number;
  readonly metadata: Json;
}
export interface ResourceBinding extends ResourceRequest {
  readonly ownerActorId: string;
  readonly generation: number;
  readonly released: boolean;
}
export type ResourceChange =
  | { readonly type: "bind"; readonly binding: ResourceRequest }
  | {
      readonly type: "release";
      readonly resourceId: string;
      readonly bindingKey: string;
      readonly generation: number;
    };

/** K1 proposal. The Home supplies authenticated authority, epoch and canonical request digest. */
export interface TransitionEnvelope<TState> {
  readonly actorId: string;
  readonly expectedVersion: number;
  readonly opId: string;
  readonly state?: TState | undefined;
  readonly events: readonly Json[];
  readonly messages: readonly ActorMessage[];
  readonly wakes: readonly WakeTimer[];
  readonly effects: readonly EffectIntent[];
  readonly resources: readonly ResourceChange[];
  readonly reservations: readonly BudgetReservation[];
  readonly objects: readonly ObjectRef[];
}

export type PackOrigin = "first_party" | "third_party";
/** actor_pack denotes a TypeScript Actor Pack. */
export type PackKind = "actor_pack" | "other";
export type PackCapability = "read" | "secret" | "custody" | "deploy" | "netmap" | "host-admin";
export type PermissionLevel = "normal" | "cardea_approved";
export interface PackManifest {
  readonly origin: PackOrigin;
  readonly kind: PackKind;
  readonly artifactDigest: string;
  /** Complete set held after deployment, including retained privileges. */
  readonly heldCapabilities: readonly PackCapability[];
}

export function isSha256(value: unknown): value is string {
  return typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
}

/** Advisory only. The host checks the actual artifact and consumes matching approval. */
export function classifyPackDeploy(pack: PackManifest): PermissionLevel {
  if (
    pack?.origin !== "first_party" ||
    pack.kind !== "actor_pack" ||
    !isSha256(pack.artifactDigest) ||
    !Array.isArray(pack.heldCapabilities)
  )
    return "cardea_approved";
  for (const capability of pack.heldCapabilities)
    if (capability !== "read") return "cardea_approved";
  return "normal";
}

/** Only the host activator can establish the accepted release and reader compatibility. */
export function isRollbackExempt(
  targetDigest: string,
  lastAcceptedDigest: string,
  readerFloorSatisfied: boolean,
): boolean {
  return (
    readerFloorSatisfied === true && isSha256(targetDigest) && targetDigest === lastAcceptedDigest
  );
}

/** The Pack entry point is called by the v1 host. This describes the caller's
 * obligation, not a decoder for arbitrary HTTP requests. */
export interface HostRequest<Body> {
  readonly method: string;
  readonly url: string;
  json(): Promise<Body>;
}
