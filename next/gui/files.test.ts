import { decodeSummary, Refusal } from "../crates/service/contract.generated.ts";
import { expect, test } from "bun:test";
import { Actions } from "./actions.ts";
import { Matrix } from "./line.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const SESSION = "n-one";
const ROW = {
  session: SESSION,
  provider: "codex",
  title: "One",
  created_ms: 1,
  changed_ms: 1,
  last: 0,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
} as const;
const service = (answer: (asked: Json) => Response | Promise<Response>) =>
  new Service((path, init) => {
    expect(path).toBe("/v1/files");
    const asked: Json = JSON.parse(String(init.body));
    return Promise.resolve(answer(asked));
  });

test("names or the reason why there are none", async () => {
  const found = { files: ["src/main.rs"] };
  let reply = (): Response => Response.json(found);
  const it = service((asked) => {
    expect(asked).toEqual({ session: SESSION, query: "main" });
    return reply();
  });
  expect(await it.files(SESSION, "main")).toEqual(found);
  reply = () => Response.json({ reason: "The Machine is away" }, { status: 503 });
  expect(await it.files(SESSION, "main")).toEqual({ files: [], notice: "The Machine is away" });
  const lost = { files: [], notice: "File search did not answer" };
  for (const wrong of [
    (): Response => new Response("<html>", { status: 502 }),
    (): Response => Response.json({ files: "main.rs" }),
    (): Response => {
      throw new Error("cut");
    },
  ]) {
    reply = wrong;
    expect(await it.files(SESSION, "main")).toEqual(lost);
  }
  expect((await it.files(SESSION, "x".repeat(257))).notice).toContain("too long");
});

test("one search runs, then only the newest text", async () => {
  const asked: unknown[] = [];
  const open: ((reply: Response) => void)[] = [];
  let offered = true;
  const line = new Matrix(
    new Service((path, init) => {
      if (path !== "/v1/files")
        return Promise.resolve(
          Response.json({ tag: "listing", sessions: [offered ? { ...ROW, files: true } : ROW] }),
        );
      asked.push(JSON.parse(String(init.body)).query);
      return new Promise((resolve) => open.push(resolve));
    }),
  );
  await line.connect(() => undefined);
  const first = line.files(SESSION, "m");
  await Bun.sleep(0);
  const all = [first, line.files(SESSION, "ma"), line.files(SESSION, "mai")];
  await Bun.sleep(0);
  expect(asked).toEqual(["m"]);
  open[0]?.(Response.json({ files: ["m"] }));
  await Bun.sleep(0);
  expect(asked).toEqual(["m", "mai"]);
  open[1]?.(Response.json({ files: ["main"] }));
  expect(await Promise.all(all)).toEqual([{ files: ["m"] }, { files: [] }, { files: ["main"] }]);
  // An older service is never asked.
  offered = false;
  await line.connect(() => undefined);
  expect(await line.files(SESSION, "main")).toEqual({ files: [] });
  expect(asked).toHaveLength(2);
});

test("only the file names of a new session go to the new service", async () => {
  const ask = (path: string, method = "GET") =>
    inspect(new Request("https://matrix.invalid/api/sessions/" + path, { method }));
  expect(await ask("n-one/files?q=n-two&limit=20")).toBe("new");
  expect(await ask("n-one/files?q=&limit=20")).toBe("new");
  expect(await ask("old/files?q=main&limit=20")).toBe("old");
  for (const path of ["n-one/files", "n-one/files?q=a&limit=20&root=/", "n-one/files/a?q=&limit=1"])
    expect(await ask(path)).toBe("refused");
  expect(await ask("n-one/files?q=a&limit=20", "POST")).toBe("refused");
});

test("the row says whether files can be searched", () => {
  const actions = new Actions(service(() => new Response()));
  function valid(value: unknown): value is Exclude<ReturnType<typeof decodeSummary>, Refusal> {
    return !(decodeSummary(value) instanceof Refusal);
  }
  if (!valid(ROW)) throw new Error("invalid summary fixture");
  expect(actions.show(ROW)["next_files"]).toBeUndefined();
  expect(actions.show({ ...ROW, files: true })["next_files"]).toBe(true);
});
