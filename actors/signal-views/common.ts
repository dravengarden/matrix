export function bytes(value: unknown): number {
  return new TextEncoder().encode(JSON.stringify(value)).length;
}

// Rust string ordering is UTF-8 byte order, including non-BMP labels.
export function compare(a: string, b: string): number {
  const encoder = new TextEncoder();
  const right = encoder.encode(b);
  for (const [i, byte] of encoder.encode(a).entries()) {
    const other = right[i];
    if (other === undefined) return 1;
    if (byte !== other) return byte - other;
  }
  return encoder.encode(a).length - right.length;
}
