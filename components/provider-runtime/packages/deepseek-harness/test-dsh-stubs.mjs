// Minimal test-only ESM loader hook providing @deepseek-ai/dsh-* base classes
// so remote-execution.test.mjs runs in `just provider-runtime-scripts` without
// installing the 800 MB @deepseek-ai/dsh tree in the source checkout.
import { registerHooks } from "node:module";

const STUBS = {
  "@deepseek-ai/dsh-fs": `
    export class FsError extends Error {
      constructor(message, code, options) {
        super(message, options);
        this.name = "FsError";
        this.code = code;
      }
    }
    export const FsTargetKey = (k) => k;
    export const FsVersion = (v) => v;
    export class FileSystem {
      constructor(ctx) { this.ctx = ctx; }
    }
  `,
  "@deepseek-ai/dsh-fs-patch": `
    export function applyHunks(content, hunks) {
      let next = content;
      for (const hunk of hunks) {
        if (!next.includes(hunk.find)) {
          return { ok: false, failure: { hunkLineNumber: hunk.line ?? 1, stage: "context" } };
        }
        next = next.replace(hunk.find, hunk.replace);
      }
      return { ok: true, after: next };
    }
  `,
  "@deepseek-ai/dsh-subprocess": `
    export class SubprocessError extends Error {
      constructor(message, code, options) {
        super(message, options);
        this.name = "SubprocessError";
        this.code = code;
      }
    }
    export class SubprocessExecutableNotFoundError extends SubprocessError {
      constructor(message, options) {
        super(message, "SUBPROCESS_EXECUTABLE_NOT_FOUND", options);
      }
    }
    export class SubprocessRuntime {
      constructor(ctx) { this.ctx = ctx; }
    }
  `,
  "@deepseek-ai/dsh-subprocess-local/output": `
    export class OutputCollector {
      constructor(maxBytes) {
        this.maxBytes = maxBytes;
        this.chunks = [];
        this.bytes = 0;
        this.total = 0;
      }
      push(chunk) {
        this.total += chunk.length;
        this.chunks.push(chunk);
        this.bytes += chunk.length;
        while (this.bytes > this.maxBytes) {
          const head = this.chunks[0];
          const excess = this.bytes - this.maxBytes;
          if (head.length <= excess) {
            this.chunks.shift();
            this.bytes -= head.length;
          } else {
            this.chunks[0] = head.subarray(excess);
            this.bytes -= excess;
          }
        }
      }
      readFrom(fromByte) {
        const windowStart = this.total - this.bytes;
        const buf = Buffer.concat(this.chunks);
        const lossy = fromByte < windowStart;
        const slice = lossy ? buf : buf.subarray(fromByte - windowStart);
        return { text: slice.toString("utf8"), nextOffset: this.total, lossy };
      }
      seal() {}
    }
  `,
};

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (Object.hasOwn(STUBS, specifier)) {
      return {
        shortCircuit: true,
        url: `data:text/javascript;base64,${Buffer.from(STUBS[specifier]).toString("base64")}`,
      };
    }
    return nextResolve(specifier, context);
  },
});
