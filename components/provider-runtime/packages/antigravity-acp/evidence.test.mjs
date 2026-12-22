import assert from "node:assert/strict";
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  AgyLog,
  BARRIER_METHOD,
  classify,
  hasBackendActivity,
  isAuthStepFailure,
  isAutoContinuableStepFailure,
  isIncompleteObservation,
  noticeMatchesStepFailure,
  observedCatalogMissFor,
  observedCatalogMissesFor,
  observedStepFailuresFor,
  parseNoticeStepFailure,
  parseRecords,
  parseStepTimings,
  refusalClass,
  sawCancellationFor,
  settledEndOffsetFor,
  stepFailureCode,
  stepFailureLabel,
  stepFailureText,
  stepTimingsFor,
  terminalStepFailureFor,
} from "./evidence.mjs";

const ok = readFileSync(new URL("./testdata/turn-ok.txt", import.meta.url), "utf8");
const verification = readFileSync(
  new URL("./testdata/turn-verification.txt", import.meta.url),
  "utf8",
);
const OK_SESSION = "41fea08c-692b-4737-acd5-099de1e2f2cd";
const REFUSED_SESSION = "2d67a645-da8f-46e6-b9fb-6e2f9fd20870";

test("a turn without explicit Google refusals settles ok without requiring a barrier", () => {
  const records = parseRecords(ok, OK_SESSION);
  assert.equal(records.filter((record) => record.kind === "success").length, 5);
  assert.deepEqual(classify(records), {
    class: "ok",
    successes: 5,
    barrier: true,
    prompts: 1,
    dispatches: 1,
    transient: 0,
    refusals: [],
  });
  const withoutBarrier = ok.split("\n").slice(0, -2).join("\n");
  assert.equal(classify(parseRecords(withoutBarrier, OK_SESSION)).class, "ok");
  assert.equal(classify([]).class, "ok");
  assert.equal(classify([], { stopReason: "cancelled" }).class, "ok");
});

test("a retried transient or unrecognized failure is ok; a retried 429 is rate_limited", () => {
  const retry = readFileSync(new URL("./testdata/turn-retry.txt", import.meta.url), "utf8");
  const session = "54f1aff0-8f8e-4c96-acf4-abc76bd68e92";
  const settled = classify(parseRecords(retry, session));
  assert.equal(settled.class, "ok");
  assert.equal(settled.transient, 1);
  assert.equal(settled.successes, 4);
  const limited = retry.replace("UNAVAILABLE (code 503)", "RESOURCE_EXHAUSTED (code 429)");
  assert.equal(classify(parseRecords(limited, session)).class, "rate_limited");
  const unexpected = retry.replace("UNAVAILABLE (code 503)", "FAILED_PRECONDITION (code 400)");
  assert.equal(classify(parseRecords(unexpected, session)).class, "ok");
});

test("VALIDATION_REQUIRED is attributed from the process's structured error", () => {
  const lines = verification.split("\n");
  const start = lines.findIndex((line) => line.includes("ACP Request received: session/prompt"));
  const prior = parseRecords(lines.slice(0, start).join("\n"));
  assert.deepEqual(prior, [
    {
      kind: "request_failure",
      goroutine: 220,
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: ["VALIDATION_REQUIRED"],
    },
  ]);
  const turn = parseRecords(lines.slice(start, start + 15).join("\n"), REFUSED_SESSION);
  assert.equal(turn.filter((record) => record.kind === "step_failure").length, 2);
  const settled = classify(turn, { prior });
  assert.equal(settled.class, "verification_required");
  assert.deepEqual(settled.refusals[0], {
    status: "PERMISSION_DENIED",
    code: 403,
    reasons: ["VALIDATION_REQUIRED"],
  });
  // Without structured ErrorInfo reasons, a bare 403 does not synthesize unknown_refusal.
  assert.equal(classify(turn).class, "ok");
  const mixed = [...parseRecords(ok, OK_SESSION), ...turn];
  assert.equal(classify(mixed, { prior }).class, "verification_required");
  assert.equal(classify(turn, { prior, stopReason: "cancelled" }).class, "verification_required");
});

test("refusal classes and precedence", () => {
  assert.equal(refusalClass({ reasons: ["UNSUPPORTED_LOCATION"] }), "location_unsupported");
  assert.equal(refusalClass({ status: "RESOURCE_EXHAUSTED", code: 429 }), "rate_limited");
  assert.equal(refusalClass({ code: 429 }), "rate_limited");
  assert.equal(refusalClass({ status: "PERMISSION_DENIED", code: 403 }), null);
  const records = [
    { kind: "request_failure", status: "RESOURCE_EXHAUSTED", code: 429, reasons: [] },
    {
      kind: "request_failure",
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: ["UNSUPPORTED_LOCATION"],
    },
  ];
  assert.equal(classify(records).class, "location_unsupported");
  assert.equal(classify(records.slice(0, 1)).class, "rate_limited");
});

test("AgyLog settles immediately without barrier RPC polling and attaches step timings", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "cowboy-agy-ev-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const path = join(directory, "acp-server-20261122-5151.log");
  writeFileSync(path, "");
  const log = new AgyLog(directory, 5151);

  // Turn 1: ok with step timings
  const c1 = await log.mark();
  appendFileSync(path, `${ok}\n`);
  const r1 = await log.settle(c1, OK_SESSION, "end_turn");
  assert.equal(r1.class, "ok");
  assert.equal(r1.successes, 5);
  assert.equal(isIncompleteObservation(r1), false);
  const timings = stepTimingsFor(r1);
  assert.equal(timings?.barrier_matched, true);
  assert.equal(timings?.backend_steps, 5);

  // Turn 2: explicit verification refusal attributed via prior structured error
  const lines = verification.split("\n");
  const start = lines.findIndex((line) => line.includes("ACP Request received: session/prompt"));
  appendFileSync(path, `${lines.slice(0, start).join("\n")}\n`);
  const c2 = await log.mark();
  appendFileSync(path, `${lines.slice(start, start + 15).join("\n")}\n`);
  const r2 = await log.settle(c2, REFUSED_SESSION, "end_turn");
  assert.equal(r2.class, "verification_required");
  assert.equal(isIncompleteObservation(r2), false);

  // Turn 3: truncated (>4 MiB) window is marked incomplete so localRejection never fires
  const c3 = await log.mark();
  appendFileSync(path, `${"x".repeat(4 * 1024 * 1024 + 64)}\n`);
  appendFileSync(
    path,
    "I1124 23:17:44.130546  176836 server.go:213] ACP Request received: session/prompt\n",
  );
  const r3 = await log.settle(c3, OK_SESSION, "end_turn");
  assert.equal(r3.class, "ok");
  assert.equal(isIncompleteObservation(r3), true);
  assert.equal(stepTimingsFor(r3), undefined);

  // Missing log or undefined cursor cleanly settles ok immediately, marked incomplete
  const missing = new AgyLog(directory, 99999);
  assert.equal(await missing.mark(), undefined);
  const rMissing = await missing.settle(undefined, "s", "end_turn");
  assert.equal(rMissing.class, "ok");
  assert.equal(isIncompleteObservation(rMissing), true);
});

