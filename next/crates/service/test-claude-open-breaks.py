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
SETTINGS = ["--test", "host", "--", "moved_account_config"]
BREAKS = [
    ("a send stays open for ever", JOIN + "person_send.rs",
     "sent.at.elapsed() < self.person_window\n                    && ", "", OPEN, LAB, "an_old_send_expires"),
    ("a start needs no fresh send", JOIN + "person_send.rs",
     "        self.fresh(session, source)\n    }\n\n    /// One send", "        true\n    }\n\n    /// One send",
     OPEN, LAB, "a_restart_before_the_start_sends_nothing"),
    ("a send survives the lost line", JOIN + "wait.rs",
     "        *self.runtime.lock().unwrap() = Runtime::default();",
     "        let mut rt = self.runtime.lock().unwrap();\n        let person = std::mem::take(&mut rt.person);\n"
     "        *rt = Runtime { person, ..Default::default() };\n        drop(rt);",
     OPEN, LAB, "a_lost_line_ends_the_send"),
    ("an opened gate continues an old send", JOIN + "dispatch.rs",
     "                    self.forget_send(session);\n", "", OPEN, LAB, "an_opened_gate_starts_nothing"),
    ("prompts queue behind a turn", JOIN + "person_send.rs",
     'cursor["phase"] == "ready"', "true || cursor.is_null()", OPEN, LAB, "one_send_is_one_turn"),
    ("a second session waits for a place", JOIN + "person_send.rs",
     "!asked && !running,", "true || (!asked && !running),", OPEN, LAB, "a_second_session_waits"),
    ("an old receipt sends again", JOIN + "mod.rs",
     "        if !self.repeated(session, &intake)? {\n",
     "        self.person_sent(session, &intake.registration, request, &intake.id);\n"
     "        if !self.repeated(session, &intake)? {\n",
     OPEN, LAB, "a_restart_before_the_start_sends_nothing"),
    ("no record of the first service", HOST + "protected.rs",
     "    !covers(&a.provider)\n        || (matches!(", "    true\n        || (matches!(", OPEN, LIB, "only_the_whole_record"),
    ("the gate ignores the record", HOST + "protected.rs",
     "                Recorded { .. },\n                Enabled\n            ]",
     "                Recorded { .. },\n                Enabled\n            ] | [Disabled { .. }, ..]", OPEN, LIB, "only_the_whole_record"),
    ("a record without its import", HOST + "protected.rs",
     "*carried == ac::Carried::default() && imported(a, state).is_some()", "*carried == ac::Carried::default()",
     OPEN, LIB, "a_moved_account_opens_only"),
    ("an opened gate without the import", HOST + "protected.rs",
     ") && imported(a, state).is_some_and(|it| {", ") && imported(a, state).is_none_or(|it| {",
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
    ("an open gate in an ordinary build", JOIN + "provider.rs",
     'const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");', "const BEFORE_CUTOVER: bool = false;",
     [], ["--test", "joined", "--", "--ignored", "line::controls::"], "bh_"),
]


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
        path.write_text(text.replace(old, new))
        cut = args.index("--")
        build = ["cargo", "test", "--locked", "-p", "service", *features, *args[:cut]]
        built = subprocess.run([*build, "--no-run"], cwd=copy, capture_output=True, text=True)
        assert built.returncode == 0, (name, built.stderr[-3000:])
        ran = subprocess.run([*build, *args[cut:]], cwd=copy, capture_output=True, text=True)
        path.write_text(text)
        failed = [line for line in ran.stdout.splitlines() if line.endswith("FAILED") and test in line]
        print("CAUGHT" if failed else "MISSED", name, flush=True)
        bad += not failed
    raise SystemExit(bad)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
