"""Remove one rule at a time in a disposable copy. Each test must notice.

Every entry names the file, the exact text, its replacement, the features of
the build and the test that has to fail.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys

JOIN = "crates/service/src/join/"
HOST = "crates/service/src/host/"
OPEN = ["--features", "claude-open"]
LAB = ["--test", "joined", "--", "--ignored", "person_send::"]
LIB = ["--lib", "--", "host::storage"]
UNITS = ["--lib", "--"]
RELAY = "crates/service/src/execution/network.rs"
RULES = "crates/account-authority/src/rules.rs"
AUTHORITY = ["--test", "rules", "--"]
RUNTIME = "../plugins/claude-code/runtime/"
SETTINGS = ["--test", "host", "--", "moved_account_config"]
FLOOR = ["--lib", "--"]
SECOND = ["--test", "host", "--", "a_similar_machine_never_gets"]
NAME = ["--test", "host", "--", "a_second_machine_cannot_enrol"]
POLICY = "crates/machine-floor/src/policy.rs"
NEON = ["--test", "joined", "--", "--ignored", "person_send::claude_safety_tests::"]
HANDOFF = ["--lib", "--", "--ignored", "claude_safety_tests_handoff"]
BREAKS = [
    ("another request inherits the action", "crates/service/src/http.rs",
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
    ("scoped Create loses the browser", HOST + "access.rs",
     "if person && method == axum::http::Method::POST", "if person && request.uri().path() == crate::PATH",
     OPEN, NEON, "scoped_create_needs_its_browser"),
    ("dead Resume leaves a wish", JOIN + "again.rs",
     "!self.only_person(&self.registration(s)?),", "true,", OPEN, NEON, "dead_resume_cannot_leave_a_wish"),
    ("worker exit feeds the lease queue", JOIN + "actor.rs",
     "if !self\n                .service\n                .only_person(&self.service.registration(&self.session)?)",
     "if true", OPEN, NEON, "exit_before_claim"),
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
    ("a sign-out is not told", HOST + "access.rs",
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
     "    !covers(&a.provider)\n        || (state.import_gate == Some(ac::ImportGate::Open)", "    true\n        || (state.import_gate == Some(ac::ImportGate::Open)", OPEN, LIB, "only_the_whole_record"),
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
     "            !protected::covers(&self.binding.provider)\n", "            true\n", OPEN, LIB,
     "a_moved_account_opens_only"),
    ("a program lifts a restriction", HOST + "account.rs",
     "            && self.service.person_only_account(&a.provider)\n",
     "            && !self.service.person_only_account(&a.provider)\n", OPEN, LIB, "a_moved_account_opens_only"),
    ("a login of its own replaces the record", HOST + "account.rs",
     "                if protected::covers(&a.provider) {\n                    return Err(Code::FORBIDDEN);",
     "                if false {\n                    return Err(Code::FORBIDDEN);", OPEN, LIB,
     "a_moved_account_opens_only"),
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
    ("an open gate in an ordinary build", JOIN + "provider.rs",
     'const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");', "const BEFORE_CUTOVER: bool = false;",
     [], ["--test", "joined", "--", "--ignored", "line::controls::"], "bh_"),
]


# These rules now have an earlier, independent guard in the same file.
# Exercise the original rule behind it. The named witness must still pass
# with just the earlier guard absent before we remove the original rule.
EARLIER = {
    "an old receipt sends again": (
        "if let Some(receipt) = self.prior(&owner, &request)? {",
        "if let Some(receipt) = None::<Response> {",
    ),
    "a person declares the worker gone": (
        "self.allows_forced_end(&reg),",
        "true,",
    ),
}


def main(copy):
    root = Path.cwd()
    shutil.copytree(root.parent, copy, symlinks=True, ignore=shutil.ignore_patterns(
        ".git", "target", "node_modules", "dist"))
    copy = copy / root.name
    for name, file, old, *_ in BREAKS:
        count = (copy / file).read_text().count(old)
        assert count == 1, (name, count)
    only = os.environ.get("ONLY", "")
    bad = 0
    for name, file, old, new, features, args, test in BREAKS:
        if only not in name:
            continue
        path = copy / file
        text = path.read_text()
        variant = text
        if name in EARLIER:
            guard, bypass = EARLIER[name]
            assert text.count(guard) == 1, name
            variant = text.replace(guard, bypass)
        if features is None:
            path.write_text(text.replace(old, new))
            # A case of the package's runtime. Each file runs alone.
            ran = subprocess.run(["node", "--import", "./tools/register-memory-client.mjs", "--test", "--test-reporter=tap",
                                  "plugins/claude-code/runtime/" + args + ".test.mjs"], cwd=copy.parent, capture_output=True, text=True)
            path.write_text(text)
            failed = [line for line in ran.stdout.splitlines() if line.startswith("not ok") and test in line]
            print("CAUGHT" if failed else "MISSED", name, flush=True)
            bad += not failed
            continue
        crate = "account-authority" if args is AUTHORITY else "machine-floor" if args is FLOOR else "service"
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
        failed = [line for line in ran.stdout.splitlines() if line.endswith("FAILED") and test in line]
        print("CAUGHT" if failed else "MISSED", name, flush=True)
        bad += not failed
    raise SystemExit(bad)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
