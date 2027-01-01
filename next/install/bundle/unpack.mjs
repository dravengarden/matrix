// Prints the digest of what each packed file holds. Reads one path per line.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { brotliDecompressSync } from "node:zlib";

const limit = Number(process.argv[2]);
const held = {};
for (const path of readFileSync(0, "utf8").split("\n").filter(Boolean)) {
  try {
    const plain = brotliDecompressSync(readFileSync(path), { maxOutputLength: limit });
    held[path] = createHash("sha256").update(plain).digest("hex");
  } catch {
    held[path] = null;
  }
}
process.stdout.write(JSON.stringify(held));
