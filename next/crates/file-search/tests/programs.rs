//! The real program with the real sandbox. This test is its parent, as the
//! Machine is in service. Needs the dev shell's MATRIX_AGENT_SANDBOX_* tools
//! and a systemd user manager.
#![allow(clippy::disallowed_methods)]
use serde_json::{Value, json};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command},
    time::Duration,
};

struct Files(Child);
impl Drop for Files {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn ask(socket: &Path, session: &str, step: Value) -> Value {
    let mut stream = UnixStream::connect(socket).unwrap();
    let request = json!({"type":"program","session":session,"step":step});
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn start(socket: &Path, code: &str, timeout_ms: u64) -> String {
    let source = format!("export default async function ({{ matrix }}) {{\n{code}\n}}\n");
    let sdk = "export default (call) => ({ matrix: { call } });";
    let step = json!({"kind":"start","source":source,"typescript":false,"timeout_ms":timeout_ms,"sdk":sdk});
    let answer = ask(socket, "n-a", step);
    answer["value"]["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"))
        .to_owned()
}

/// Answers every operation with its own name and returns the end.
fn finish(socket: &Path, run: &str) -> Value {
    loop {
        let found = ask(socket, "n-a", json!({"kind":"poll","run":run}));
        assert_eq!(found["ok"], true, "{found}");
        let values = found.to_string().matches(',').count();
        assert!(values < 262_000, "{values} values in one answer");
        if found["value"]["done"].is_object() {
            return found["value"]["done"].clone();
        }
        for call in found["value"]["calls"].as_array().unwrap() {
            let reply = if call["operation"] == "refused" {
                json!({"error":{"code":"not_found","message":"refused: not_found"}})
            } else {
                json!({"ok":[call["operation"],call["arguments"]]})
            };
            let step = json!({"kind":"reply","run":run,"call":call["call"],"reply":reply});
            assert_eq!(ask(socket, "n-a", step)["ok"], true);
        }
    }
}

#[test]
#[ignore = "sandbox tools"]
fn a_program_reaches_nothing_but_the_service() {
    assert!(std::env::var_os("MATRIX_AGENT_SANDBOX_SUPERVISOR").is_some());
    let place = tempfile::tempdir().unwrap();
    let socket = place.path().join("files.sock");
    let _files = Files(
        Command::new(env!("CARGO_BIN_EXE_matrix-next-files"))
            .arg("--socket")
            .arg(&socket)
            .arg("--workspace")
            .arg(place.path())
            .spawn()
            .unwrap(),
    );
    while !socket.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }

    // Operations in parallel, a refusal, and nothing of this host.
    let run = start(
        &socket,
        r#"const [a, b] = await Promise.all([matrix.call("one", { n: 1 }), matrix.call("two", {})]);
        let code; try { await matrix.call("refused", {}); } catch (e) { code = e.code + "/" + e.message; }
        let net = "open"; try { await fetch("http://127.0.0.1:22"); } catch { net = "closed"; }
        let fs = "none"; try { fs = String((await import("node:fs")).readdirSync("/home")); } catch {}
        return { a, b, code, net, fs };"#,
        20_000,
    );
    // Another session cannot name the run.
    let other = ask(&socket, "n-b", json!({"kind":"poll","run":run}));
    assert_eq!(other["error"], "no such program");
    let done = finish(&socket, &run);
    assert_eq!(
        done["frame"]["value"],
        json!({"a":["one",{"n":1}],"b":["two",{}],"code":"not_found/refused: not_found","net":"closed","fs":"none"}),
        "{done}"
    );
    // The answer is given once, then the run is forgotten.
    let gone = ask(&socket, "n-a", json!({"kind":"poll","run":run}));
    assert_eq!(gone["error"], "no such program");

    // Neither an argument nor a result can be deeper than the line of the
    // Machine takes, and parallel arguments are spread over several answers.
    let run = start(
        &socket,
        r#"const deep = (n) => { let v = 0; for (let i = 0; i < n; i++) v = [v]; return v; };
        const call = (op, value) => matrix.call(op, { value }).catch((e) => e.code);
        const wide = new Array(100_000).fill(0);
        return [await call("one", deep(80)), (await call("one", deep(40)))[0],
          ...await Promise.all([1, 2, 3].map(() => call("refused", wide)))];"#,
        20_000,
    );
    let done = finish(&socket, &run);
    assert_eq!(
        done["frame"]["value"],
        json!([
            "invalid_argument",
            "one",
            "not_found",
            "not_found",
            "not_found"
        ]),
        "{done}"
    );
    let run = start(
        &socket,
        "let v = 0; for (let i = 0; i < 80; i++) v = [v]; return v;",
        20_000,
    );
    assert_eq!(
        finish(&socket, &run),
        json!({"frame":{"done":false,"error":{"code":"result_not_json"},"logs":""}})
    );

    let run = start(&socket, "while (true) {}", 1_000);
    assert_eq!(finish(&socket, &run)["error"]["code"], "timeout");

    // Six at most. A cancelled one makes room at once, abandoned ones after
    // the lease.
    let endless = "await matrix.call('one', {}); await new Promise(() => {});";
    let open: Vec<_> = (0..6).map(|_| start(&socket, endless, 60_000)).collect();
    let seventh = json!({"kind":"start","source":"export default 1","typescript":false,"timeout_ms":1000,"sdk":""});
    assert_eq!(ask(&socket, "n-a", seventh)["error"], "too many programs");
    let cancel = |run: &str| ask(&socket, "n-a", json!({"kind":"cancel","run":run}));
    assert_eq!(cancel(&open[0])["ok"], true);
    let run = start(&socket, "return 7;", 20_000);
    assert_eq!(finish(&socket, &run)["frame"]["value"], 7);
    std::thread::sleep(Duration::from_secs(7));
    for run in &open {
        assert_eq!(cancel(run)["error"], "no such program");
    }
}
