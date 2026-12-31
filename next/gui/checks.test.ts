import { fieldAt } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { projectChecks } from "./checks.ts";
import { inspect } from "./paths.ts";

test("only the explicit Review check POST is sent and an uncertain outcome is never repeated", async () => {
  const url = "https://matrix.invalid/api/code/sessions/n-one/checks";
  const body = JSON.stringify({ operation: "test", epoch: "abc", check: "lint" });
  const req = new Request(url, { method: "POST", body });
  expect(await inspect(req.clone())).toBe("new");
  expect(await inspect(new Request(url + "?cmd=x", { method: "POST" }))).toBe("refused");
  expect(await inspect(new Request(url, { method: "DELETE" }))).toBe("refused");
  let sent = 0;
  const call = async (path: string, init: RequestInit) => {
    sent++;
    expect(path).toBe("/v1/checks/n-one");
    expect(init.body).toBe(body);
    throw new Error("lost");
  };
  expect((await projectChecks(req.clone(), "n-one", {}, call)).ok).toBe(false);
  expect(fieldAt(await (await projectChecks(new Request(url), "n-one", {}, call)).json(), "runnable")).toBe(false);
  expect(sent).toBe(0);
  await expect(projectChecks(req, "n-one", { project_checks: true }, call)).rejects.toThrow("lost");
  expect(sent).toBe(1);
});
