"""Remove one rule at a time in a disposable copy. Each test must notice.

Every entry names the file, the exact text, its replacement, the features of
the build and the test that has to fail. ONLY="part of a name|another" picks some.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys

JOIN = "crates/service-core/src/join/"
HOST = "crates/service-host/src/host/"
OPEN = ["--features", "claude-open"]
LAB = ["--test", "joined", "--", "--ignored", "person_send::"]
LIB = ["--lib", "--", "host::storage"]
UNITS = ["--lib", "--"]
RELAY = "crates/service-core/src/execution/network.rs"
RULES = "crates/account-authority/src/rules.rs"
AUTHORITY = ["--test", "rules", "--"]
RUNTIME = "../plugins/claude-code/runtime/"
SETTINGS = ["--test", "host", "--", "moved_account_config"]
FLOOR = ["--lib", "--"]
SECOND = ["--test", "host", "--", "a_similar_machine_never_gets"]
NAME = ["--test", "host", "--", "a_second_machine_cannot_enrol"]
POLICY = "crates/machine-floor/src/policy.rs"
NEON = ["--test", "joined", "--", "--ignored", "person_send::claude_safety_tests::"]
# The other two languages of the suite in tests/claude_safety_tests.
PAGE = "page"
WORKER = "worker"
HOP = "page_retry_and_late_copies"
EMPTY = "empty_stream_is_visible_and_never_resubmitted"
HANDOFF = ["--lib", "--", "--ignored", "claude_safety_tests_handoff"]
BREAKS = [
    ("the page repeats under a new number", "gui/dispatch.ts",
     "        try { result = await settleRefusal(call,row,",
     "        if (tag === \"prompt\") row={...row,body:JSON.stringify({...q,operation:crypto.randomUUID()})};\n"
     "        try { result = await settleRefusal(call,row,", OPEN, NEON, HOP),
    ("a late copy in a ready session is a new message", JOIN + "mod.rs",
     '        let (op, session) = request.key().context("expected command")?;\n        let mut registration',
     '        let (op, session) = request.key().context("expected command")?;\n'
     '        let again = format!("{op}/again");\n'
     "        let op = if matches!(request, Request::Prompt(_))\n"
     "            && self.db.item(&key(session), &command(op))?.is_some()\n"
     "            && self.registration(session).and_then(|reg| self.check_person_send(session, &reg, request)).is_ok()\n"
     "        {\n            again.as_str()\n        } else {\n            op\n        };\n"
     "        let mut registration",
     OPEN, NEON, HOP),
    ("each copy is a new entry of a closed account", JOIN + "mod.rs",
     "let mut input_id = command(op);",
     "let mut input_id = if matches!(request, Request::Prompt(_)) {\n"
     "            command(&format!(\"{op}/{}\", self.notices.next()))\n        } else {\n            command(op)\n        };",
     OPEN, NEON, "page_copies_stop_at_the_receipt"),
    ("a person may force the end", JOIN + "anyway.rs",
     "            self.provider_kinds.get(&reg.digest),\n            Some(\n                ProviderKind::Codex",
     "            self.provider_kinds.get(&reg.digest),\n            Some(\n                ProviderKind::Claude | ProviderKind::Codex",
     OPEN, NEON, "no_end_anyway_even_after_cutover"),
    ("the line gives the program a second copy", "crates/machine-link/src/connection/delivery.rs",
     "        drop(guard);\n        if self\n",
     "        if matches!(req.action, Action::Prompt(_)) {\n"
     "            let mut cx = Context::from_waker(std::task::Waker::noop());\n"
     "            let _ = writer.poll_write(&mut cx, frame.as_bytes());\n        }\n"
     "        drop(guard);\n        if self\n", OPEN, NEON, HOP),
    ("the sender repeats a side question", "gui/deliveryLane.ts",
     '"/v1/reviews", "/v1/handoff",\n]);', '"/v1/reviews", "/v1/handoff", "/v1/side",\n]);', OPEN, NEON, HOP),
    ("a lost answer asks the side question again", "gui/side.ts",
     "    }).catch(() => undefined);",
     "    }).catch(() => this.#api.ask({ session, operation, worker, question })).catch(() => undefined);",
     None, PAGE, "claude_safety_tests: losing a side answer"),
    ("the worker sends an empty stream again", "../src/provider/mod.rs",
     ".is_some_and(|rule| rule.retry_once_without_visible_update)", ".is_some()", None, WORKER, EMPTY),
    ("the package of the program allows the resend", "../plugins/claude-code/provider.json",
     '"classification": "provider-empty-stream",\n          "keep_worker_alive": true,\n          "retry_once_without_visible_update": false',
     '"classification": "provider-empty-stream",\n          "keep_worker_alive": true,\n          "retry_once_without_visible_update": true',
     None, WORKER, EMPTY),
    ("a program resumes like a click", JOIN + "person_send.rs",
     "        crate::http::action(request)\n", "        crate::http::action(request)\n"
     "            .or_else(|| Some(crate::http::Browser(Arc::new(|| true))))\n",
     OPEN, NEON, "stored_resume_and_expired_lease"),
    ("End kills the turn", JOIN + "end.rs",
     "let cancel = !v.unreachable", "let cancel = false && !v.unreachable", OPEN, NEON, "end_needs_a_clean_turn"),
    ("an unknown outcome counts as rest", JOIN + "manage.rs",
     'phase != Some("uncertain"),\n            "not accepted: an outcome is unknown, review it first"',
     'true,\n            "not accepted: an outcome is unknown, review it first"',
     OPEN, UNITS, "claude_safety_tests_preferences_and_background"),
    ("another request inherits the action", "crates/service-core/src/http.rs",
     "original == request && ", "", OPEN, UNITS, "claude_safety_tests_no_background_authority_or_substitution"),
    ("handoff route drops the browser", JOIN + "handoff.rs",
     "q, browser.map(|Extension(b)| b)", "q, None", OPEN, HANDOFF, "claude_safety_tests_handoff"),
    ("handoff copy drops the browser", JOIN + "handoff.rs",
     "Some(q.clone()), browser", "Some(q.clone()), None", OPEN, HANDOFF, "claude_safety_tests_handoff"),
    ("plain fork drops the browser", JOIN + "fork.rs",
     "crate::http::action(&Request::Fork(q.clone()))", "None", OPEN, HANDOFF, "claude_safety_tests_handoff"),
    ("fork creation drops the browser", JOIN + "fork.rs",
     "browser.map(|b| (b, create.clone()))", "None", OPEN, HANDOFF, "claude_safety_tests_handoff"),
    ("open settings without positive handover", HOST + "storage.rs",
     "!self.admitted || self.claude_handover.is_some_and(|n| n > 0)", "true", OPEN, SETTINGS, "moved_account_config"),
    ("admit a sealed import", HOST + "protected.rs",
     "state.import_gate == Some(ac::ImportGate::Open)", "true", OPEN, LIB, "only_the_whole_record"),
    ("old file names another handover", HOST + "protected.rs",
     "            && a.claude_handover == Some(state.handover)\n", "", OPEN, LIB, "only_the_whole_record"),
    ("a process is gone on a flag alone", JOIN + "person_send.rs",
     "if !v.exited {", "if false {", OPEN, LAB, "unclear_work_is_never_given_back"),
    ("workspace close merely requested", JOIN + "person_send.rs",
     "State::Closing | State::Held(Reason::UnconfirmedClose)", "State::Closing", OPEN, LAB, "unclear_work_is_never_given_back"),
    ("scoped Create loses the browser", "crates/service-core/src/access.rs",
     "if person && method == axum::http::Method::POST", "if person && request.uri().path() == crate::PATH",
     OPEN, NEON, "scoped_create_needs_its_browser"),
    ("dead Resume leaves a wish", JOIN + "again.rs",
     "!self.only_person(&self.registration(s)?),", "true,", OPEN, NEON, "dead_resume_cannot_leave_a_wish"),
    ("worker exit feeds the lease queue", JOIN + "actor.rs",
     "if !self.service.only_person(&reg) && !self.service.paid_api(&reg)",
     "if !self.service.paid_api(&reg)", OPEN, NEON, "exit_before_claim"),
    ("a stored person can send", JOIN + "person_send.rs",
     "crate::http::action(request)", "crate::http::action(request).or_else(||Some(crate::http::Browser(Arc::new(||true))))",
     OPEN, NEON, "stored_person_never_authorizes_dispatch"),
    ("expiry between claim and first byte", JOIN + "machine.rs",
     "Ok(WriteGuard(guard, candidate.first_byte))", "Ok(WriteGuard(guard, None))",
     OPEN, NEON, "revocation_after_claim"),
    ("another message borrows Resume", JOIN + "person_send.rs",
     "&& sent.source == source", "", OPEN, UNITS, "claude_safety_tests_no_background"),
    ("restored settings undo the close", RULES,
     "(Some(Open), _) => state.import_gate = Some(Sealed)", "(Some(Open), _) => {}",
     [], AUTHORITY, "claude_safety_tests_restored"),
    ("a send stays open for ever", JOIN + "person_send.rs",
     "sent.at.elapsed() < self.person_window\n                    && ", "", OPEN, LAB, "an_old_send_expires"),
    ("a start needs no fresh send", JOIN + "person_send.rs",
     "let fresh = self.fresh(session, source);", "let fresh = self.fresh(session, source) || true;",
     OPEN, LAB, "a_restart_before_the_start_sends_nothing"),
    ("a send survives the lost line", JOIN + "wait.rs",
     "            old.person\n",
     "            rt.person = old.person;\n"
     "            rt.person.keys().map(|s| (s.clone(), ())).collect::<BTreeMap<_, _>>()\n",
     OPEN, LAB, "a_lost_line_ends_the_send"),
    ("a send survives the lost line of the code Machine", JOIN + "person_send.rs",
     "                    && sent.lines == lines\n", "", OPEN, LAB, "a_lost_line_of_either_machine"),
    ("a waiting prompt survives the lost line", JOIN + "person_send.rs",
     "                    && sent.lines == lines\n", "", OPEN, LAB, "a_lost_code_line_ends_a_waiting_prompt"),
    ("a lost line does not count", RELAY,
     "            self.changes.fetch_add(1, Ordering::SeqCst);\n            t.lines", "            t.lines",
     OPEN, UNITS, "every_line_that_comes_or_goes_counts"),
    ("a line that returns does not count", RELAY,
     "        self.changes.fetch_add(1, Ordering::SeqCst);\n        t.lines.0.insert", "        t.lines.0.insert",
     OPEN, UNITS, "every_line_that_comes_or_goes_counts"),
    ("a send while a Machine is away", JOIN + "person_send.rs",
     "is_none_or(|r| r.lines().1)", "is_none_or(|_| true)", OPEN, LAB, "nothing_is_taken_while"),
    ("a send survives the sign-out", JOIN + "person_send.rs",
     "std::mem::take(&mut service.runtime.lock().unwrap().person)",
     "service.runtime.lock().unwrap().person.keys().map(|k| (k.clone(), ())).collect::<BTreeMap<_, _>>()",
     OPEN, LAB, "a_sign_out_ends"),
    ("a sign-out is not told", "crates/service-core/src/access.rs",
     "                    left();\n", "                    let _ = left;\n", OPEN, UNITS, "revoked_and_signed_out"),
    ("all-browser sign-out leaves a send", HOST + "mod.rs",
     "    service.person_left();\n    clear_push(journal)", "    let _ = service;\n    clear_push(journal)",
     OPEN, UNITS, "browser_sign_out_all_clears"),
    ("revocation can dispatch before the next poll", JOIN + "person_send.rs",
     "if !self.browser_present(&browser)", "if false",
     OPEN, UNITS, "browser_revocation_blocks"),
    ("expiry without a stream leaves a send", JOIN + "person_send.rs",
     "let valid = (browser.0)();", "let valid = true;",
     OPEN, UNITS, "browser_expiry_without"),
    ("the receipt of the handover before counts", HOST + "login.rs",
     ".filter(|row| row.open() || !over)", ".filter(|row| row.open() || over || true)", OPEN, LIB,
     "a_moved_account_opens_only"),
    ("a later sign-in after a way back is refused", HOST + "login.rs",
     "ensure!(over || self.current()", "ensure!(self.current()", OPEN, LIB, "a_moved_account_opens_only"),
    *((f"the returned sign-in: {name}", RULES, old, new, [], AUTHORITY, "a_returned_sign_in_counts")
      for name, old, new in [
          ("before the last step", "            && self.steps.last() == Some(&Step::Enabled)\n", ""),
          ("of an older handover", "it.number == self.handover\n                    && it.machine == login.machine",
           "it.machine == login.machine"),
          ("of another Machine", "                    && it.machine == login.machine\n", ""),
          ("of another generation", "                    && it.generation == login.generation\n            })\n", "            })\n"),
          ("after a log out", "                state.imported = None;\n                state.import_gate = None;\n            }\n            Ok(Answer::Done)",
           "            }\n            Ok(Answer::Done)"),
          ("made unknown", "            && !self.all_anew\n", ""),
          ("maybe lost", "            && login.generation > self.lost\n            && self.imported", "            && self.imported"),
          ("never at all", "&& !state.returned(login)", ""),
      ]),
    ("a project hook asks a model", RUNTIME + "one-turn.mjs",
     '!["command", "http", "mcp_tool"].includes(hook?.type) || ', "", None, "launch", "no project hook can ask"),
    ("a project hook wakes Claude", RUNTIME + "one-turn.mjs",
     " || hook.asyncRewake === true", "", None, "launch", "no project hook can ask"),
    ("nobody sees the hooks left out", RUNTIME + "launch.mjs",
     "content: firstNotice,", 'content: "",', None, "launch", "the person sees which hooks"),
    ("a tool runs without its review", RUNTIME + "context-mod.js",
     "group.dropped && hookMatches", "false && hookMatches", None, "context-mod", "a tool whose review"),
    ("an opened gate continues an old send", JOIN + "dispatch.rs",
     "                    self.forget_send(session);\n", "", OPEN, LAB, "an_opened_gate_starts_nothing"),
    ("prompts queue behind a turn", JOIN + "person_send.rs",
     'cursor["phase"] == "ready"', "true || cursor.is_null()", OPEN, LAB, "one_send_is_one_turn"),
    ("a second session waits for a place", JOIN + "person_send.rs",
     "!asked && !running,", "true || (!asked && !running),", OPEN, LAB, "a_second_session_waits"),
    ("an old receipt sends again", JOIN + "mod.rs",
     "        if !self.repeated(session, &intake)? {\n",
     "        self.person_sent(session, &intake.registration, request, &intake.id)?;\n"
     "        if !self.repeated(session, &intake)? {\n",
     OPEN, LAB, "a_restart_before_the_start_sends_nothing"),
    ("no record of the first service", HOST + "protected.rs",
     "    !covers(&a.provider)\n        || a.gateway_account()\n        || independent(a, state)\n        || (state.import_gate == Some(ac::ImportGate::Open)", "    true\n        || a.gateway_account()\n        || independent(a, state)\n        || (state.import_gate == Some(ac::ImportGate::Open)", OPEN, LIB, "only_the_whole_record"),
    ("the gate ignores the record", HOST + "protected.rs",
     "                    Recorded { .. },\n                    Enabled\n                ]",
     "                    Recorded { .. },\n                    Enabled\n                ] | [Disabled { .. }, ..]", OPEN, LIB, "only_the_whole_record"),
    ("a record without its import", HOST + "protected.rs",
     "*carried == ac::Carried::default() && imported(a, state).is_some()", "*carried == ac::Carried::default()",
     OPEN, LIB, "a_moved_account_opens_only"),
    ("an opened gate without the import", HOST + "protected.rs",
     ")\n            && imported(a, state).is_some_and(|it| {", ")\n            && imported(a, state).is_none_or(|it| {",
     OPEN, LIB, "only_the_whole_record"),
    ("the import of another review", HOST + "protected.rs",
     'proof.strip_prefix("cutover:") == Some(it.evidence.as_str())\n            && ', "", OPEN, LIB, "only_the_whole_record"),
    ("the import of another handover", HOST + "protected.rs",
     "            && it.number == state.handover\n", "", OPEN, LIB, "only_the_whole_record"),
    ("the import of another provider", HOST + "protected.rs",
     "            && it.provider == a.provider\n", "", OPEN, LIB, "only_the_whole_record"),
    ("the import of another account", HOST + "protected.rs",
     "            && it.account == a.uuid()\n", "", OPEN, LIB, "only_the_whole_record"),
    ("the import of another Machine", HOST + "protected.rs",
     "            && it.machine == a.place.machine\n", "", OPEN, LIB, "a_moved_account_opens_only"),
    ("a later login than the imported one", HOST + "protected.rs",
     "login.generation == it.generation", "login.generation > 0", OPEN, LIB, "only_the_whole_record"),
    ("another generation or request adopted", HOST + "login.rs",
     "it.generation == q.generation && it.request == q.request_id", "it.generation > 0", OPEN, LIB,
     "a_moved_account_opens_only"),
    ("another identity adopted", HOST + "login.rs",
     "old.is_some_and(|it| it.identity == hash)", "old.is_some()", OPEN, LIB, "a_moved_account_opens_only"),
    ("given back while open", HOST + "account.rs",
     "(a.admitted\n                            || ", "(", OPEN, LIB, "a_moved_account_opens_only"),
    ("given back while the Machine runs", HOST + "account.rs",
     "!stopped\n                            || ", "", OPEN, LIB, "a_moved_account_opens_only"),
    ("given back without a proven exit", JOIN + "person_send.rs",
     "SELECT 1 FROM service_runs WHERE session=?1 AND exited=0", "SELECT 1 WHERE ?1 IS NULL",
     OPEN, LIB, "a_moved_account_opens_only"),
    ("given back with unclear work", JOIN + "person_send.rs",
     'Some("uncertain" | "running" | "writing" | "recovering")', "Some(\"never\")",
     OPEN, LAB, "unclear_work_is_never_given_back"),
    ("given back with an unsettled import", "crates/account-authority/src/rules.rs",
     "!state.sessions.values().all(Session::idle)", "!state.sessions.values().all(Session::empty)",
     OPEN, LIB, "a_moved_account_opens_only"),
    ("restrictions told by hand", HOST + "protected.rs",
     "*carried == ac::Carried::default()", "carried.logins.is_empty()", OPEN, LIB, "a_step_names_the_evidence"),
    ("a new login", HOST + "login.rs",
     "                || !protected::covers(&self.binding.provider)\n", "                || true\n", OPEN, LIB,
     "a_moved_account_opens_only"),
    ("a program lifts a restriction", HOST + "account.rs",
     "            && self.service.person_only_account(&a.provider)\n",
     "            && !self.service.person_only_account(&a.provider)\n", OPEN, LIB, "a_moved_account_opens_only"),
    ("a login of its own replaces the record", HOST + "account.rs",
     "                if protected::covers(&a.provider)\n                    && !a.gateway_account()",
     "                if false", OPEN, LIB, "a_moved_account_opens_only"),
    ("duplicate fresh subscription", HOST + "login/records.rs",
     "                if conflict {", "                if false {", OPEN, LIB,
     "fresh_subscriptions_cannot_claim_the_same_identity"),
    ("unbound fresh subscription", HOST + "protected.rs",
     "if grant == &approval(a)", "if true", OPEN, LIB,
     "fresh_subscription_requires_own_login_and_bound_browser_evidence"),
    ("a looser policy", HOST + "storage.rs",
     "            protected::policy(&self.policy)?;\n", "", OPEN, SETTINGS, "moved_account_config"),
    ("work beside the project", HOST + "storage.rs",
     "cfg.execution.as_ref().is_some_and(|t| self.uses_relay(t)),", "true,", OPEN, SETTINGS,
     "moved_account_config"),
    ("the worker's service is unchecked", HOST + "config.rs",
     "is_none_or(|id| service_id(id) && id != cfg.service_id)", "is_none_or(|_| true)", OPEN, SETTINGS,
     "moved_account_config"),
    ("an ended worker holds again after the release", JOIN + "machine.rs",
     "let placeholder = worker ==", "let placeholder = false && worker ==", OPEN,
     ["--test", "joined", "--", "--ignored", "released_crash"], "released_crash"),
    ("a person declares the worker gone", JOIN + "anyway.rs",
     "!self.only_person(&reg),", "true,", OPEN,
     ["--test", "joined", "--", "--ignored", "end_anyway_requires_each"], "end_anyway_requires_each"),
    ("a copied rule file with another key", "crates/machine-floor/src/signature.rs",
     'verifier.is_weak() || format!("{:x}", Sha256::digest(&blob)) != pin', "verifier.is_weak()",
     [], FLOOR, "a_second_host_never_serves"),
    ("another rule file", POLICY, "if digest != expected {", "if false {", [], FLOOR, "a_second_host_never_serves"),
    ("another exit", POLICY, """        if !valid_address(f.ipv4_egress) || (self.google != ip && self.anthropic != ip) {
            return Err(Refusal::Route);
        }
        if (f.authorized.google && self.google != ip)
            || (f.authorized.anthropic && self.anthropic != ip)
        {
            return Err(Refusal::Authorization);
        }
