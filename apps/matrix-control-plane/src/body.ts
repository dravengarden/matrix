/** Reads at most `max` bytes, and lets go of the rest. */
export async function readLimited(
  stream: ReadableStream<Uint8Array> | null,
  max: number,
): Promise<Uint8Array | "too long" | "aborted"> {
  if (stream === null) return new Uint8Array();
  const reader = stream.getReader();
  const joined = new Uint8Array(max);
  let length = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return joined.slice(0, length);
      if (length + value.length > max) {
        await reader.cancel();
        return "too long";
      }
      joined.set(value, length);
      length += value.length;
    }
  } catch {
    return "aborted";
  }
}
