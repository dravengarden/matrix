import { expect, test } from "bun:test";
import { resolve } from "node:path";
import config from "./vite.config";

test("both recovered Steer imports must go through the explanation", () => {
  const plugin = config.plugins?.flat().find((p) => p && "name" in p && p.name === "matrix-steer-queue");
  if (!plugin || !("generateBundle" in plugin) || typeof plugin.generateBundle !== "function")
    throw Error("missing Steer build check");
  const check = plugin.generateBundle;
  const path = (name: string) => resolve(import.meta.dir, name);
  const recovery = "src/store/queueRecovery.ts";
  const pending = "src/pending/PendingRowReadView.tsx";
  const run = (missing: string) => Reflect.apply(check, {
    getModuleInfo(id: string) {
      if (id === path("src/store/currentTurnSend.ts")) return { importedIds: [path("steerQueue.ts")] };
      if ([path(recovery), path(pending)].includes(id))
        return { importedIds: id === path(missing) ? [] : [path("steerDraft.ts")] };
      return null;
    },
    error(message: string) { throw Error(message); },
  }, []);
  expect(() => run("")).not.toThrow();
  for (const missing of [recovery, pending]) expect(() => run(missing)).toThrow("Steer draft");
});