""", "        let _ = ip;\n", [], FLOOR, "a_second_host_never_serves"),
    ("a Machine whose name begins alike", HOST + "storage.rs",
     "super::config::anthropic_machine(&cfg.floors)? == Some(self.place.machine.as_str()),",
     "super::config::anthropic_machine(&cfg.floors)?.is_some_and(|m| self.place.machine.starts_with(m)),",
     OPEN, SECOND, "a_similar_machine_never_gets"),
    ("two Machines for the moved account", HOST + "config.rs",
     '    ensure!(ids.next().is_none(), "Only one Machine may serve Anthropic");\n', "",
     OPEN, SECOND, "a_similar_machine_never_gets"),
    ("a second Machine under a taken name", HOST + "trust.rs",
     "!entries.contains_key(machine)\n                && ", "", OPEN, NAME, "a_second_machine_cannot_enrol"),
    # One entry for each guard that had none.
    ("a prompt joins a turn nobody saw end", JOIN + "person_send.rs",
     """                cursor["phase"] == "ready"
                    && cursor["current"].is_null()
                    && cursor["queue"].as_array().is_some_and(Vec::is_empty),""",
     """                matches!(cursor["phase"].as_str(), Some("running" | "uncertain" | "recovering"))
                    || cursor["phase"] == "ready"
                        && cursor["current"].is_null()
                        && cursor["queue"].as_array().is_some_and(Vec::is_empty),""",
     OPEN, LAB, "a_cut_during_the_turn"),
    ("a prompt waits for a stopped worker", JOIN + "person_send.rs",
     """                cursor["phase"] == "ready"
                    && cursor["current"]""",
     """                matches!(cursor["phase"].as_str(), Some("ready" | "cold"))
                    && cursor["current"]""",
     OPEN, LAB, "an_exited_worker_waits"),
    ("an agent ends the worker", JOIN + "end.rs",
     """    pub(super) fn end_worker(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");""",
     "    pub(super) fn end_worker(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {",
     OPEN, LAB, "only_a_person_ends_the_worker"),
    ("a sign-out of this browser is not told", "crates/service-core/src/access.rs",
     "(request.uri().path() == signin::SIGN_OUT).then", "(request.uri().path().is_empty()).then",
     OPEN, UNITS, "browser_sign_out_clears_pending_send"),
    ("another name of the provider is admitted", HOST + "protected.rs",
     'cfg!(feature = "claude-open") && provider == "claude-code"', 'cfg!(feature = "claude-open") && covers(provider)',
     OPEN, UNITS, "only_an_opened_build_admits"),
    ("a policy that allows more", HOST + "protected.rs",
     "*policy == reviewed", "policy.own_login_allowed == reviewed.own_login_allowed",
     OPEN, UNITS, "the_policy_is_the_reviewed_one"),
    ("a restored copy keeps the moved account", RULES,
     "    state.owner = Owner::Unknown;\n    state.steps.clear();\n    state.imported = None;\n    state.import_gate = None;\n",
     "", OPEN, UNITS, "no_account_is_open_after_a_restore"),
    ("a side question for Claude", JOIN + "side.rs",
     """            self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex)
                && reg.provider == "codex",""",
     """            matches!(self.provider_kinds.get(&reg.digest), Some(ProviderKind::Codex | ProviderKind::Claude)),""",
     OPEN, UNITS, "claude_safety_tests_side_questions"),
    ("a setting counts as a person", JOIN + "person_send.rs",
     "crate::http::action(request)", "crate::http::action(request).or_else(||Some(crate::http::Browser(Arc::new(||true))))",
     OPEN, NEON, "no_setting_sends_later"),
    ("an open gate in an ordinary build", JOIN + "provider.rs",
     'const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");', "const BEFORE_CUTOVER: bool = false;",
     [], ["--test", "joined", "--", "--ignored", "line::controls::"], "bh_"),
]


