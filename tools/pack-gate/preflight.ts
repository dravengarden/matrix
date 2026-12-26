import { join } from "node:path";
import { strictJson } from "../../contracts/strict-json.ts";
import { type Candidate, check, digest, record } from "./build.ts";

export type Fits = (entry: string, value: unknown) => boolean;

function decoder(value: unknown): value is (raw: unknown) => unknown {
  return typeof value === "function";
}

// Read only the entry points from the verified T1 descriptor. Use its generated
// decoders for all values, including historical rows. Never infer a reader from a row.
export async function readers(dir: string, hash: string): Promise<Fits> {
  const bytes = await Bun.file(join(dir, hash + ".json")).text();
  check(digest(bytes) === hash, "descriptor digest mismatch");
  const descriptor = strictJson(bytes, 256 * 1024, 24);
  check(record(descriptor) && record(descriptor["types"]), "invalid descriptor");
  const root = descriptor["types"]["Contract"];
  check(record(root) && Array.isArray(root["fields"]), "missing Contract");
  const generated: unknown = await import(join(dir, "contract.generated.ts"));
  check(record(generated), "missing generated module");
  const refusal = generated["Refusal"];
  check(typeof refusal === "function", "missing Refusal");
  const decoders = new Map<string, (raw: unknown) => boolean>();
  for (const field of root["fields"]) {
    check(
      record(field) && typeof field["name"] === "string" && typeof field["type"] === "string",
      "invalid contract entry",
    );
    const decode = generated["decode" + field["type"]];
    check(decoder(decode), "missing decoder");
    decoders.set(field["name"], (value) => !(decode(value) instanceof refusal));
  }
  return (entry, value) => decoders.get(entry)?.(value) ?? false;
}

export function preflight(
  candidate: Pick<Candidate, "name" | "contract" | "prefix">,
  snapshot: unknown,
  fits: Fits,
): { readonly checked: number; readonly brokenParked: readonly number[] } {
  check(
    record(snapshot) &&
      snapshot["component"] === candidate.name &&
      snapshot["prefix"] === candidate.prefix,
    "component mismatch",
  );
  for (const pin of ["active", "previous", "baseline", "previousHost"]) {
    check(snapshot[pin] === candidate.contract, "contract differs from " + pin);
  }
  const rows = snapshot["rows"];
  check(Array.isArray(rows), "missing stored samples");
  const brokenParked: number[] = [];
  for (const [index, row] of rows.entries()) {
    check(record(row) && Object.hasOwn(row, "body"), "invalid stored row " + index);
    check(Buffer.byteLength(JSON.stringify(row["body"])) <= 1024 * 1024, "oversized row " + index);
    const kind = row["kind"];
    const entry =
      kind === "state"
        ? "state"
        : kind === "openEffect"
          ? "effects"
          : kind === "queued" || kind === "parked" || kind === "wake" || kind === "report"
            ? "command"
            : null;
    check(entry !== null, "unknown stored row " + index);
    if (!fits(entry, row["body"])) {
      // Identical readers mean an unreadable parked command fits neither version.
      if (kind === "parked") brokenParked.push(index);
      else throw new Error("unreadable " + kind + " at row " + index);
    }
  }
  return { checked: rows.length, brokenParked };
}
