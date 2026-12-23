/**
 * The invented project shown in the public screenshots: a small ferry
 * timetable service, three Machines and a few sessions. Nothing here comes
 * from a real installation.
 */
import {
  createLiveScenario,
  DEMO_NOW,
  type LiveScenarioState,
  type MockCodeFile,
} from "../../storybook/src/runtime/mockMatrixFixtures";
import type { ManagedCallDetail } from "../../web/src/managedCalls";
import type { Envelope, MachineSummary, SessionMeta } from "../../web/src/protocol";

export const MAIN = "sess-winter";
const HELPER = "sess-clock-tests";
const MINUTE = 60_000;

type Update = Record<string, unknown>;

/** Builds one session's transcript with increasing sequence numbers. */
class Transcript {
  readonly events: Envelope[] = [];
  constructor(private readonly session: string) {}

  add(event: Record<string, unknown>): this {
    const seq = this.events.length + 1;
    this.events.push({ session_id: this.session, seq, ...event } as unknown as Envelope);
    return this;
  }
  update(update: Update): this {
    return this.add({ kind: "update", update });
  }
  user(text: string): this {
    return this.update({ sessionUpdate: "user_message_chunk", content: { type: "text", text } });
  }
  agent(text: string): this {
    return this.update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
  }
  shell(command: string, stdout: string): this {
    return this.tool(
      { title: command, name: "Bash", kind: "execute", rawInput: { command } },
      stdout,
    );
  }
  tool(call: Update, stdout: string): this {
    return this.update({
      sessionUpdate: "tool_call",
      toolCallId: `tool-${this.session}-${this.events.length}`,
      status: "completed",
      rawOutput: { stdout, exitCode: 0, duration_ms: 1_840 },
      ...call,
    });
  }
  end(): this {
    return this.add({ kind: "turn_end", stop_reason: "end_turn" });
  }
}

function mainTranscript(): Envelope[] {
  return new Transcript(MAIN)
    .user(
      "Winter departures show up one hour late. Find the cause, fix it, and get a second opinion before you push.",
    )
    .update({
      sessionUpdate: "plan",
      entries: [
        { content: "Reproduce the wrong departure", priority: "high", status: "completed" },
        { content: "Fix the time zone handling", priority: "high", status: "completed" },
        { content: "Ask Codex for a review", priority: "high", status: "completed" },
        { content: "Push the branch", priority: "medium", status: "in_progress" },
      ],
    })
    .shell('rg -n "offset" src/timetable', "src/timetable/departures.ts:14: offsetMinutes")
    .agent(
      "Found it. `departures.ts` reads the time zone offset **once at startup** and keeps it. After the clocks change, every departure is off by an hour.",
    )
    .tool(
      {
        title: "src/timetable/departures.ts",
        name: "Edit",
        kind: "edit",
        rawInput: { file_path: "/work/ferry-api/src/timetable/departures.ts" },
        content: [
          {
            type: "diff",
            path: "/work/ferry-api/src/timetable/departures.ts",
            oldText: "  return new Date(sailing.time + offsetMinutes * 60_000);\n",
            newText: "  return zonedTime(sailing.time, sailing.harbour.timeZone);\n",
          },
        ],
      },
      "",
    )
    .shell("bun test src/timetable", "42 pass\n0 fail")
    .tool(
      {
        title: "mcp.matrix.matrix_execute",
        name: "mcp__matrix__matrix_execute",
        kind: "other",
        rawInput: {
          action: "review.start",
          arguments: { agent: "codex", focus: "Time zone handling around clock changes" },
        },
      },
      "completed",
    )
    .agent(
      [
        "Codex reviewed the change and found one real problem: on the night the clocks go back, **02:30 happens twice**, and the first sailing was dropped.",
        "",
        "- Both sailings are now listed, in order.",
        "- A new test covers the night of the change.",
        "",
        "All checks pass. The branch is ready to push.",
      ].join("\n"),
    )
    .end().events;
}

function helperTranscript(): Envelope[] {
  return new Transcript(HELPER)
    .user("Write tests for every clock change in the next five years, for all harbours.")
    .shell("bun test test/clock-changes.test.ts", "60 pass\n0 fail")
    .agent("Tests are in place for all six harbours. I am checking the two that changed zone.")
    .events;
}

function shortTranscript(id: string, ask: string, answer: string): Envelope[] {
  return new Transcript(id).user(ask).agent(answer).end().events;
}