test("prompt receipts and dispatches are counted cleanly", () => {
  const glog = "I1124 23:17:44.130546  176836 ";
  const receipt = `${glog}server.go:213] ACP Request received: session/prompt`;
  const send = `${glog}server.go:1883] Sending user message to conversation 21e17488-d900-4ac3-954e-31c2cec5f86b (items=2, media=3)`;
  const answer = `${glog}prompt.go:358] Responding to pending ask_question for session 21e17488-d900-4ac3-954e-31c2cec5f86b step 896: "yes"`;
  const records = parseRecords([receipt, send, answer].join("\n"));
  assert.deepEqual(
    records.map((record) => record.kind),
    ["prompt", "dispatch", "dispatch"],
  );
  assert.equal(classify(records).dispatches, 2);
  assert.equal(classify(records).prompts, 1);
  const refused = parseRecords([receipt].join("\n"));
  assert.deepEqual(classify(refused), {
    class: "ok",
    successes: 0,
    barrier: false,
    prompts: 1,
    dispatches: 0,
    transient: 0,
    refusals: [],
  });
});

test("parseStepTimings extracts content-free numeric step timings with or without a barrier", () => {
  const timings = parseStepTimings(ok);
  assert.deepEqual(timings, {
    schema: 1,
    barrier_matched: true,
    backend_steps: 5,
    transient_retries: 0,
    first_step_offset_ms: 780,
    step_span_ms: 19119,
    max_inter_step_ms: 8460,
  });
  const retry = readFileSync(new URL("./testdata/turn-retry.txt", import.meta.url), "utf8");
  const retryTimings = parseStepTimings(retry);
  assert.equal(retryTimings.backend_steps, 4);
  assert.equal(retryTimings.transient_retries, 1);
  assert.ok(retryTimings.step_span_ms > 0);
  const midnight = [
    "I1127 23:59:59.500000 1 server.go:213] ACP Request received: session/prompt",
    "I1128 00:00:00.250000 1 http_helpers.go:709] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x1 ResponseID: R1",
    "I1128 00:00:01.750000 1 http_helpers.go:709] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2",
    `I1128 00:00:02.000000 1 server.go:213] ACP Request received: ${BARRIER_METHOD}/mid`,
  ].join("\n");
  assert.deepEqual(parseStepTimings(midnight, undefined, "mid"), {
    schema: 1,
    barrier_matched: true,
    backend_steps: 2,
    transient_retries: 0,
    first_step_offset_ms: 750,
    step_span_ms: 1500,
    max_inter_step_ms: 1500,
  });
  assert.equal(parseStepTimings("", undefined, "missing"), undefined);
});

test("suspension classifier matches explicit ErrorInfo reasons and structured 403 ToS messages without false positives", () => {
  assert.equal(
    refusalClass({ status: "PERMISSION_DENIED", code: 403, reasons: ["ACCOUNT_SUSPENDED"] }),
    "suspended",
  );
  assert.equal(
    refusalClass({ status: "PERMISSION_DENIED", code: 403, reasons: ["TOS_VIOLATION"] }),
    "suspended",
  );
  assert.equal(
    refusalClass({ status: "PERMISSION_DENIED", code: 403, suspendedMessage: true }),
    "suspended",
  );

  // Structured http_helpers.go 403 ToS suspension JSON block
  const glog = "W1129 10:00:00.123456 9001 ";
  const suspendedLog = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": {`,
    `    "code": 403,`,
    `    "message": "This service has been disabled in this account for violation of Terms of Service.",`,
    `    "status": "PERMISSION_DENIED"`,
    `  }`,
    `}`,
  ].join("\n");
  const parsedSuspended = parseRecords(suspendedLog);
  assert.deepEqual(parsedSuspended, [
    {
      kind: "request_failure",
      goroutine: 9001,
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: [],
      suspendedMessage: true,
    },
  ]);
  const stepLine = `${glog}errorreport.go:88] generating and executing: PERMISSION_DENIED (code 403)`;
  // Current-request suspension classifies suspended with content-free refusal output.
  const settled = classify(parseRecords(`${suspendedLog}\n${stepLine}`));
  assert.equal(settled.class, "suspended");
  assert.deepEqual(settled.refusals, [
    { status: "PERMISSION_DENIED", code: 403, reasons: [] },
    { status: "PERMISSION_DENIED", code: 403, reasons: [] },
  ]);

  // H9: A generic 403 (or bare step_failure) MUST NEVER inherit suspension from prior window!
  assert.equal(classify(parseRecords(stepLine), { prior: parsedSuspended }).class, "ok");
  const ordinary403AfterPrior = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": { "code": 403, "message": "The caller does not have permission", "status": "PERMISSION_DENIED" }`,
    `}`,
    stepLine,
  ].join("\n");
  assert.equal(
    classify(parseRecords(ordinary403AfterPrior), { prior: parsedSuspended }).class,
    "ok",
  );

  // H10: Conditional suspension text never triggers suspension or overrides explicit ErrorInfo.
  const conditionalGeo403 = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": {`,
    `    "code": 403,`,
    `    "message": "Unsupported region. If your account has been suspended, contact support.",`,
    `    "status": "PERMISSION_DENIED",`,
    `    "details": [{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "UNSUPPORTED_LOCATION" }]`,
    `  }`,
    `}`,
  ].join("\n");
  assert.equal(classify(parseRecords(conditionalGeo403)).class, "location_unsupported");

  const conditionalBare403 = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": {`,
    `    "code": 403,`,
    `    "message": "Access denied. If your account has been suspended, contact support.",`,
    `    "status": "PERMISSION_DENIED"`,
    `  }`,
    `}`,
  ].join("\n");
  assert.equal(classify(parseRecords(conditionalBare403)).class, "ok");

  // F5 & R3-F5: Past-tense, multi-sentence reversal, trailing conditional, and
  // historical/restored wording must NEVER suspend an active account.
  for (const nonSuspensionMessage of [
    "Your account has been suspended if this error persists.",
    "Your account has been suspended previously, but access has since been restored.",
    "Your account has been suspended. Access has since been restored.",
    "Your account has been suspended. Your account is now active.",
    "Your account was suspended for a violation of our Terms of Service. Your account is now active.",
    "Your account was suspended for a violation of our Terms of Service.",
    "Your account has been suspended? Contact support.",
    "Your account has been suspended unless you complete verification.",
  ]) {
    const log = [
      `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
      `  "error": {`,
      `    "code": 403,`,
      `    "message": ${JSON.stringify(nonSuspensionMessage)},`,
      `    "status": "PERMISSION_DENIED"`,
      `  }`,
      `}`,
    ].join("\n");
    assert.equal(
      classify(parseRecords(log)).class,
      "ok",
      `must not suspend on: ${nonSuspensionMessage}`,
    );
  }

  // H10: Conflicting status/code (e.g. 429 or 400 with ACCOUNT_SUSPENDED) never classifies suspended.
  assert.equal(
    refusalClass({ status: "RESOURCE_EXHAUSTED", code: 429, reasons: ["ACCOUNT_SUSPENDED"] }),
    "rate_limited",
  );
  assert.equal(
    refusalClass({ status: "INVALID_ARGUMENT", code: 400, reasons: ["ACCOUNT_SUSPENDED"] }),
    null,
  );
  assert.equal(
    refusalClass({
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: ["UNSUPPORTED_LOCATION"],
      suspendedMessage: true,
    }),
    "location_unsupported",
  );

  // Precedence: suspended outranks verification_required, location_unsupported, and rate_limited
  const mixed = [
    { kind: "request_failure", status: "RESOURCE_EXHAUSTED", code: 429, reasons: [] },
    {
      kind: "request_failure",
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: ["VALIDATION_REQUIRED"],
    },
    {
      kind: "request_failure",
      status: "PERMISSION_DENIED",
      code: 403,
      reasons: [],
      suspendedMessage: true,
    },
  ];
  assert.equal(classify(mixed).class, "suspended");

  // Negative cases: ordinary 403, non-403 mentioning ToS, or model/agent prose never classify suspended
  const ordinary403 = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": { "code": 403, "message": "The caller does not have permission", "status": "PERMISSION_DENIED" }`,
    `}`,
  ].join("\n");
  assert.equal(classify(parseRecords(ordinary403)).class, "ok");

  const non403Tos = [
    `${glog}http_helpers.go:712] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {`,
    `  "error": { "code": 400, "message": "disabled in this account for violation of Terms of Service", "status": "INVALID_ARGUMENT" }`,
    `}`,
  ].join("\n");
  assert.equal(classify(parseRecords(non403Tos)).class, "ok");

  const freeformProse = `${glog}server.go:200] agent text: disabled in this account for violation of Terms of Service`;
  assert.equal(classify(parseRecords(freeformProse)).class, "ok");
});

