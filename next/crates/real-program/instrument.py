"""Like service/test-kills.py at 0306707ed6, run on a disposable next copy only."""
from pathlib import Path
import sys

root = Path(sys.argv[1]).resolve()
db = root / "crates/ledger/src/database.rs"
source = Path(__file__).resolve().parents[2]
if (not (root / ".guest-copy").is_file() or db.resolve() != db
        or db.samefile(source / "crates/ledger/src/database.rs")):
    sys.exit("requires a private copy of next")

marker = '            #[cfg(test)]\n            crate::tests::cut("after");'
text = db.read_text()
if text.count(marker) != 1:
    sys.exit("ledger commit hook changed")
db.write_text(text.replace(marker, """
            static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            println!("commit {n}");
            if std::fs::read_to_string("cut").ok() == Some(n.to_string()) {
                println!("kill {n}");
                loop { std::thread::park(); }
            }"""))
