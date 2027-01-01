// node index.js SETTINGS            systemd hands over the socket
// node index.js SETTINGS --socket PATH
// node index.js SETTINGS --check    reads everything, asks nobody
import { existsSync, readFileSync } from "node:fs";
import { companion } from "./server.ts";
import { destination, readKey, readSettings } from "./settings.ts";

const log = (line: string): void => { console.error(`translator: ${line}`); };

try {
  const [file, flag, socket] = process.argv.slice(2);
  const given = process.env["LISTEN_FDS"] === "1" && process.env["LISTEN_PID"] === String(process.pid);
  if (file === undefined || !(flag === undefined || flag === "--check" || (flag === "--socket" && socket !== undefined)))
    throw new Error("expected SETTINGS, then --check or --socket PATH");
  const settings = readSettings(file);
  const wiki = settings.wiki === null ? undefined : readFileSync(settings.wiki, "utf8");
  const found = readKey(settings.api_key_file);
  const key = "key" in found ? found.key : undefined;
  const { dailyUsd, monthlyUsd } = settings.limits;
  const about = `${settings.model} at ${destination(settings)}, at most $${String(dailyUsd)} a day and $${String(monthlyUsd)} a month`;
  if (flag === "--check") {
    await companion({ ...settings, database: ":memory:", spending: ":memory:" }, undefined, wiki, log).close();
    if (!existsSync(settings.spending)) throw new Error("the record of spending is missing");
    if ("why" in found) throw new Error(found.why);
    log(`the settings are complete: ${about}`);
  } else {
    if (flag === undefined && !given) throw new Error("no socket was handed over");
    const running = companion(settings, key, wiki, log);
    for (const signal of ["SIGTERM", "SIGINT"] as const)
      process.once(signal, () => { running.close().then(() => process.exit(0), () => process.exit(1)); });
    running.server.on("error", () => {
      log("the socket cannot be used");
      process.exit(1);
    });
    running.server.listen(flag === undefined ? { fd: 3 } : { path: socket });
    log("why" in found ? `nothing is translated: ${found.why}` : about);
  }
} catch (error) {
  log(`cannot start: ${error instanceof Error ? error.message : "unknown"}`);
  process.exit(1);
}