test("agy 1.5.20 ccpahttp transport errors classify 429/403 refusals and expose terminal step failures for 404/400", () => {
  // Real agy 1.5.20 ccpahttp 429 (observed 2026-11-30 in sess-1795766084110).
  const quota429 = [
    "I1130 10:50:55.219567  107312 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x47ba5e3e2f3f294c ResponseID: ClUNa-m3K-bBjdoP6b22iQg",
    "E1130 10:53:22.827093  107312 errorreport.go:282] agent executor error: generating and executing: transport error (ResourceExhausted, HTTP 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 68h11m7s.: RESOURCE_EXHAUSTED (code 429): Individual quota reached.",
    "E1130 10:53:22.832931  107312 errorreport.go:282] generating and executing: transport error (ResourceExhausted, HTTP 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 68h11m7s.: RESOURCE_EXHAUSTED (code 429): Individual quota reached.",
  ].join("\n");
  const r429 = classify(parseRecords(quota429));
  assert.equal(r429.class, "rate_limited");
  assert.equal(r429.refusals.length, 2);
  assert.deepEqual(r429.refusals[0], { status: "RESOURCE_EXHAUSTED", code: 429, reasons: [] });
  assert.equal(terminalStepFailureFor(r429), undefined);

  // Real agy 1.5.20 ccpahttp 404 (observed 2026-12-01 in sess-1796085530047).
  const notFound404 = [
    "I1201 14:15:15.784530   24675 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0xb3cea3b89c677311 ResponseID: bdYOa5XHH7q_jdoPlK7piA0",
    "E1201 14:15:17.817513   24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.: NOT_FOUND (code 404): Requested entity was not found.",
    "E1201 14:15:17.830329   24675 errorreport.go:282] generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.: NOT_FOUND (code 404): Requested entity was not found.",
  ].join("\n");
  const r404 = classify(parseRecords(notFound404));
  assert.equal(r404.class, "ok");
  assert.deepEqual(r404.refusals, []);
  assert.deepEqual(terminalStepFailureFor(r404), {
    status: "NOT_FOUND",
    code: 404,
    recoverable: true,
  });
  assert.equal(stepFailureCode(terminalStepFailureFor(r404)), "not_found_404");
  assert.equal(
    stepFailureText(terminalStepFailureFor(r404)),
    "Antigravity backend error (NOT_FOUND, HTTP 404).",
  );

  // Real agy 1.5.20 mid-stream 400 (observed 2026-12-01 in sess-1796085530064).
  const invalidArg400 = [
    "I1201 14:38:05.258475     627 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x65af5a6953ae7fd1 ResponseID: wtsOa-ipM9jFjdoPsq6e-QM",
    "E1201 14:41:09.771572     627 errorreport.go:282] agent executor error: generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.: INVALID_ARGUMENT (code 400): Request contains an invalid argument.",
    "E1201 14:41:09.794820     627 errorreport.go:282] generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.: INVALID_ARGUMENT (code 400): Request contains an invalid argument.",
  ].join("\n");
  const r400 = classify(parseRecords(invalidArg400));
  assert.equal(r400.class, "ok");
  assert.deepEqual(terminalStepFailureFor(r400), {
    status: "INVALID_ARGUMENT",
    code: 400,
    recoverable: true,
  });
  assert.equal(stepFailureCode(terminalStepFailureFor(r400)), "invalid_argument_400");
  assert.equal(
    stepFailureText(terminalStepFailureFor(r400)),
    "Antigravity backend error (INVALID_ARGUMENT, HTTP 400).",
  );

  // ccpahttp 403 (full, HTTP-only, and status-only) inherits prior VALIDATION_REQUIRED cleanly.
  const prior = parseRecords(verification.split("\n").slice(0, 38).join("\n"));
  const perm403 =
    "E1201 14:15:17.817513   24675 errorreport.go:282] agent executor error: generating and executing: transport error (PermissionDenied, HTTP 403): Verify your account to continue.";
  assert.equal(classify(parseRecords(perm403), { prior }).class, "verification_required");
  const http403Only =
    "E1201 14:15:17.817513   24675 errorreport.go:282] agent executor error: generating and executing: transport error (HTTP 403): Verify your account to continue.";
  assert.equal(classify(parseRecords(http403Only), { prior }).class, "verification_required");
  const statusPermOnly =
    "E1201 14:15:17.817513   24675 errorreport.go:282] agent executor error: generating and executing: transport error (PermissionDenied): Verify your account to continue.";
  assert.equal(classify(parseRecords(statusPermOnly), { prior }).class, "verification_required");

  // Bare 401/403 auth/permission failures are recorded as NON-recoverable terminal
  // step failures so the turn still fails cleanly without parking the account or offering Continue.
  for (const [line, expected] of [
    [
      "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (PermissionDenied, HTTP 403): caller lacks permission",
      { status: "PERMISSION_DENIED", code: 403, recoverable: false },
    ],
    [
      "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (Unauthenticated, HTTP 401): invalid credentials",
      { status: "UNAUTHENTICATED", code: 401, recoverable: false },
    ],
    [
      "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (HTTP 403): forbidden",
      { status: null, code: 403, recoverable: false },
    ],
  ]) {
    const settled = classify(parseRecords(line));
    assert.equal(settled.class, "ok", line);
    assert.deepEqual(terminalStepFailureFor(settled), expected, line);
  }
  // Canceled / HTTP 499 are not backend step failures and clear an earlier 404.
  for (const cancelled of [
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (Canceled): context canceled",
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (HTTP 499): client closed request",
  ]) {
    const settled = classify(parseRecords(cancelled));
    assert.equal(settled.class, "ok", cancelled);
    assert.equal(terminalStepFailureFor(settled), undefined, cancelled);
  }
  const cancelledAfter404 = `${notFound404}\nE1201 14:15:18.000000 24675 errorreport.go:282] agent executor error: generating and executing: transport error (Canceled): context canceled`;
  assert.equal(terminalStepFailureFor(classify(parseRecords(cancelledAfter404))), undefined);
  // A later bare 403 overrides an earlier 404 as non-recoverable.
  const authAfter404 = `${notFound404}\nE1201 14:15:18.000000 24675 errorreport.go:282] agent executor error: generating and executing: transport error (PermissionDenied, HTTP 403): forbidden`;
  assert.deepEqual(terminalStepFailureFor(classify(parseRecords(authAfter404))), {
    status: "PERMISSION_DENIED",
    code: 403,
    recoverable: false,
  });

  // HTTP-only and status-only ccpahttp transport errors.
  const http502 =
    "E1201 14:15:17.817513   24675 errorreport.go:282] generating and executing: transport error (HTTP 502): Bad Gateway";
  const r502 = classify(parseRecords(http502));
  assert.equal(r502.class, "ok");
  assert.deepEqual(terminalStepFailureFor(r502), { status: null, code: 502, recoverable: true });
  assert.equal(stepFailureCode(terminalStepFailureFor(r502)), "http_502");
  assert.equal(
    stepFailureText(terminalStepFailureFor(r502)),
    "Antigravity backend error (HTTP 502).",
  );

  const statusOnly =
    "E1201 14:15:17.817513   24675 errorreport.go:282] generating and executing: transport error (Unavailable): upstream reset";
  const rUnavail = classify(parseRecords(statusOnly));
  assert.equal(rUnavail.class, "ok");
  assert.deepEqual(terminalStepFailureFor(rUnavail), {
    status: "UNAVAILABLE",
    code: null,
    recoverable: true,
  });
  assert.equal(stepFailureCode(terminalStepFailureFor(rUnavail)), "unavailable");
  assert.equal(
    stepFailureText(terminalStepFailureFor(rUnavail)),
    "Antigravity backend error (UNAVAILABLE).",
  );

  // ccpahttp retried 503 counts as transient and does not become a terminal step failure.
  const ccpaRetry = [
    "I1201 14:15:00.000000 100 server.go:230] ACP Request received: session/prompt",
    "I1201 14:15:01.000000 100 run.go:316] Run: attempt 1 failed (transport error (Unavailable, HTTP 503): No capacity), retrying in 4s",
    "I1201 14:15:06.000000 100 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x1 ResponseID: R1",
  ].join("\n");
  const rRetry = classify(parseRecords(ccpaRetry));
  assert.equal(rRetry.class, "ok");
  assert.equal(rRetry.transient, 1);
  assert.equal(terminalStepFailureFor(rRetry), undefined);
  assert.equal(parseStepTimings(ccpaRetry)?.transient_retries, 1);

  // A step failure followed by a later successful backend step is cleared (e.g. recovered parent).
  const recovered = `${notFound404}\nI1201 14:16:00.000000   24675 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2`;
  assert.equal(terminalStepFailureFor(classify(parseRecords(recovered))), undefined);

  // Anchored executor errors with unrecognized suffixes never fabricate refusals or specific codes,
  // while non-executor lines mentioning transport error or 429/404 never trigger records at all.
  const opaqueExecutor =
    "E1201 14:15:17.817513 1 errorreport.go:282] agent executor error: generating and executing: model note: transport error (ResourceExhausted, HTTP 429)";
  const rOpaque = classify(parseRecords(opaqueExecutor));
  assert.equal(rOpaque.class, "ok");
  assert.deepEqual(terminalStepFailureFor(rOpaque), {
    status: null,
    code: null,
    recoverable: false,
    opaqueExecutorError: true,
  });
  const prose =
    "I1201 14:15:17.817513 1 server.go:282] model note: transport error (ResourceExhausted, HTTP 429)";
  const rProse = classify(parseRecords(prose));
  assert.equal(rProse.class, "ok");
  assert.equal(terminalStepFailureFor(rProse), undefined);
});

