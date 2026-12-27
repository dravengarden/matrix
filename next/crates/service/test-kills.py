"""Run from next/. Instrument the existing commit cut only in a disposable build."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile

def run(binary, name, root, cut):
    env = dict(os.environ, JOIN_TEST_ROOT=str(root), JOIN_CUT=str(cut))
    child = subprocess.Popen([binary, "--ignored", "--exact", name, "--nocapture"],
                             env=env, start_new_session=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT)
    try:
        status = child.wait(timeout=40)
    finally:
        # The fake service owns its isolate, including after SIGKILL.
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    log = child.stdout.read().decode()
    if status == 0 and "1 passed" in log:
        return True
    if name == "story" and status == -signal.SIGKILL and f"commit {cut}." in log:
        return False
    raise RuntimeError(log)

with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    for name in ["Cargo.toml","Cargo.lock"]:
        shutil.copy(name,root)
    for name in ["crates","contract"]:
        shutil.copytree(name,root/name)
    db = root/"crates/ledger/src/database.rs"
    marker = '            #[cfg(test)]\n            crate::tests::cut("after");'
    text = db.read_text()
    assert text.count(marker) == 1
    db.write_text(text.replace(marker, '''
            static COUNT: std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
            let n=COUNT.fetch_add(1,std::sync::atomic::Ordering::SeqCst)+1;
            if std::env::var("JOIN_CUT").ok()==Some(n.to_string()){
                eprintln!("commit {n}.");
                std::process::Command::new("kill").arg("-KILL").arg(std::process::id().to_string()).status().unwrap();
                panic!("kill failed");
            }'''))
    build=subprocess.check_output(["cargo","test","--locked","-p","service","--test","joined",
        "--no-run","--message-format=json","--target-dir",str(Path.cwd()/"target/kill-test")],cwd=root)
    binary,=[entry["executable"] for line in build.splitlines() if (entry:=json.loads(line)).get("executable") and entry["target"]["name"]=="joined"]
    for n in range(1,128):
        home=root/str(n)
        home.mkdir()
        if run(binary,"story",home,n):
            assert n>10
            print(f"Recovered all {n-1} commits")
            break
        run(binary,"recovery",home,0)
        print(f"Recovered commit {n}",flush=True)
    else:
        raise RuntimeError("story did not finish")
