"""The laptop's commands against a stand-in launchd. Linux, needs cc. The real one
is exercised by enroll.py in the Mac sandbox. OLD=path tests another version."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("projects", os.environ.get("OLD", HERE / "projects.py"))
projects = importlib.util.module_from_spec(spec)
spec.loader.exec_module(projects)

LAUNCHCTL = r"""#!@PYTHON@
import os, plistlib, signal, subprocess, sys, time
from pathlib import Path
here = Path(__file__).parent; pid = here / "pid"; word = sys.argv[1]
def alive(n):
    try: return Path("/proc/%d/stat" % n).read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError: return False
if word == "print":
    if sys.argv[2].count("/") < 2: sys.exit(0)
    if not pid.exists(): sys.exit(1)
    n = int(pid.read_text())
    print("\tpid = %d" % n if alive(n) else "waiting"); sys.exit(0)
if word == "list": sys.exit(0)
if word == "bootstrap":
    deny = here / "deny"
    if deny.exists() and os.path.basename(os.readlink(deny.read_text())) != (here / "good").read_text():
        sys.exit("Bootstrap failed: 5: Input/output error")
    job = plistlib.loads(Path(sys.argv[3]).read_bytes())
    child = subprocess.Popen(["bash", *job["ProgramArguments"]], start_new_session=True, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=open(job["StandardErrorPath"], "a"))
    pid.write_text(str(child.pid)); sys.exit(0)
if word == "bootout":
    n = int(pid.read_text()); pid.unlink()
    if alive(n): os.kill(n, signal.SIGTERM)
"""

# One program for both parts. The Machine registers, binds and, when asked,
# starts a worker in its own group; the worker starts one child.
PROGRAM = r"""
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
static void bound(const char *p){struct sockaddr_un a={.sun_family=AF_UNIX};strcpy(a.sun_path,p);
  bind(socket(AF_UNIX,SOCK_STREAM,0),(void*)&a,sizeof a);}