const FILES: MockCodeFile[] = [
  {
    path: "src/timetable/departures.ts",
    status: "modified",
    additions: 5,
    deletions: 4,
    content: `import { zonedTime } from "../zones";
import type { Departure, Sailing } from "./types";

/** Departures of one day, in the local time of each harbour. */
export function departures(sailings: Sailing[], day: string): Departure[] {
  return sailings
    .filter((sailing) => sailing.days.includes(day))
    .map((sailing) => ({
      route: sailing.route,
      leaves: zonedTime(sailing.time, sailing.harbour.timeZone),
    }))
    // On the night the clocks go back, 02:30 happens twice.
    .sort((a, b) => a.leaves.instant - b.leaves.instant);
}
`,
    diff: `diff --git a/src/timetable/departures.ts b/src/timetable/departures.ts
index 8e12a90..c44b19e 100644
--- a/src/timetable/departures.ts
+++ b/src/timetable/departures.ts
@@ -1,14 +1,15 @@
+import { zonedTime } from "../zones";
 import type { Departure, Sailing } from "./types";
 
-const offsetMinutes = new Date().getTimezoneOffset();
-
+/** Departures of one day, in the local time of each harbour. */
 export function departures(sailings: Sailing[], day: string): Departure[] {
   return sailings
     .filter((sailing) => sailing.days.includes(day))
     .map((sailing) => ({
       route: sailing.route,
-      leaves: new Date(sailing.time + offsetMinutes * 60_000),
+      leaves: zonedTime(sailing.time, sailing.harbour.timeZone),
     }))
-    .sort((a, b) => a.leaves - b.leaves);
+    // On the night the clocks go back, 02:30 happens twice.
+    .sort((a, b) => a.leaves.instant - b.leaves.instant);
 }
`,
  },
  {
    path: "src/zones.ts",
    status: "added",
    additions: 13,
    deletions: 0,
    content: `/** A wall clock time in a harbour, with the instant it stands for. */
export interface ZonedTime {
  readonly instant: number;
  readonly label: string;
}

export function zonedTime(time: number, timeZone: string): ZonedTime {
  const label = new Intl.DateTimeFormat("en-GB", {
    timeStyle: "short",
    timeZone,
  }).format(time);
  return { instant: time, label };
}
`,
    diff: `diff --git a/src/zones.ts b/src/zones.ts
new file mode 100644
index 0000000..903f12a
--- /dev/null
+++ b/src/zones.ts
@@ -0,0 +1,13 @@
+/** A wall clock time in a harbour, with the instant it stands for. */
+export interface ZonedTime {
+  readonly instant: number;
+  readonly label: string;
+}
+
+export function zonedTime(time: number, timeZone: string): ZonedTime {
+  const label = new Intl.DateTimeFormat("en-GB", {
+    timeStyle: "short",
+    timeZone,
+  }).format(time);
+  return { instant: time, label };
+}
`,
  },
  {
    path: "test/departures.test.ts",
    status: "modified",
    additions: 5,
    deletions: 0,
    content: `import { expect, test } from "bun:test";
import { departures } from "../src/timetable/departures";
import { nightFerry } from "./fixtures";

test("the night the clocks go back has two sailings at 02:30", () => {
  const list = departures(nightFerry, "2026-10-25");
  expect(list.map((item) => item.leaves.label)).toEqual(["02:30", "02:30"]);
});
`,
    diff: `diff --git a/test/departures.test.ts b/test/departures.test.ts
index 4a912cd..f82d910 100644
--- a/test/departures.test.ts
+++ b/test/departures.test.ts
@@ -1,3 +1,8 @@
 import { expect, test } from "bun:test";
 import { departures } from "../src/timetable/departures";
 import { nightFerry } from "./fixtures";
+
+test("the night the clocks go back has two sailings at 02:30", () => {
+  const list = departures(nightFerry, "2026-10-25");
+  expect(list.map((item) => item.leaves.label)).toEqual(["02:30", "02:30"]);
+});
`,
  },
];

const MACHINES = { hawk: "workshop", falcon: "studio", ovh: "attic" } as const;
const WORKSPACES = {
  api: { id: "ws-ferry", display_name: "ferry-api", canonical_path: "/work/ferry-api" },
  site: { id: "ws-site", display_name: "ferry-site", canonical_path: "/work/ferry-site" },
};

function machines(base: MachineSummary[]): MachineSummary[] {
  return base.map((machine) => {
    const id = MACHINES[machine.id as keyof typeof MACHINES];
    return { ...machine, id, display_name: id, workspaces: [WORKSPACES.api, WORKSPACES.site] };
  });
}

