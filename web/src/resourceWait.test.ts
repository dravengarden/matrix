import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup as render } from "react-dom/server";
import type { SessionMeta } from "./protocol";
import {
  RELOAD_HELP,
  START_TURN_LABEL,
  STOPPED_LABEL,
  resourceWaitLabel,
  resourceWaitReason,
} from "./resourceWait";
import { StatusDot } from "./SessionStatusDot";
import { SessionUpdateBadge } from "./SessionUpdateBadge";

// The server's own words must not matter: only the kind does.
const turn = { resource_wait: "any words", resource_wait_kind: "start_turn" } as const;
const memory = { resource_wait: "waiting for memory", resource_wait_kind: "transient" } as const;

test("a turn to start is said in plain words, whatever text the server sent", () => {
  assert.equal(resourceWaitReason(turn), START_TURN_LABEL);
  assert.equal(resourceWaitLabel(turn), START_TURN_LABEL);
  assert.equal(resourceWaitReason(memory), "waiting for memory");
  assert.equal(resourceWaitLabel(memory), "Waiting for resources: waiting for memory");
  // An older Controller sends no kind.
  const old = { resource_wait: "other sessions of this account start first" };
  assert.equal(resourceWaitReason(old), old.resource_wait);
  assert.equal(resourceWaitReason({}), undefined);
  assert.equal(resourceWaitLabel({ resource_wait_kind: "start_turn" }), undefined);
});

test("an interrupted session asks for a person and promises nothing by itself", () => {
  const stopped = { resource_wait: "any words", resource_wait_kind: "stopped" } as const;
  assert.equal(resourceWaitReason(stopped), STOPPED_LABEL);
  assert.equal(resourceWaitLabel(stopped), STOPPED_LABEL);
});

test("a refused start says why and that a reload helps, in the list too", () => {
  const refused = {
    resource_wait: "an earlier worker still runs",
    resource_wait_action: "reload",
  } as const;
  const words = `An earlier worker still runs. ${RELOAD_HELP}`;
  assert.equal(resourceWaitReason(refused), words);
  assert.equal(resourceWaitLabel(refused), words);
  const session: SessionMeta = {
    id: "s1",
    title: "One",
    provider: "claude-code",
    cwd: "/work",
    status: "exited",
    ...refused,
  };
  const html = render(h(SessionUpdateBadge, { session }));
  // Also while it starts, which would look like progress otherwise.
  const dot = (status: "exited" | "starting") =>
    render(
      h(StatusDot, {
        status,
        resourceWait: refused.resource_wait,
        resourceWaitAction: refused.resource_wait_action,
      }),
    );
  for (const shown of [html, dot("exited"), dot("starting")]) {
    assert.match(shown, new RegExp(RELOAD_HELP));
    assert.doesNotMatch(shown, /resources/);
  }
});

test("the session list names the wait without calling it a resource problem", () => {
  const session: SessionMeta = {
    id: "s1",
    title: "One",
    provider: "claude-code",
    cwd: "/work",
    status: "exited",
    ...turn,
  };
  const dot = render(
    h(StatusDot, {
      status: "exited",
      resourceWait: turn.resource_wait,
      resourceWaitKind: turn.resource_wait_kind,
    }),
  );
  for (const html of [dot, render(h(SessionUpdateBadge, { session }))]) {
    assert.match(html, new RegExp(START_TURN_LABEL));
    assert.doesNotMatch(html, /resources|any words/);
  }
});

test("a failed start and one still being checked say one thing each", () => {
  const failed = {
    resource_wait: "Not sent. The session did not start",
    resource_wait_action: "reload",
    next_start: "failed",
  } as const;
  assert.equal(
    resourceWaitReason(failed),
    `Not sent. The session did not start. ${RELOAD_HELP}`,
  );
  const checking = { ...failed, resource_wait: "Checking", next_start: "checking" } as const;
  assert.equal(resourceWaitReason(checking), "Checking.");
});
