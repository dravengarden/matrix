import "./uiSignalPorts";
import { afterEach, expect, test } from "bun:test";
import "./store";
import { askedRow, askedState } from "./askedSession";
import { getDraft, pruneDrafts, setDraft } from "./draftStore";
import type { SessionMeta } from "./protocol";
import { resolveActiveSession } from "./sessionSelection";
import { handle } from "./store/inbound";
import { frontPrompt, submitPrompt, wrapUpPrompt } from "./store/queueActions";
import { rt, setState, unlistedCreatedSessions } from "./store/state";

const session = (id: string): SessionMeta => ({
  id,
  cwd: "/work",
  provider: "codex",
  title: id,
  status: "running",
  origin: "web",
  agent_session_id: null,
  paused: false,
  system: false,
  schedule: null,
  usage: null,
});
const saved = (...ids: string[]): void => {
  const sessions = ids.map(session);
  rt.rawSessions = sessions;
  setState({
    ...rt.state,
    sessions,
    sessionsById: new Map(sessions.map((entry) => [entry.id, entry])),
    sessionsLoaded: true,
    sessionsSource: "replica",
    joinedList: "pending",
  });
};
const list = (ids: string[], partial = false): void =>
  handle({ type: "sessions", sessions: ids.map(session), ...(partial ? { partial } : {}) });
const asked = (id: string) => askedState(rt.state, id);

afterEach(() => {
  unlistedCreatedSessions.clear();
  rt.rawSessions = [];
  setState({
    ...rt.state,
    sessions: [],
    sessionsById: new Map(),
    sessionsLoaded: false,
    sessionsSource: "none",
    joinedList: "pending",
  });
});

test("only the list of its own service settles a new session", () => {
  saved("n-first", "n-asked");
  expect(asked("n-asked")).toBe("opening");
  list(["n-first", "n-asked"], true);
  expect(asked("n-asked")).toBe("away");
  list(["n-first", "n-asked"]);
  expect(asked("n-asked")).toBe("ready");
  list(["n-first", "n-asked"], true);
  expect(asked("n-asked")).toBe("ready");
  list(["n-first"], true);
  expect(asked("n-asked")).toBe("away");
  list(["n-first"]);
  expect(asked("n-asked")).toBe("missing");
});

test("a saved copy in a complete list takes no message", () => {
  handle({
    type: "sessions",
    sessions: [{ ...session("n-asked"), history_unavailable: "The new Matrix cannot be reached" }],
  });
  expect(asked("n-asked")).toBe("missing");
});

test("a created session waits for its row instead of being missing", () => {
  list(["n-first"]);
  unlistedCreatedSessions.set("n-asked", Date.now());
  expect(asked("n-asked")).toBe("opening");
});

test("an old session stays usable from the saved list", () => {
  saved("old");
  expect(asked("old")).toBe("ready");
  expect(asked("gone")).toBe("opening");
  list(["old"]);
  expect(asked("gone")).toBe("missing");
  unlistedCreatedSessions.set("made", Date.now());
  expect(asked("made")).toBe("ready");
});

test("the asked-for session keeps the screen against a list without it", () => {
  const row = askedRow("n-asked", "missing");
  expect(resolveActiveSession([session("n-first")], "n-asked", row)?.id).toBe("n-asked");
  expect(row.title).toBe("Conversation not found");
});

test("no way of sending passes an unsettled choice", async () => {
  saved("n-first", "n-asked");
  await expect((async () => submitPrompt("n-asked", "words", []))()).rejects.toThrow(/Waiting/);
  await expect((async () => wrapUpPrompt("n-asked", "words", []))()).rejects.toThrow(/Waiting/);
  await expect((async () => frontPrompt("n-asked", "words", []))()).rejects.toThrow(/Waiting/);
  list(["n-first"]);
  await expect((async () => submitPrompt("n-asked", "words", []))()).rejects.toThrow(/Nothing was sent/);
});

test("a list without the asked-for session keeps the typed text", () => {
  setDraft("n-asked", { text: "words", attachments: [] });
  setDraft("old", { text: "words", attachments: [] });
  pruneDrafts(new Set(["n-first"]));
  expect(getDraft("n-asked").text).toBe("words");
  expect(getDraft("old").text).toBe("");
});