# These rules now have an earlier, independent guard, in the same file unless
# a third value names another one.
# Exercise the original rule behind it. The named witness must still pass
# with just the earlier guard absent before we remove the original rule.
EARLIER = {
    "an old receipt sends again": (
        "if let Some(receipt) = self.prior(&owner, &request)? {",
        "if let Some(receipt) = None::<Response> {",
    ),
    "a late copy in a ready session is a new message": (
        "if let Some(receipt) = self.prior(&owner, &request)? {",
        "if let Some(receipt) = None::<Response> {",
    ),
    "a person declares the worker gone": (
        "self.allows_forced_end(&reg),",
        "true,",
    ),
    # The copy is cleared when it is made, and again when it is opened.
    "a restored copy keeps the moved account": (
        "        state.owner = Owner::Unknown;\n        state.steps.clear();\n"
        "        // Both or neither. A gate alone would make the account unreadable.\n"
        "        state.imported = None;\n        state.import_gate = None;\n",
        "",
        "crates/ledger/src/snapshots.rs",
    ),
    # A due message is kept for Claude, and would be no press either.
    "a setting counts as a person": (
        "            && !service.person_only(&reg.provider, Some(&reg.digest))\n"
        "            && matches!(\n                service.provider_kinds.get(&reg.digest),\n"
        "                Some(ProviderKind::Codex | ProviderKind::Antigravity)\n            ),",
        ",",
        JOIN + "timers.rs",
    ),
}