int main(int c,char**v){
  signal(SIGCHLD,SIG_IGN);
  if(strstr(v[0],"worker")){if(!fork())execlp("sleep","sleep","300",NULL);for(;;)pause();}
  if(STOPS)return 0;
  bound("run/broker");bound("run/usage");
  FILE*f=fopen("state/machine-id","w");fputs("portable",f);fclose(f);unlink("config/enroll.once");
  for(;;){if(!access("go",F_OK)){unlink("go");if(!fork()){setpgid(0,0);
    char p[4096];for(int i=1;i<c;i++)if(!strcmp(v[i],"--worker-command"))strcpy(p,v[i+1]);
    execl(p,p,"--session-id","n-a",NULL);}}usleep(50000);}
}
"""


def alive(pid):
    try:
        return Path("/proc/%d/stat" % pid).read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


def executable(pid):
    try:
        return os.readlink("/proc/%d/exe" % pid) if alive(pid) else ""
    except OSError:  # a set-id program of this user
        return ""


class Commands(unittest.TestCase):
    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.top = Path(holder.name).resolve()
        self.home, self.bin = self.top / "home", self.top / "bin"
        for name in ("one", "two"):
            (self.home / name / ".git").mkdir(parents=True)
        self.bin.mkdir()
        stubs = dict(launchctl=LAUNCHCTL.replace("@PYTHON@", sys.executable), lipo="#!/bin/sh\n",
                     codesign="#!/bin/sh\n", lsof="#!/bin/sh\n", stat="#!/bin/sh\necho 0\n",
                     cp='#!/bin/sh\nshift\nexec %s -Rp "$@"\n' % shutil.which("cp"))
        for name, text in stubs.items():
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        # The launcher's own PATH is the laptop's; keep this one for the stand-in.
        kept = dict(os.environ), sys.platform, projects.PATH
        os.environ.update(HOME=str(self.home), PATH=str(self.bin) + ":" + os.environ["PATH"])
        sys.platform, projects.PATH = "darwin", os.environ["PATH"]
        if hasattr(projects, "executable"):
            real = projects.executable
            projects.executable = executable
            self.addCleanup(setattr, projects, "executable", real)

        def back():
            os.environ.clear()
            os.environ.update(kept[0])
            sys.platform, projects.PATH = kept[1:]
        self.addCleanup(back)
        self.root = self.home / ".local/state/matrix-next"
        self.addCleanup(self.sweep)
        self.first, self.second = self.package("a"), self.package("b")

    def sweep(self):
        for entry in Path("/proc").iterdir():
            if entry.name.isdigit():
                try:
                    if str(self.top) in os.readlink(entry / "exe"):
                        os.killpg(os.getpgid(int(entry.name)), signal.SIGKILL)
                except OSError:
                    pass

    def package(self, name, stops=False):
        folder = self.top / name
        folder.mkdir()
        source = self.top / "p.c"
        source.write_text("/*%s*/static const char*tag=\"%s\";\n" % (name, name) + PROGRAM)
        subprocess.run(["cc", "-w", "-DSTOPS=%d" % stops, "-o", folder / "next-machine-copy", source], check=True)
        shutil.copy(folder / "next-machine-copy", folder / "matrix-acp-worker")
        (folder / "template.plist").write_bytes(b"<plist version='1.0'><dict/></plist>")
        (folder / "worker-generation").write_text("worker-" + name)
        sums = "".join("%s  %s\n" % (hashlib.sha256((folder / n).read_bytes()).hexdigest(), n)
                       for n in projects.MEMBERS)
        (folder / "SHA256SUMS").write_text(sums)
        return folder, hashlib.sha256(sums.encode()).hexdigest()

    def command(self, *words, token=""):
        sys.stdin = io.StringIO(token)
        try:
            with contextlib.redirect_stdout(io.StringIO()) as out:
                code = projects.main(list(map(str, words)), {})
            self.report = json.loads(out.getvalue())
            return code
        except (Exception, SystemExit) as stop:
            return str(stop) or "stopped"
        finally:
            sys.stdin = sys.__stdin__

    def install(self, package, *more, named=("one",), codex="none"):
        words = ["install", "--package", package[0], "--sums", package[1], "--url", "http://localhost:1",
                 "--service", "svc", "--machine", "portable", *more]
        if hasattr(projects, "codex_release"):
            words += ["--codex", codex]
        for name in named:
            words += ["--project", self.home / name]
        return self.command(*words, token="t" * 40)

    def state(self):
        laptop = projects.Laptop(self.home)
        listed = json.loads((self.root / "config/projects.json").read_text())["workspaces"]
        return dict(current=laptop.program(), previous=laptop.program("previous"),
                    projects=[p.partition("=")[2] for p in listed], running=bool(laptop.pid()))

    def bystander(self):
        """Somebody's own program that only names a file below the directory."""
        tail = subprocess.Popen(["tail", "-f", str(self.root / "logs/machine.log")], stdout=subprocess.DEVNULL)
        self.addCleanup(tail.wait)
        self.addCleanup(tail.kill)
        return tail

    def session(self):
        (self.root / "go").touch()
        for _ in range(100):
            found = [int(p.name) for p in Path("/proc").iterdir() if p.name.isdigit()
                     and executable(int(p.name)).startswith(str(self.root.resolve()))
                     and executable(int(p.name)).endswith("/matrix-acp-worker")]
            if found:
                children = Path("/proc/%d/task/%d/children" % (found[0], found[0])).read_text().split()
                if children:
                    return found[0], int(children[0])
            time.sleep(.05)
        self.fail("no worker")

    def test_bystander_outlives_update_previous_and_off(self):
        self.assertEqual(self.install(self.first), 0)
        tail = self.bystander()
        self.assertEqual(self.install(self.second), 0)
        self.assertIsNone(tail.poll(), "update ended somebody's program")
        self.assertEqual(self.command("previous"), 0)
        self.assertIsNone(tail.poll(), "previous ended somebody's program")
        self.assertEqual(self.command("off"), 0)
        self.assertIsNone(tail.poll(), "off ended somebody's program")

    def test_sessions_end_only_when_asked_and_alone(self):
        self.assertEqual(self.install(self.first), 0)
        worker, child = self.session()
        tail = self.bystander()
        before = self.state()
        for words in (["off"], ["previous"]):
            self.assertNotEqual(self.command(*words), 0)
        self.assertIn("session workers are running", str(self.install(self.second)))
        self.assertEqual(self.state(), before)
        self.assertTrue(alive(worker) and alive(child))
        self.assertEqual(self.command("off", "--end-sessions"), 0)
        self.assertFalse(alive(worker) or alive(child))
        self.assertIsNone(tail.poll(), "--end-sessions ended somebody's program")

    def ready(self):
        self.assertEqual(self.install(self.first), 0)
        self.assertEqual(self.install(self.second), 0)
        return self.state()

    def test_refused_bootstrap_brings_everything_back(self):
        before = self.ready()
        (self.bin / "deny").write_text(str(self.root / "current"))
        (self.bin / "good").write_text(before["current"])
        self.assertNotEqual(self.install(self.package("c"), named=("one", "two")), 0)
        self.assertEqual(self.state(), before)

    def test_program_that_stops_brings_everything_back(self):
        before = self.ready()
        launcher = (self.root / "matrix-next-machine").read_bytes()
        until = projects.until
        projects.until = lambda test, seconds: until(test, min(seconds, 3))
        self.addCleanup(setattr, projects, "until", until)
        self.assertNotEqual(self.install(self.package("c", stops=True), named=("one", "two")), 0)
        self.assertEqual(self.state(), before)
        self.assertEqual((self.root / "matrix-next-machine").read_bytes(), launcher)

    def codex(self, digest, version):
        source = self.top / "plugins"
        content = source / "codex/generations" / digest / "content"
        content.mkdir(parents=True)
        (content / "plugin-release.json").write_text(json.dumps(dict(plugin_version=version)))
        (source / "trust").mkdir(exist_ok=True)
        link = source / "codex/active"
        link.unlink(missing_ok=True)
        link.symlink_to("generations/" + digest)
        return source

    def test_failed_codex_copy_leaves_the_machine_on(self):
        before = self.ready()
        self.assertNotEqual(self.install(self.package("c"), "--codex-from", self.top / "absent"), 0)
        self.assertEqual(self.state(), before)

    def test_update_renews_codex_and_names_it(self):
        old, new = "a" * 64, "b" * 64
        self.assertEqual(self.install(self.first, "--codex-from", self.codex(old, "1.0"), codex=old), 0)
        source = self.codex(new, "2.0")
        active = self.root / "state/plugins/codex/active"
        if hasattr(projects, "codex_release"):
            self.assertIn("the service expects", self.install(self.second, codex=new))
            self.assertEqual(active.resolve().name, old)
        self.assertEqual(self.install(self.second, "--codex-from", source, codex=new), 0)
        self.assertEqual(active.resolve().name, new, "the old Codex was kept without a word")
        self.assertEqual(self.report["codex"], dict(digest=new, version="2.0"))
        self.assertEqual(self.command("check", "--codex", new), 0)
        self.assertEqual(self.command("check", "--codex", old), 1)

    def patch(self, place, name, value):
        kept = getattr(place, name)
        self.addCleanup(setattr, place, name, kept)
        setattr(place, name, value)
        return kept

    def test_full_disk_brings_everything_back(self):
        before, full = self.ready(), []

        def opened(path, flags, *mode, **more):
            if str(path).endswith("matrix-next-machine.part"):
                full.append(path)
            if full and flags & os.O_CREAT:
                raise OSError(28, "No space left on device")
            return real(path, flags, *mode, **more)
        real = self.patch(os, "open", opened)
        answer = self.install(self.package("c"), "--url", "http://localhost:2", named=("one", "two"))
        self.assertTrue(full)
        self.assertEqual(self.state(), before)
        self.assertIn("Everything earlier is back", answer)

    def test_launchctl_without_an_answer_brings_everything_back(self):
        before, hung = self.ready(), []

        def run(command, **more):
            # Once for the new version, and once on the way back.
            if command[:2] == ("launchctl", ["bootstrap", "print", ""][len(hung)]):
                hung.append(command)
                raise subprocess.TimeoutExpired(command, 60)
            return real(command, **more)
        real = self.patch(subprocess, "run", run)
        answer = self.install(self.package("c"), named=("one", "two"))
        self.assertEqual(len(hung), 2)
        self.assertEqual(self.state(), before)
        self.assertIn("Everything earlier is back", answer)

    def test_a_new_program_that_cannot_be_stopped_is_named(self):
        self.ready()
        calls = []

        def stop(laptop, end_sessions):
            calls.append("stop")
            if len(calls) == 3:
                raise SystemExit("the Machine did not stop")
            return real_stop(laptop, end_sessions)

        def start(laptop):
            calls.append("start")
            return real_start(laptop) and calls.count("start") > 1
        real_stop = self.patch(projects.Laptop, "stop", stop)
        real_start = self.patch(projects.Laptop, "start", start)
        answer = self.install(self.package("c"))
        self.assertIn("STILL RUNS", answer)
        self.assertNotIn("Everything earlier is back", answer)

    def test_a_failed_update_after_off_says_off(self):
        self.ready()
        self.assertEqual(self.command("off"), 0)
        self.patch(projects.Laptop, "start", lambda laptop: False)
        answer = self.install(self.package("c"))
        self.assertIn("OFF, as before", answer)
        self.assertNotIn("Everything earlier is back", answer)

    def test_start_when_only_the_program_is_gone(self):
        before = self.ready()
        os.kill(projects.Laptop(self.home).pid(), signal.SIGKILL)
        self.assertFalse(self.state()["running"])
        self.assertEqual(self.command("start"), 0)
        self.assertEqual(self.state(), before)

    def test_the_way_back_accepts_the_words_of_check(self):
        self.ready()
        for word in ("previous", "off", "start", "off"):
            self.assertEqual(self.command(word, "--codex", "none"), 0, word)
        self.assertFalse(self.state()["running"])

    def read_only(self, release):
        for folder in (release / "content/runtime", release / "content"):
            folder.mkdir(parents=True, exist_ok=True)
            (folder / "part").write_text("x")
            folder.chmod(0o500)
            self.addCleanup(lambda f=folder: f.exists() and f.chmod(0o700))

    def test_an_interrupted_codex_copy_is_made_again(self):
        digest, later = "a" * 64, "b" * 64
        self.ready()
        source = self.codex(digest, "1.0")
        kept = self.root / "state/plugins/codex/generations"
        active = self.root / "state/plugins/codex/active"
        # Cut off in the middle, by this version and by the one before.
        self.read_only(source / "codex/generations" / digest)
        self.read_only(kept / (digest + ".part"))
        for folder in (kept / digest / "content", kept / digest / "content/runtime"):
            self.addCleanup(lambda f=folder: f.exists() and f.chmod(0o700))
        self.assertEqual(self.install(self.second, "--codex-from", source, codex=digest), 0)
        self.assertTrue((active / "content/plugin-release.json").is_file(), "the wrong tree became the release")
        self.assertEqual([p.name for p in kept.iterdir()], [digest])
        # Damage that is already in place is repaired too.
        source = self.codex(later, "2.0")
        self.read_only(kept / later)
        self.assertEqual(self.install(self.first, "--codex-from", source, codex=later), 0)
        self.assertEqual(self.report["codex"], dict(digest=later, version="2.0"))

    def test_sessions_are_seen_behind_a_linked_directory(self):
        (self.top / "elsewhere").mkdir()
        (self.home / ".local").symlink_to(self.top / "elsewhere")
        self.assertEqual(self.install(self.first), 0)
        worker, _ = self.session()
        self.assertIn("session workers are running", str(self.command("off")))
        self.assertTrue(alive(worker))

    def test_an_earlier_machine_that_ends_is_noticed_without_launchctl(self):
        """The stand-in's list is empty, as it may be over SSH."""
        folder = self.home / ".local/state/cowboy-machine/bootstrap"
        folder.mkdir(parents=True)
        source = self.top / "s.c"
        source.write_text("#include <unistd.h>\nint main(void){for(;;)pause();}\n")
        subprocess.run(["cc", "-o", folder / "cowboy-machine", source], check=True)
        earlier, second = (subprocess.Popen([folder / "cowboy-machine"]) for _ in range(2))
        for process in (earlier, second):
            self.addCleanup(process.wait)
            self.addCleanup(process.kill)
        self.assertEqual(self.install(self.first), 0)
        self.assertEqual(sorted(row[:2] for row in self.report.get("legacy", [])),
                         sorted(["bootstrap/cowboy-machine", p.pid] for p in (earlier, second)))

        def start(laptop):
            earlier.kill()
            earlier.wait()
            return real(laptop)
        real = self.patch(projects.Laptop, "start", start)
        self.assertEqual(self.install(self.second), 1)
        self.assertEqual(self.report["others_changed"], ["bootstrap/cowboy-machine"])


if __name__ == "__main__":
    unittest.main()