test("agy 1.5.29 paired INVALID_ARGUMENT reports consume only their own open SSE stream", () => {
  const url = "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse";
  const request = `I1213 09:45:32.000000 33988 http_helpers.go:824] URL: ${url} Trace: 0x123`;
  const success = `${request} ResponseID: R480`;
  const first =
    "E1213 09:46:00.425228 33988 errorreport.go:282] agent executor error: generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.: INVALID_ARGUMENT (code 400): Request contains an invalid argument.";
  const second =
    "E1213 09:46:00.425804 33988 errorreport.go:282] generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.: INVALID_ARGUMENT (code 400): Request contains an invalid argument.";
  const observe = (...lines) => classify(parseRecords(lines.join("\n")));
  const result = observe(success, first, second);
  const failure = { status: "INVALID_ARGUMENT", code: 400, recoverable: true, midStream: true };
  assert.equal(result.successes, 1);
  assert.deepEqual(observedStepFailuresFor(result), [failure, failure]);
  assert.equal(isAutoContinuableStepFailure(terminalStepFailureFor(result)), true);
  for (const change of [{ code: null }, { status: null }]) {
    assert.equal(isAutoContinuableStepFailure({ ...failure, ...change }), true);
  }
  for (const change of [
    { code: 404 },
    { status: "UNKNOWN" },
    { unrecognizedStatus: true },
    { recoverable: false },
    { localCatalogMiss: true },
    { midStream: false },
  ]) {
    assert.equal(isAutoContinuableStepFailure({ ...failure, ...change }), false);
  }
  const confirmation =
    "I1213 09:45:59.000000 806 server.go:2738] Tool confirmation for conversation abc step 480";
  const rejected = [
    `E1213 09:45:59.000000 33988 http_helpers.go:876] Failed to make code assist backend request (${url}): {`,
    '  "error": {"status":"INVALID_ARGUMENT","code":400}',
    "}",
  ].join("\n");
  const retry =
    "W1213 09:45:59.000000 33988 run.go:123] Run: attempt 1 failed (INTERNAL (code 500))";
  const boundaries = [request, confirmation, rejected, retry];
  assert.deepEqual(
    parseRecords(boundaries.join("\n")).map((r) => r.goroutine),
    [33988, 806, 33988, 33988],
  );
  assert.equal(hasBackendActivity(observe(request, confirmation)), false);
  assert.equal(parseStepTimings([request, confirmation].join("\n")), undefined);
  for (const lines of [
    [first, second],
    [success.replace("33988", "32761"), first, second],
    [success, first, second.replace(".425804", ".900000")],
    [success, first, confirmation, second],
    [success, first.replace("InvalidArgument", "OtherStatus"), second],
    [success, first.replace("InvalidArgument", "Unavailable"), second],
    [
      success,
      rejected.replace(
        '"code":400',
        '"code":400,"details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"ACCOUNT_SUSPENDED"}]',
      ),
      first,
    ],
    ...boundaries.map((boundary) => [success, boundary, first, second]),
    [success, "I1213 09:45:59.000000 1 server.go:1] ACP Request received: session/prompt", first],
    [
      success,
      "I1213 09:45:59.000000 1 server.go:1] Sending user message to conversation abc (items=1, media=0)",
      first,
    ],
  ]) {
    const terminal = terminalStepFailureFor(observe(...lines));
    assert.equal(terminal?.midStream, undefined, lines.join("\n"));
    assert.equal(isAutoContinuableStepFailure(terminal), false);
  }
  const refused = observe(rejected.replace("400", "429"), success, first, second);
  assert.equal(refused.class, "rate_limited");
  assert.ok(observedStepFailuresFor(refused).every((entry) => !entry.midStream));
});

