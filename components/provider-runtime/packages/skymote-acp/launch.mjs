import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { homedir } from "node:os";
import { Bridge } from "./bridge.mjs";

export function serve(open, home = homedir()) {
  const bridge = new Bridge({
    open,
    home,
    send: (frame) => process.stdout.write(JSON.stringify(frame) + "\n"),
  });
  createInterface({ input: process.stdin })
    .on("line", (line) => {
      try {
        bridge.receive(JSON.parse(line));
      } catch {
        process.exitCode = 1;
      }
    })
    .on("close", () => bridge.close());
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.includes("--version")) console.log("0.1.0");
  else {
    // The authenticated socket factory is deliberately absent in Part A.
    serve(async () => {
      throw Error("No connection factory configured");
    });
  }
}
