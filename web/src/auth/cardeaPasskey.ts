import { isNativeShell } from "../nativeShell";
import { hasNativeExternalOpener } from "../openExternal";

export interface SerializedCardeaPasskeyDescriptor {
  readonly type: "public-key";
  readonly id: string;
  readonly transports?: AuthenticatorTransport[];
}

export interface SerializedCardeaPasskeyRequestOptions {
  readonly challenge: string;
  readonly rpId?: string;
  readonly timeout?: number;
  readonly userVerification?: UserVerificationRequirement;
  readonly allowCredentials?: readonly SerializedCardeaPasskeyDescriptor[];
}

export interface CardeaPasskeyOptionsResponse {
  readonly publicKey: SerializedCardeaPasskeyRequestOptions;
  readonly expires_in: number;
}

export interface SerializedCardeaAssertionResponse {
  readonly id: string;
  readonly rawId: string;
  readonly type: "public-key";
  readonly authenticatorAttachment?: string;
  readonly response: {
    readonly authenticatorData: string;
    readonly clientDataJSON: string;
    readonly signature: string;
    readonly userHandle?: string;
  };
  readonly clientExtensionResults: AuthenticationExtensionsClientOutputs;
}

function base64urlToBytes(value: string): Uint8Array<ArrayBuffer> {
  const normalized = value.replaceAll("-", "+").replaceAll("_", "/");
  const padded = normalized + "=".repeat((4 - (normalized.length % 4)) % 4);
  const binary = globalThis.atob(padded);
  const buffer = new ArrayBuffer(binary.length);
  const bytes = new Uint8Array(buffer);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

export function bytesToBase64url(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return globalThis.btoa(binary)
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replace(/=+$/u, "");
}

export function cardeaPasskeyOptionsPath(
  startUrl: string,
  providerId: string,
): string {
  return startUrl === "/api/auth/oidc/start"
    ? "/api/auth/oidc/passkey/options"
    : `/api/auth/providers/${encodeURIComponent(providerId)}/passkey/options`;
}

export function cardeaPasskeyVerifyPath(
  startUrl: string,
  providerId: string,
): string {
  return startUrl === "/api/auth/oidc/start"
    ? "/api/auth/oidc/passkey/verify"
    : `/api/auth/providers/${encodeURIComponent(providerId)}/passkey/verify`;
}

export function browserSupportsCardeaPasskey(): boolean {
  if (needsBrowserForCardeaPasskey()) return false;
  return (
    typeof globalThis.window !== "undefined" &&
    typeof globalThis.PublicKeyCredential !== "undefined" &&
    typeof globalThis.navigator !== "undefined" &&
    typeof globalThis.navigator.credentials?.get === "function"
  );
}

/** A native shell cannot present a Cardea passkey: its association covers only
 * the Matrix origin, not the parent domain that the credential belongs to. */
export function needsBrowserForCardeaPasskey(): boolean {
  return isNativeShell() || hasNativeExternalOpener();
}

export function prepareCardeaPasskeyRequestOptions(
  input: SerializedCardeaPasskeyRequestOptions,
): PublicKeyCredentialRequestOptions {
  const options: PublicKeyCredentialRequestOptions = {
    challenge: base64urlToBytes(input.challenge),
    userVerification: input.userVerification ?? "required",
    timeout: input.timeout ?? 120_000,
  };
  if (input.rpId !== undefined && input.rpId !== "") {
    options.rpId = input.rpId;
  }
  if (
    Array.isArray(input.allowCredentials) && input.allowCredentials.length > 0
  ) {
    options.allowCredentials = input.allowCredentials.map((cred) => ({
      type: "public-key",
      id: base64urlToBytes(cred.id),
      ...(cred.transports === undefined ? {} : { transports: cred.transports }),
    }));
  }
  return options;
}

export function serializeCardeaPasskeyAssertion(
  credential: PublicKeyCredential,
): SerializedCardeaAssertionResponse {
  const assertion = credential.response as AuthenticatorAssertionResponse;
  const response: {
    authenticatorData: string;
    clientDataJSON: string;
    signature: string;
    userHandle?: string;
  } = {
    authenticatorData: bytesToBase64url(assertion.authenticatorData),
    clientDataJSON: bytesToBase64url(assertion.clientDataJSON),
    signature: bytesToBase64url(assertion.signature),
  };
  if (assertion.userHandle !== null) {
    response.userHandle = bytesToBase64url(assertion.userHandle);
  }
  return {
    id: credential.id,
    rawId: bytesToBase64url(credential.rawId),
    type: "public-key",
    ...(credential.authenticatorAttachment === null
      ? {}
      : { authenticatorAttachment: credential.authenticatorAttachment }),
    response,
    clientExtensionResults: credential.getClientExtensionResults(),
  };
}

export function formatCardeaPasskeyDiagnostic(err: unknown): {
  readonly name: string;
  readonly message: string;
  readonly summary: string;
} {
  const name = err instanceof Error ? err.name : "";
  const rawMessage = err instanceof Error ? err.message : "";
  const message = rawMessage
    .replace(/[^\w .:/-]/gu, " ")
    .replace(/\s+/gu, " ")
    .trim()
    .slice(0, 88);
  const summary = [name, message].filter(Boolean).join(": ");
  return { name, message, summary };
}