test("isAutoContinuableStepFailure strictly allowlists transient 404/5xx terminal failures", () => {
  for (const allowed of [
    { status: "NOT_FOUND", code: 404, recoverable: true },
    { status: "NOT_FOUND", code: null, recoverable: true },
    { status: null, code: 404, recoverable: true },
    { status: "UNKNOWN", code: 404, recoverable: true },
    { status: "INTERNAL", code: 500, recoverable: true },
    { status: null, code: 502, recoverable: true },
    { status: "UNKNOWN", code: 502, recoverable: true },
    { status: "UNAVAILABLE", code: 503, recoverable: true },
    { status: "DEADLINE_EXCEEDED", code: 504, recoverable: true },
    { status: "UNAVAILABLE", code: null, recoverable: true },
  ]) {
    assert.equal(isAutoContinuableStepFailure(allowed), true, JSON.stringify(allowed));
  }

  for (const denied of [
    undefined,
    null,
    {},
    { status: null, code: null, recoverable: true },
    { status: "INVALID_ARGUMENT", code: 400, recoverable: true },
    { status: "NOT_FOUND", code: 400, recoverable: true },
    { status: "INVALID_ARGUMENT", code: 404, recoverable: true },
    { status: "UNAVAILABLE", code: 400, recoverable: true },
    { status: "PERMISSION_DENIED", code: 403, recoverable: false },
    { status: "UNAUTHENTICATED", code: 401, recoverable: false },
    { status: "NOT_FOUND", code: 404, recoverable: false },
    { status: "RESOURCE_EXHAUSTED", code: 429, recoverable: true },
    { status: "CANCELLED", code: 499, recoverable: true },
    { status: "FAILED_PRECONDITION", code: 400, recoverable: true },
  ]) {
    assert.equal(isAutoContinuableStepFailure(denied), false, JSON.stringify(denied));
  }

  assert.equal(stepFailureLabel({ status: "NOT_FOUND", code: 404 }), "NOT_FOUND, HTTP 404");
  assert.equal(stepFailureLabel({ status: "UNAVAILABLE", code: null }), "UNAVAILABLE");
  assert.equal(stepFailureLabel({ status: null, code: 502 }), "HTTP 502");
  assert.equal(stepFailureLabel({ status: null, code: null }), undefined);
});

