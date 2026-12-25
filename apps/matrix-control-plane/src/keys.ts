export const SIGNATURE_BYTES = 64;

function base64url(text: string): Uint8Array<ArrayBuffer> | null {
  try {
    return Uint8Array.fromBase64(text, { alphabet: "base64url" });
  } catch {
    return null;
  }
}

export function signatureBytes(header: string): Uint8Array<ArrayBuffer> | null {
  return /^[\w-]{86}$/.test(header) ? base64url(header) : null;
}

/** Fails if the text is not a point on the curve. */
export async function importKey(pinned: string): Promise<CryptoKey> {
  const point = base64url(pinned);
  if (point === null) throw new Error("a key is not base64url");
  const algorithm = { name: "ECDSA", namedCurve: "P-256" };
  return crypto.subtle.importKey("raw", point, algorithm, false, ["verify"]);
}

/** Only keys of the settings come here, so it stays small. A wrong one is told once. */
const imported = new Map<string, Promise<CryptoKey | null>>();

export function importedKey(node: string, pinned: string): Promise<CryptoKey | null> {
  const known = imported.get(pinned);
  if (known !== undefined) return known;
  const key = importKey(pinned).catch(() => {
    console.error(JSON.stringify({ event: "unusable_key", node }));
    return null;
  });
  imported.set(pinned, key);
  return key;
}
