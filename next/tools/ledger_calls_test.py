import unittest

from ledger_calls import found_in


def kinds(text, name="crates/x/src/a.rs"):
    return {kind for kind, _ in found_in(text, name)}


class Finds(unittest.TestCase):
    def test_slow_work_inside_a_call(self):
        for kind, line in {
            "await": "other.ask().await?;",
            "file": "std::fs::read(path)?;",
            "sleep": "std::thread::sleep(a);",
            "network": "UnixStream::connect(p)?;",
            "process": "Command::new(tool);",
            "compression": "zstd::encode_all(a, 3)?;",
            "signing": "key.sign(b);",
            "lock": "self.state.lock().unwrap();",
        }.items():
            for call in ("db.write_with(|tx| { %s Ok(()) })", "self.db.read_with::<()>(|tx| { %s Ok(()) })"):
                self.assertEqual(kinds("fn f() { " + call % line + " }"), {kind}, line)
            self.assertEqual(kinds("fn f(tx: &Transaction<'_>) -> Result<()> { %s Ok(()) }" % line), {kind})
            self.assertEqual(kinds("fn f(g: impl FnOnce(&Transaction<'_>)) { %s db.write_with(g) }" % line), set(), line)
            self.assertEqual(kinds("fn f() { %s db.write_with(|tx| Ok(())) }" % line), set(), line)

    def test_one_call_deeper(self):
        text = "fn save(p: &Path) { std::fs::write(p, b).ok(); } fn f() { db.write_with(|tx| { save(p); Ok(()) }) }"
        self.assertEqual(found_in(text, "a.rs"), {("file", "f")})
        given = text.replace("fn f()", "fn f(save: impl Fn(&Path))")
        self.assertEqual(found_in(given, "a.rs"), set())

    def test_locks(self):
        for line in ("use std::sync::Mutex;", "use std::sync::{Arc, Mutex};", "use std::{\n fs,\n sync::{Arc, Mutex},\n};", "struct A(std::sync::Mutex<u8>);"):
            self.assertEqual(kinds(line), {"plain-lock"}, line)
        for line in ("use aside::Mutex;", "use tokio::sync::{Mutex, oneshot};", "use std::sync::MutexGuard;"):
            self.assertEqual(kinds(line), set(), line)
        held = "fn f() { let mut on = self.on.lock().unwrap_or_else(|e| e.into_inner()); on.remove(a); %s }"
        for work in ("db.write_with(|tx| Ok(()))?;", "self.db.attempt(id)?;", "std::fs::write(a, b)?;", "file.sync_all()?;", "ask().await;"):
            self.assertEqual(kinds(held % work), {"held"}, work)
            self.assertEqual(kinds(held % ("drop(on); " + work)), set(), work)
        self.assertEqual(kinds("fn f() { let n = self.on.lock().unwrap().len(); db.write_with(|tx| Ok(())) }"), set())

    def test_whole_tables(self):
        read = 'fn f() { db.read_with(|tx| tx.prepare("%s")) }'
        self.assertEqual(kinds(read % "SELECT a FROM log ORDER BY a"), {"whole-table"})
        for bounded in ("SELECT a FROM log WHERE b=?", "SELECT a FROM log LIMIT 9", "SELECT EXISTS(SELECT 1 FROM log)", "SELECT max(a) FROM log"):
            self.assertEqual(kinds(read % bounded), set(), bounded)

    def test_text_comments_and_tests_are_no_calls(self):
        text = '''fn f() { db.write_with(|tx| { // std::fs::read(a)
            tx.execute("sleep(.await", [])?; let c = '"'; Ok(()) }) }
            #[cfg(test)] mod tests { fn g() { db.write_with(|tx| { std::fs::read(a)?; Ok(()) }) } }'''
        self.assertEqual(kinds(text), set())

    def test_other_connections_and_the_runtime(self):
        self.assertEqual(kinds("fn f() { Connection::open_with_flags(a, b) }"), {"open"})
        self.assertEqual(kinds("fn main() { Builder::new_current_thread() }", "crates/service/src/main.rs"), {"one-thread"})


if __name__ == "__main__":
    unittest.main()