test("unknown model key step failure parses strictly as non-recoverable MODEL_NOT_FOUND", async () => {
  const modelMissing = [
    "I1202 05:50:14.723311 45252 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels Trace: 0x8b0b864cde6c1f08",
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
    "E1202 05:50:17.051552 44330 errorreport.go:282] generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
  ].join("\n");
  const r = classify(parseRecords(modelMissing));
  assert.equal(r.class, "ok");
  assert.deepEqual(r.refusals, []);
  const failure = terminalStepFailureFor(r);
  assert.deepEqual(failure, {
    status: "MODEL_NOT_FOUND",
    code: null,
    recoverable: false,
    localCatalogMiss: true,
    modelKey: "MODEL_PLACEHOLDER_M532",
  });
  assert.deepEqual(observedCatalogMissFor(r), failure);
  assert.equal(isAutoContinuableStepFailure(failure), false);
  assert.equal(
    isAutoContinuableStepFailure({
      status: "MODEL_NOT_FOUND",
      code: null,
      recoverable: true,
      localCatalogMiss: true,
    }),
    false,
  );
  assert.equal(stepFailureCode(failure), "model_not_found");
  assert.equal(stepFailureLabel(failure), "MODEL_NOT_FOUND");
  assert.equal(
    stepFailureText(failure),
    "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND).",
  );

  // Remote backend failure carrying uppercase MODEL_NOT_FOUND + 429 must NOT be exempted from refusal classification.
  const remoteModel429 =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: MODEL_NOT_FOUND (code 429): quota exceeded";
  const rRemote429 = classify(parseRecords(remoteModel429));
  assert.equal(rRemote429.class, "rate_limited");
  assert.equal(observedCatalogMissFor(rRemote429), undefined);
  assert.equal(
    stepFailureText({ status: "MODEL_NOT_FOUND", code: null }),
    "Antigravity backend error (MODEL_NOT_FOUND).",
  );

  // Unrecognized mixed-case transport status with HTTP 503 must NOT become eligible for HTTP-only auto-continue.
  const other503 =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: transport error (OtherFailure, HTTP 503): weird error";
  const rOther503 = classify(parseRecords(other503));
  assert.equal(rOther503.class, "ok");
  const otherFailure = terminalStepFailureFor(rOther503);
  assert.equal(otherFailure?.code, 503);
  assert.equal(otherFailure?.unrecognizedStatus, true);
  assert.equal(isAutoContinuableStepFailure(otherFailure), false);

  // Session-scoped notice matching: prevents sibling 404 from authorizing retry on a local catalog miss.
  const noticeCatalog =
    "Antigravity: agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found";
  const notice404 = "Antigravity: NOT_FOUND (code 404): Requested entity was not found.";
  assert.equal(parseNoticeStepFailure(noticeCatalog)?.localCatalogMiss, true);
  assert.equal(noticeMatchesStepFailure(noticeCatalog, failure), true);
  assert.equal(
    noticeMatchesStepFailure(noticeCatalog, { status: "NOT_FOUND", code: 404, recoverable: true }),
    false,
  );
  assert.equal(
    noticeMatchesStepFailure(notice404, { status: "NOT_FOUND", code: 404, recoverable: true }),
    true,
  );
  assert.equal(noticeMatchesStepFailure(notice404, failure), false);
  assert.equal(
    noticeMatchesStepFailure(notice404, { status: "UNAVAILABLE", code: 503, recoverable: true }),
    false,
  );

  // Prior request_failure (e.g. a 403 refusal in an earlier window) is never inherited.
  const priorRefusal = [
    "E1202 05:00:00.000000 1 http_helpers.go:577] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist): {",
    '  "error": { "code": 403, "status": "PERMISSION_DENIED", "details": [{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "VALIDATION_REQUIRED" }] }',
    "}",
  ].join("\n");
  const rWithPrior = classify(parseRecords(modelMissing), { prior: parseRecords(priorRefusal) });
  assert.equal(rWithPrior.class, "ok");
  assert.deepEqual(terminalStepFailureFor(rWithPrior), {
    status: "MODEL_NOT_FOUND",
    code: null,
    recoverable: false,
    localCatalogMiss: true,
    modelKey: "MODEL_PLACEHOLDER_M532",
  });

  // A later successful backend step clears terminalStepFailure (while observedCatalogMiss remains visible for sibling checks).
  const recovered = `${modelMissing}\nI1202 05:58:59.918807 45977 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0xfd446ed0d980256c ResponseID: nrMPa`;
  assert.equal(terminalStepFailureFor(classify(parseRecords(recovered))), undefined);

  // AgyLog.settle records exact byte endOffset on complete reads for backoff gap inspection.
  const dir = mkdtempSync(join(tmpdir(), "cowboy-agy-offset-"));
  try {
    const file = join(dir, "acp-server-20261202-9999.log");
    writeFileSync(file, "");
    const log = new AgyLog(dir, 9999);
    const start = await log.mark();
    appendFileSync(file, `${modelMissing}\n`);
    const settled = await log.settle(start, "s", "end_turn");
    assert.equal(isIncompleteObservation(settled), false);
    assert.equal(settledEndOffsetFor(settled), Buffer.byteLength(`${modelMissing}\n`, "utf8"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }

  // Non-executor lines never match; malformed executor lines never match as localCatalogMiss.
  for (const rejected of [
    "E1202 05:50:17.047414 44330 errorreport.go:282] conversation title generation: unknown model key MODEL_PLACEHOLDER_M532: model not found",
    "I1202 05:50:17.047414 44330 server.go:100] unknown model key MODEL_PLACEHOLDER_M532: model not found",
  ]) {
    const parsed = classify(parseRecords(rejected));
    assert.equal(parsed.class, "ok", rejected);
    assert.equal(terminalStepFailureFor(parsed), undefined, rejected);
    assert.equal(observedCatalogMissesFor(parsed).length, 0, rejected);
  }
  for (const opaque of [
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: note: unknown model key MODEL_PLACEHOLDER_M532: model not found",
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key bad key: model not found",
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found extra",
  ]) {
    const parsed = classify(parseRecords(opaque));
    assert.equal(parsed.class, "ok", opaque);
    assert.equal(observedCatalogMissesFor(parsed).length, 0, opaque);
    assert.deepEqual(
      terminalStepFailureFor(parsed),
      { status: null, code: null, recoverable: false, opaqueExecutorError: true },
      opaque,
    );
  }
});

test("missing plan model executor-construction failure parses strictly as non-recoverable MODEL_NOT_FOUND", async () => {
  const missingPlanModel = [
    "W1219 12:58:04.476000 1495577 user_prompt_submit.go:45] Not running UserPromptSubmit hooks: failed to resolve cascade config: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480100 1495577 errorreport.go:271] failed to construct executor: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480200 1495577 errorreport.go:271] plan model not specified; you must specify a valid model",
  ].join("\n");
  const r = classify(parseRecords(missingPlanModel));
  assert.equal(r.class, "ok");
  assert.deepEqual(r.refusals, []);
  const failure = terminalStepFailureFor(r);
  assert.deepEqual(failure, {
    status: "MODEL_NOT_FOUND",
    code: null,
    recoverable: false,
    localCatalogMiss: true,
    missingPlanModel: true,
  });
  assert.deepEqual(observedCatalogMissesFor(r), [failure]);
  assert.deepEqual(observedCatalogMissFor(r), failure);
  assert.equal(isAutoContinuableStepFailure(failure), false);
  assert.equal(stepFailureCode(failure), "model_not_found");
  assert.equal(stepFailureLabel(failure), "MODEL_NOT_FOUND");
  assert.equal(
    stepFailureText(failure),
    "Antigravity started without a loaded model catalog (MODEL_NOT_FOUND).",
  );

  // Notice parsing and strict matching: never cross-matches unknown-model-key or 404 failures.
  const noticePrefixed =
    "Antigravity: failed to construct executor: plan model not specified; you must specify a valid model";
  const noticeRaw =
    "failed to construct executor: plan model not specified; you must specify a valid model";
  const noticeBare = "Antigravity: plan model not specified; you must specify a valid model";
  const noticeKeyMiss =
    "Antigravity: agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found";
  for (const notice of [noticePrefixed, noticeRaw, noticeBare]) {
    assert.deepEqual(parseNoticeStepFailure(notice), {
      status: "MODEL_NOT_FOUND",
      code: null,
      localCatalogMiss: true,
      missingPlanModel: true,
    });
    assert.equal(noticeMatchesStepFailure(notice, failure), true, notice);
    assert.equal(
      noticeMatchesStepFailure(notice, {
        status: "MODEL_NOT_FOUND",
        code: null,
        recoverable: false,
        localCatalogMiss: true,
        modelKey: "MODEL_PLACEHOLDER_M532",
      }),
      false,
      "missingPlanModel notice must not match key-specific catalog miss",
    );
    assert.equal(
      noticeMatchesStepFailure(notice, { status: "NOT_FOUND", code: 404, recoverable: true }),
      false,
    );
  }
  assert.equal(
    noticeMatchesStepFailure(noticeKeyMiss, failure),
    false,
    "key-specific notice must not match missingPlanModel",
  );

  // Deduplicates paired lines while keeping distinct key-specific misses in the same window.
  const combined = [
    missingPlanModel,
    "E1219 12:58:05.000000 1495577 errorreport.go:271] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
  ].join("\n");
  const combinedResult = classify(parseRecords(combined));
  assert.equal(observedCatalogMissesFor(combinedResult).length, 2);
  assert.equal(
    observedCatalogMissesFor(combinedResult).some((m) => m.missingPlanModel === true),
    true,
  );
  assert.equal(
    observedCatalogMissFor(combinedResult, "MODEL_PLACEHOLDER_M532")?.modelKey,
    "MODEL_PLACEHOLDER_M532",
  );

  // Non-errorreport lines and malformed/trailing-text lines never match as missingPlanModel.
  for (const rejected of [
    "W1219 12:58:04.476000 1495577 user_prompt_submit.go:45] Not running UserPromptSubmit hooks: failed to resolve cascade config: plan model not specified; you must specify a valid model",
    "I1219 12:58:04.480100 1495577 server.go:100] failed to construct executor: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480100 1495577 errorreport.go:271] conversation title generation: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480100 1495577 errorreport.go:271] failed to construct executor: plan model not specified; you must specify a valid model extra",
  ]) {
    const parsed = classify(parseRecords(rejected));
    assert.equal(parsed.class, "ok", rejected);
    assert.equal(terminalStepFailureFor(parsed), undefined, rejected);
    assert.equal(observedCatalogMissesFor(parsed).length, 0, rejected);
  }
  assert.equal(
    parseNoticeStepFailure(
      "Antigravity: generating and executing: plan model not specified; you must specify a valid model",
    ),
    undefined,
  );
});

test("R2 hardening: concurrent AgyLog reads isolate offsets, short/shrunk reads mark incomplete, unknown status supersedes 404, and overlapping catalog misses keep every key", async () => {
  // 1. Unknown mixed-case statusTransport supersedes an earlier 404 as non-retryable, non-auth failure.
  const log404ThenUnknown = [
    "E1202 05:17:44.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
    "E1202 05:17:45.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (OtherFailure): custom vendor fault",
  ].join("\n");
  const unknownResult = classify(parseRecords(log404ThenUnknown));
  assert.equal(unknownResult.class, "ok");
  const unknownFailure = terminalStepFailureFor(unknownResult);
  assert.deepEqual(unknownFailure, {
    status: null,
    code: null,
    recoverable: false,
    unrecognizedStatus: true,
  });
  assert.equal(isAutoContinuableStepFailure(unknownFailure), false);
  assert.equal(isAuthStepFailure(unknownFailure), false);
  assert.equal(observedStepFailuresFor(unknownResult).length, 2);

  // 2. Overlapping catalog misses retain every model key (never overwritten by the last key).
  const overlappingCatalog = [
    "E1202 05:50:17.000000 100 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
    "E1202 05:50:18.000000 100 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M999: model not found",
  ].join("\n");
  const catalogResult = classify(parseRecords(overlappingCatalog));
  const misses = observedCatalogMissesFor(catalogResult);
  assert.deepEqual(
    misses.map((m) => m.modelKey),
    ["MODEL_PLACEHOLDER_M532", "MODEL_PLACEHOLDER_M999"],
  );
  assert.equal(
    observedCatalogMissFor(catalogResult, "MODEL_PLACEHOLDER_M532")?.modelKey,
    "MODEL_PLACEHOLDER_M532",
  );

  // 3. Concurrent AgyLog.settle reads isolate per-call byte counts (no shared lastBytesRead overwrite).
  const dir = mkdtempSync(join(tmpdir(), "cowboy-agy-conc-"));
  try {
    const file = join(dir, "acp-server-20261202-7777.log");
    const firstLine = "I1202 05:00:00.000000 7777 server.go:1] short\n";
    const secondLine =
      "E1202 05:00:01.000000 7777 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.\n";
    writeFileSync(file, firstLine);
    const log = new AgyLog(dir, 7777);
    const origRead = log.read.bind(log);
    let releaseFirst;
    const firstGate = new Promise((resolve) => {
      releaseFirst = resolve;
    });
    let firstReadDone;
    const firstRead = new Promise((resolve) => {
      firstReadDone = resolve;
    });
    let calls = 0;
    log.read = async (from, to) => {
      const idx = ++calls;
      const text = await origRead(from, to);
      if (idx === 1) {
        firstReadDone();
        await firstGate;
      }
      return text;
    };
    const p1 = log.settle(0, "owner", "end_turn");
    // Not a delay: on a busy host the second read would come first, take the
    // gate that only its own completion opens, and hang.
    await firstRead;
    appendFileSync(file, secondLine);
    const p2 = log.settle(0, "child", "end_turn");
    const s2 = await p2;
    releaseFirst();
    const s1 = await p1;
    assert.equal(settledEndOffsetFor(s1), Buffer.byteLength(firstLine, "utf8"));
    assert.equal(settledEndOffsetFor(s2), Buffer.byteLength(firstLine + secondLine, "utf8"));

    // 4. Truncated/shrunk file (size < cursor) marks observation incomplete without advancing endOffset.
    const shrunk = await log.settle(999_999, "owner", "end_turn");
    assert.equal(isIncompleteObservation(shrunk), true);
    assert.equal(settledEndOffsetFor(shrunk), undefined);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("R3 evidence hardening: bisected lines/JSON rewind cursor and mark incomplete, opaque executor suffix supersedes 404, and cancellation is tracked", async () => {
  // 1. R3-#9: Opaque executor suffix (e.g. transport error (Code(17))) supersedes an earlier 404 without inventing an account class or errorKind.
  const log404ThenOpaque = [
    "E1202 05:17:44.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
    "E1202 05:17:45.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (Code(17)): weird code",
  ].join("\n");
  const opaqueRes = classify(parseRecords(log404ThenOpaque));
  assert.equal(opaqueRes.class, "ok");
  assert.deepEqual(terminalStepFailureFor(opaqueRes), {
    status: null,
    code: null,
    recoverable: false,
    opaqueExecutorError: true,
  });
  assert.equal(isAutoContinuableStepFailure(terminalStepFailureFor(opaqueRes)), false);
  assert.equal(isAuthStepFailure(terminalStepFailureFor(opaqueRes)), false);

  // 2. R3-#5: Native CANCELLED / HTTP 499 marks sawCancellationFor while clearing terminalStepFailure.
  const logCancelled =
    "E1202 05:17:46.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (Canceled, HTTP 499): context canceled";
  const cancelledRes = classify(parseRecords(logCancelled));
  assert.equal(cancelledRes.class, "ok");
  assert.equal(terminalStepFailureFor(cancelledRes), undefined);
  assert.equal(sawCancellationFor(cancelledRes), true);

  // 3. R3-#8: Live mid-line truncation and bisected multiline REQUEST_FAILURE JSON mark incomplete and rewind endOffset to unfinished record start.
  const dir = mkdtempSync(join(tmpdir(), "cowboy-agy-bisect-"));
  try {
    const file = join(dir, "acp-server-20261202-8888.log");
    const completeLine =
      "E1202 05:00:01.000000 8888 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.\n";
    const partialLine =
      "E1202 05:00:02.000000 8888 errorreport.go:282] agent executor error: generating and executing: transport error (ResourceExhausted, HTTP 429)";
    writeFileSync(file, completeLine + partialLine);
    const log = new AgyLog(dir, 8888);
    const midLine = await log.settle(0, "s", "end_turn");
    assert.equal(
      isIncompleteObservation(midLine),
      true,
      "live mid-line write must mark incomplete",
    );
    assert.equal(
      settledEndOffsetFor(midLine),
      Buffer.byteLength(completeLine, "utf8"),
      "cursor must rewind to start of unfinished line",
    );
    appendFileSync(file, ": quota exceeded\n");
    const completedMidLine = await log.settle(settledEndOffsetFor(midLine), "s", "end_turn");
    assert.equal(isIncompleteObservation(completedMidLine), false);
    assert.equal(completedMidLine.class, "rate_limited");

    // Now test bisected multiline REQUEST_FAILURE JSON payload.
    const jsonStartOffset = settledEndOffsetFor(completedMidLine);
    const jsonHead =
      [
        "E1202 05:00:03.000000 8888 http_helpers.go:412] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {",
        '  "error": {',
        '    "code": 403,',
        '    "status": "PERMISSION_DENIED",',
      ].join("\n") + "\n";
    appendFileSync(file, jsonHead);
    const bisectedJson = await log.settle(jsonStartOffset, "s", "end_turn");
    assert.equal(
      isIncompleteObservation(bisectedJson),
      true,
      "unclosed multiline REQUEST_FAILURE JSON must mark incomplete",
    );
    assert.equal(
      settledEndOffsetFor(bisectedJson),
      jsonStartOffset,
      "cursor must rewind to REQUEST_FAILURE header line",
    );
    const jsonTail =
      [
        '    "details": [{"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "VALIDATION_REQUIRED"}]',
        "  }",
        "}",
      ].join("\n") + "\n";
    appendFileSync(file, jsonTail);
    const fullJson = await log.settle(settledEndOffsetFor(bisectedJson), "s", "end_turn");
    assert.equal(isIncompleteObservation(fullJson), false);
    assert.equal(fullJson.class, "verification_required");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("R4 evidence hardening: classify complete prefix only, track oversized unclosed REQUEST_FAILURE, and count all backend activity", async () => {
  // 1. R4-#12: Structured HTTP 401 request_failure without executor line, non-transient retry,
  // and native cancellation all count as backend activity (vetoing quiet-gap retry and zero-usage proof).
  const req401 = [
    "E1202 05:00:01.000000 9001 http_helpers.go:412] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {",
    '  "error": { "code": 401, "status": "UNAUTHENTICATED" }',
    "}",
  ].join("\n");
  const c401 = classify(parseRecords(req401));
  assert.equal(c401.class, "ok");
  assert.equal(
    hasBackendActivity(c401),
    true,
    "structured 401 request_failure must count as backend activity",
  );

  const nonTransientRetry =
    "W1202 05:00:02.000000 9001 run.go:108] Run: attempt 1 failed (transport error (InvalidArgument, HTTP 400): bad request";
  const cRetry = classify(parseRecords(nonTransientRetry));
  assert.equal(cRetry.transient, 0);
  assert.equal(
    hasBackendActivity(cRetry),
    true,
    "non-transient retry must count as backend activity",
  );

  const cancelled =
    "E1202 05:00:03.000000 9001 errorreport.go:282] agent executor error: generating and executing: transport error (Canceled, HTTP 499): context canceled";
  const cCancel = classify(parseRecords(cancelled));
  assert.equal(
    hasBackendActivity(cCancel),
    true,
    "native cancellation must count as backend activity",
  );

  // 2. R4-#16: Unfinished trailing live line ending in `unknown model key ...: model not found`
  // MUST NOT be classified until its trailing newline completes (preventing false catalog poisoning).
  const dir = mkdtempSync(join(tmpdir(), "cowboy-agy-r4-"));
  try {
    const file = join(dir, "acp-server-20261202-9001.log");
    const unfinishedCatalogLine =
      "E1202 05:00:04.000000 9001 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_TEMP: model not found";
    writeFileSync(file, unfinishedCatalogLine);
    const log = new AgyLog(dir, 9001);
    const partial = await log.settle(0, "s", "end_turn");
    assert.equal(isIncompleteObservation(partial), true);
    assert.equal(settledEndOffsetFor(partial), 0);
    assert.equal(
      observedCatalogMissesFor(partial).length,
      0,
      "unfinished live line must not poison process catalog before newline completes",
    );
    // Later bytes turn the line into a non-catalog suffix.
    appendFileSync(file, " in user comment\n");
    const completed = await log.settle(settledEndOffsetFor(partial), "s", "end_turn");
    assert.equal(isIncompleteObservation(completed), false);
    assert.equal(observedCatalogMissesFor(completed).length, 0);

    // 3. R4-#17: Unclosed REQUEST_FAILURE exceeding MAX_JSON_BLOCK (>64 KiB) ending in `\n`
    // MUST still mark incomplete and rewind cursor to its header (never advancing to EOF).
    const bigStart = settledEndOffsetFor(completed);
    const padding = `"pad": "${"a".repeat(70 * 1024)}",`;
    const bigOpenHead =
      [
        "E1202 05:00:05.000000 9001 http_helpers.go:412] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {",
        '  "error": {',
        `    ${padding}`,
        '    "code": 403,',
      ].join("\n") + "\n";
    appendFileSync(file, bigOpenHead);
    const bigOpen = await log.settle(bigStart, "s", "end_turn");
    assert.equal(
      isIncompleteObservation(bigOpen),
      true,
      "oversized unclosed REQUEST_FAILURE must remain incomplete",
    );
    assert.equal(
      settledEndOffsetFor(bigOpen),
      bigStart,
      "cursor must rewind to oversized REQUEST_FAILURE header",
    );
    // Even after closing `}` arrives, its >64 KiB body is unreadable -> veto recovery.
    appendFileSync(file, '    "status": "PERMISSION_DENIED"\n  }\n}\n');
    const bigClosed = await log.settle(bigStart, "s", "end_turn");
    assert.equal(
      isIncompleteObservation(bigClosed),
      true,
      "closed oversized REQUEST_FAILURE with unreadable tail must mark incomplete",
    );
    assert.equal(hasBackendActivity(bigClosed), true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("R5-M11: malformed request_failure JSON marks incomplete instead of empty ok evidence", () => {
  const malformed = [
    "E0410 10:00:00.000000 1 http_helpers.go:100] Failed to make code assist backend request (https://cloudcode-pa.googleapis.com/v1internal:streamGenerateContent): {",
    '  "error": {',
    '    "code": 401, INVALID_JSON',
    "  }",
    "}",
    "E0410 10:00:01.000000 1 planner_generator.go:223] Request failed with status 404 NOT_FOUND",
  ].join("\n");
  const records = parseRecords(malformed);
  assert.equal(records[0]?.kind, "request_failure");
  assert.equal(records[0]?.unreadable, true);
  const classified = classify(records);
  assert.equal(
    isIncompleteObservation(classified),
    true,
    "malformed closed request_failure JSON must mark observation incomplete",
  );
  assert.equal(hasBackendActivity(classified), true);
});

test("network transport failures parse as recoverable UNAVAILABLE step failures with a closed kind", () => {
  const url = "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse";
  const line = (tail, executor = true) =>
    `E1218 13:34:17.709407     457 errorreport.go:282] ${executor ? "agent executor error: " : ""}generating and executing: ${tail}`;
  const cases = [
    [
      `request failed: Post "${url}": tls: first record does not look like a TLS handshake`,
      "tls_handshake",
    ],
    [`request failed: Post "${url}": EOF`, "eof"],
    [`request failed: Post "${url}": unexpected EOF`, "eof"],
    ["stream reading error: unexpected EOF", "eof"],
    [
      `request failed: Post "${url}": read tcp 192.168.0.96:51234->198.18.4.192:443: read: connection reset by peer`,
      "connection_reset",
    ],
    [
      `request failed: Post "${url}": dial tcp 198.18.4.192:443: connect: connection refused`,
      "connection_refused",
    ],
    [`request failed: Post "${url}": dial tcp 198.18.4.192:443: i/o timeout`, "timeout"],
    [`request failed: Post "${url}": net/http: TLS handshake timeout`, "tls_handshake"],
    [
      `request failed: Post "${url}": context deadline exceeded (Client.Timeout exceeded while awaiting headers)`,
      "timeout",
    ],
    [
      `request failed: Post "${url}": dial tcp: lookup daily-cloudcode-pa.googleapis.com on 127.0.0.53:53: server misbehaving`,
      "dns",
    ],
  ];
  for (const [tail, network] of cases) {
    const settled = classify(parseRecords([line(tail), line(tail, false)].join("\n")));
    assert.equal(settled.class, "ok", tail);
    const failure = terminalStepFailureFor(settled);
    assert.deepEqual(
      failure,
      { status: "UNAVAILABLE", code: null, recoverable: true, network },
      tail,
    );
    assert.equal(isAutoContinuableStepFailure(failure), true, tail);
    assert.equal(stepFailureCode(failure), "unavailable");
    // agy's own warning notice for the same failure owns it.
    const notice = `agent executor error: generating and executing: ${tail}`;
    assert.deepEqual(parseNoticeStepFailure(notice), {
      status: "UNAVAILABLE",
      code: null,
      network,
    });
    assert.equal(noticeMatchesStepFailure(notice, failure), true, tail);
    assert.equal(noticeMatchesStepFailure(`Antigravity: ${notice}`, failure), true, tail);
  }

  const tls = terminalStepFailureFor(classify(parseRecords(line(cases[0][0]))));
  assert.equal(
    stepFailureText(tls),
    "Antigravity lost its network connection to the backend (TLS handshake failed).",
  );
  assert.equal(stepFailureLabel(tls), "a network error (TLS handshake failed)");
  // A backend HTTP UNAVAILABLE and a network failure never own each other.
  const http503 = { status: "UNAVAILABLE", code: 503, recoverable: true };
  assert.equal(
    noticeMatchesStepFailure(
      `agent executor error: generating and executing: ${cases[0][0]}`,
      http503,
    ),
    false,
  );
  assert.equal(noticeMatchesStepFailure("UNAVAILABLE (code 503): overloaded", tls), false);
  // A different network kind is a different failure.
  assert.equal(
    noticeMatchesStepFailure(`generating and executing: request failed: Post "${url}": EOF`, tls),
    false,
  );

  // Anything outside the closed shape stays an opaque, non-retryable executor error.
  for (const tail of [
    `request failed: Post "${url}": context canceled`,
    `request failed: Post "${url}": context deadline exceeded`,
    `request failed: Post "${url}": tls: failed to verify certificate: x509: certificate signed by unknown authority`,
    `request failed: Post "https://evil.example.com/v1internal:streamGenerateContent": EOF`,
    `request failed: Post "${url}": EOF trailing`,
    "stream reading error: http2: stream closed",
  ]) {
    const failure = terminalStepFailureFor(classify(parseRecords(line(tail))));
    assert.equal(failure?.opaqueExecutorError, true, tail);
    assert.equal(failure?.network, undefined, tail);
    assert.equal(isAutoContinuableStepFailure(failure), false, tail);
    assert.equal(parseNoticeStepFailure(`generating and executing: ${tail}`), undefined, tail);
  }
  assert.equal(
    isAutoContinuableStepFailure({
      status: "UNAVAILABLE",
      code: null,
      recoverable: true,
      network: "bogus",
    }),
    false,
  );
  assert.equal(
    isAutoContinuableStepFailure({
      status: "UNAVAILABLE",
      code: 503,
      recoverable: true,
      network: "eof",
    }),
    false,
  );
});
