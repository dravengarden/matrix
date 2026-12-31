// Pack public program files once, at the highest level: no host could spend
// this time on a request. Reads lines "FILE<tab>OUTPUT" from the input.
import { readFileSync, writeFileSync } from "node:fs";
import { promisify } from "node:util";
import { brotliCompress, brotliDecompressSync, constants } from "node:zlib";

const pack = promisify(brotliCompress);
const jobs = readFileSync(0, "utf8").split("\n").filter(Boolean).map((line) => line.split("\t"));
await Promise.all(Array.from({ length: 4 }, async () => {
  for (let job; (job = jobs.pop());) {
    const plain = readFileSync(job[0]);
    const packed = await pack(plain, { params: {
      [constants.BROTLI_PARAM_QUALITY]: 11,
      [constants.BROTLI_PARAM_LGWIN]: 22,
      [constants.BROTLI_PARAM_SIZE_HINT]: plain.length,
    } });
    if (!brotliDecompressSync(packed).equals(plain)) throw new Error(`not the same file: ${job[0]}`);
    writeFileSync(job[1], packed);
  }
}));