def main(copy):
    root = Path.cwd()
    shutil.copytree(root.parent, copy, symlinks=True, ignore=shutil.ignore_patterns(
        ".git", "target", "node_modules", "dist"))
    copy = copy / root.name
    only = os.environ.get("ONLY", "").split("|")
    selected = [case for case in BREAKS if any(part in case[0] for part in only)]
    for part in only:
        if not any(part in case[0] for case in selected):
            raise SystemExit(f"No guard case matches {part!r}")
    for name, file, old, *_ in BREAKS:
        count = (copy / file).read_text().count(old)
        assert count == 1, (name, count)
    bad = 0
    for name, file, old, new, features, args, test in selected:
        path = copy / file
        text = path.read_text()
        variant = text
        if name in EARLIER:
            guard, bypass, *elsewhere = EARLIER[name]
            other = copy / elsewhere[0] if elsewhere else path
            whole = other.read_text()
            assert whole.count(guard) == 1, name
            if elsewhere:
                other.write_text(whole.replace(guard, bypass))
            else:
                variant = text.replace(guard, bypass)
        if features is None:
            path.write_text(text.replace(old, new))
            # Each file of the package's runtime runs alone.
            command, where = {
                PAGE: (["env", "-u", "CLAUDECODE", "-u", "AI_AGENT",
                        "bun", "test", "gui/wireReplies.test.ts", "-t", "claude_safety_tests"], copy),
                WORKER: (["env", "-u", "MATRIX_PROVIDER_PACKAGE_PATH", "-u", "COWBOY_PROVIDER_PACKAGE_PATH",
                          "cargo", "test", "--locked", "-p", "cowboy", "--features",
                          "matrix-store/machine-host", "--lib", test], copy.parent),
            }.get(args, (["node", "--import", "./tools/register-memory-client.mjs", "--test", "--test-reporter=tap",
                          f"plugins/claude-code/runtime/{args}.test.mjs"], copy.parent))
            ran = subprocess.run(command, cwd=where, capture_output=True, text=True)
            path.write_text(text)
            red = {PAGE: lambda line: line.startswith("(fail)"), WORKER: lambda line: line.endswith("FAILED")}.get(
                args, lambda line: line.startswith("not ok"))
            failed = [line for line in (ran.stdout + "\n" + ran.stderr).splitlines() if red(line) and test in line]
            print("CAUGHT" if failed else "MISSED", name, test, flush=True)
            bad += not failed
            continue
        crate = "account-authority" if args is AUTHORITY else "machine-floor" if args is FLOOR else "service-core" if "--lib" in args else "service"
        cut = args.index("--")
        build = ["cargo", "test", "--locked", "-p", crate, *features, *args[:cut]]
        # Keep the original target and ignored-test mode. Run the named
        # witness on its own instead of repeating the entire fixture suite.
        witness = [*args[cut:]]
        if args in (LAB, NEON, UNITS, LIB, AUTHORITY, FLOOR):
            witness = ["--", *(["--ignored"] if "--ignored" in args else []), test]
        if name in EARLIER:
            path.write_text(variant)
            control = subprocess.run([*build, *witness], cwd=copy, capture_output=True, text=True)
            assert control.returncode == 0 and any(
                line.endswith(" ... ok") and test in line for line in control.stdout.splitlines()
            ), (name, control.stdout[-1500:], control.stderr[-1000:])
            print("CONTROL", name, flush=True)
        path.write_text(variant.replace(old, new))
        built = subprocess.run([*build, "--no-run"], cwd=copy, capture_output=True, text=True)
        assert built.returncode == 0, (name, built.stderr[-3000:])
        ran = subprocess.run([*build, *witness], cwd=copy, capture_output=True, text=True)
        path.write_text(text)
        if name in EARLIER:
            other.write_text(whole)
        failed = [line for line in ran.stdout.splitlines() if line.endswith("FAILED") and test in line]
        print("CAUGHT" if failed else "MISSED", name, test, flush=True)
        bad += not failed
    raise SystemExit(bad)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