function reviewCall(): ManagedCallDetail {
  return {
    call_id: "call-review",
    request_id: "review-winter",
    provider: "codex",
    provider_account_id: null,
    purpose: "review",
    labels: { group: "Winter timetable", round: "1", aspect: "Clock changes" },
    placement: { parent_session_id: MAIN, machine_id: "workshop", workspace_id: "ws-ferry" },
    child_session_id: "sess-review-child",
    state: "completed",
    created_at_ms: DEMO_NOW - 9 * MINUTE,
    updated_at_ms: DEMO_NOW - 6 * MINUTE,
    started_at_ms: DEMO_NOW - 9 * MINUTE,
    finished_at_ms: DEMO_NOW - 6 * MINUTE,
    input_revision: `sha256:${"ab".repeat(32)}`,
    runtime_machine_id: "workshop",
    provider_version: null,
    configuration: { model: "gpt-6.3-astra", reasoning_effort: "medium" },
    error: null,
    result: {
      text: "{}",
      structured: {
        verdict: "needs-attention",
        summary: "One sailing is lost on the night the clocks go back.",
        findings: [
          {
            severity: "high",
            title: "02:30 happens twice in October",
            body: "Both sailings get the same label and the first one is dropped.",
            file: "src/timetable/departures.ts",
            line_start: 12,
            line_end: 14,
            confidence: 0.9,
            recommendation: "Sort by instant, not by label.",
          },
        ],
        next_steps: ["Add a test for the night of the change."],
      },
    },
  };
}

export function createFerryWorld(): LiveScenarioState {
  const base = createLiveScenario("workspace");
  const [claude, codex, antigravity, grok] = base.sessions as [
    SessionMeta,
    SessionMeta,
    SessionMeta,
    SessionMeta,
  ];
  const session = (
    from: SessionMeta,
    id: string,
    title: string,
    machine: string,
    minutes: number,
    extra: Partial<SessionMeta> = {},
  ): SessionMeta => {
    const { provider_account_id: _account, trashed_at_ms: _trashed, ...rest } = from;
    return {
      ...rest,
      id,
      title,
      machine_id: machine,
      workspace_id: WORKSPACES.api.id,
      workspace_name: WORKSPACES.api.display_name,
      cwd: WORKSPACES.api.canonical_path,
      created_at_ms: DEMO_NOW - minutes * MINUTE,
      status: "running",
      ...extra,
    };
  };
  const site = {
    workspace_id: WORKSPACES.site.id,
    workspace_name: WORKSPACES.site.display_name,
    cwd: WORKSPACES.site.canonical_path,
  };
  const sessions = [
    session(claude, MAIN, "Winter timetable", "workshop", 34),
    session(codex, HELPER, "Clock change tests", "studio", 21, {
      status: "busy",
      parent_session_id: MAIN,
      parent_relation: "delegation",
      delegation_task_id: "clock-tests",
    }),
    session(codex, "sess-search", "Harbour search", "workshop", 58, { status: "busy" }),
    session(grok, "sess-prices", "Import ticket prices", "attic", 95),
    session(antigravity, "sess-map", "Route map on phones", "studio", 130, {
      ...site,
      status: "busy",
    }),
    session(claude, "sess-contrast", "Text contrast", "workshop", 190, site),
    session(codex, "sess-links", "Broken links", "workshop", 260, site),
  ];
  const titles: Record<string, [string, string]> = {
    "sess-search": ["Make harbour search forgive typos.", "Trying two approaches side by side."],
    "sess-prices": ["Import the new ticket prices.", "Imported. Three rows need a decision."],
    "sess-map": ["The route map is hard to use on a phone.", "Reworking the zoom gesture now."],
    "sess-contrast": ["Check text contrast on every page.", "Two pages fixed, all pages pass."],
    "sess-links": ["Find broken links.", "Fixed four links and removed one."],
  };
  const timelines = new Map<string, Envelope[]>([
    [MAIN, mainTranscript()],
    [HELPER, helperTranscript()],
  ]);
  for (const [id, [ask, answer]] of Object.entries(titles)) {
    timelines.set(id, shortTranscript(id, ask, answer));
  }
  const options = new Map(
    sessions.map((item) => {
      const source = base.sessions.find((other) => other.provider === item.provider);
      return [item.id, base.configOptions.get(source?.id ?? "") ?? []] as const;
    }),
  );
  const queued = (id: string, text: string) => ({ id, text, content: [{ type: "text", text }] });
  return {
    ...base,
    // The "workspace" scenario also lists a browser of the shared demo.
    scenario: "approval",
    machines: machines(base.machines),
    sessions,
    folders: {
      folders: [
        { id: "fld-api", name: "Ferry API", parent: null, position: 0, project: null },
        { id: "fld-site", name: "Website", parent: null, position: 1, project: null },
      ],
      placement: Object.fromEntries(
        sessions.map((item) => [
          item.id,
          item.workspace_id === WORKSPACES.site.id ? "fld-site" : "fld-api",
        ]),
      ),
    },
    order: sessions.map((item) => item.id).reverse(),
    workspaceOrder: ["fld-api", "fld-site"],
    timelines,
    configOptions: options,
    queues: new Map([
      [
        MAIN,
        {
          queue: [queued("q-1", "Then write the release note, two sentences.")] as never[],
          drafts: [],
          editing: null,
        },
      ],
    ]),
    managedCalls: [reviewCall()],
    codeFiles: new Map(FILES.map((file) => [file.path, file])),
    activeSessionId: MAIN,
  };
}
