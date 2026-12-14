//! Contained JavaScript/TypeScript execution powered by Cowboy's sandbox:
//! `cowboy-sandbox-supervisor` (delegated cgroup v2, independent deadline watchdog,
//! cooperative early cancellation, seccomp-BPF denylist, pinned bubblewrap with
//! minimal tool closures), `esbuild` TS/JS compilation inside the sandbox, and
//! 3-isolate `workerd` execution (`runner` -> `program` -> `gateway` -> Unix
//! socket broker) wired to Cowboy's async [`Host`] + [`ReplyBudget`] +
//! two-phase relay commit hooks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::supervisor::{
    BROKER_SOCKET, CA_BUNDLE, RUN_FILES, ToolClosure, monotonic_ns, resolve_tool_closure,
};
use crate::supervisor_client::{SupervisorClient, decode_base64, seccomp_filter_count};
use rand::Rng as _;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixListener;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::{
    CallBudget, Host, MAX_BROKER_BYTES, MAX_CALLS, MAX_REPLY_BYTES, ReplyBudget, error, problem,
};

const MAX_COMPILED_BYTES: usize = 256 * 1024;
const MAX_CONCURRENT_CALLS: usize = 4;
const DEFAULT_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const HARD_TIMEOUT_GRACE: Duration = Duration::from_secs(5);

const RUNNER_JS: &str = r#"
// 256 KiB payload + 4 KiB logs + wrapper headroom (matches Bun MAX_REPLY_BYTES, under supervisor 1 MiB cap).
const MAX_ENVELOPE = 270336;

async function readBounded(stream, limit) {
  if (!stream) return "";
  const reader = stream.getReader();
  const chunks = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const buf = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    buf.set(c, at);
    at += c.length;
  }
  return new TextDecoder("utf-8", { fatal: true }).decode(buf);
}

export default {
  async test(_ctrl, env) {
    let frame;
    try {
      const res = await env.PROGRAM.fetch("http://program/run", { method: "POST" });
      const text = await readBounded(res.body, MAX_ENVELOPE);
      if (text === null) {
        frame = { done: false, error: { code: "result_too_large", message: "Result exceeded the inline limit (16 KiB); return only needed fields or paginate the read" }, logs: "" };
      } else {
        const parsed = JSON.parse(text);
        if (parsed && typeof parsed === "object" && typeof parsed.done === "boolean") {
          frame = parsed;
        } else {
          frame = { done: false, error: { code: "program_error", message: "Malformed program frame; return a JSON-serializable value from the async program" }, logs: "" };
        }
      }
    } catch (err) {
      frame = {
        done: false,
        error: { code: "program_error", message: String(err?.message ?? err).slice(0, 2000) },
        logs: "",
      };
    }
    console.log(`COWBOY_BLITZ_TERMINAL ${env.NONCE} ${JSON.stringify(frame)}`);
  },
};
"#;

const GATEWAY_JS: &str = r#"
export default {
  async fetch(request, env) {
    const body = await request.text();
    const res = await env.BROKER.fetch("http://broker/call", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-blitz-nonce": env.NONCE,
      },
      body,
    });
    const text = await res.text();
    return new Response(text, {
      status: res.status,
      headers: { "content-type": "application/json" },
    });
  },
};
"#;

const PROGRAM_ENTRY_JS: &str = r#"
// Capture trusted intrinsics before loading untrusted user code via dynamic import.
const MAX_LOG = 4096;
const stringify = JSON.stringify;
const parseJson = JSON.parse;
const hasOwn = Object.hasOwn;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

export default {
  async fetch(_request, env) {
    const gateway = env.GATEWAY;
    let logs = "";
    let logBytes = 0;

    function log(...values) {
      if (logBytes >= MAX_LOG) return;
      const line = values
        .map((value) =>
          typeof value === "string"
            ? value
            : (() => {
                try {
                  return stringify(value);
                } catch {
                  return String(value);
                }
              })(),
        )
        .join(" ");
      const bytes = encoder.encode(line + "\n");
      let count = Math.min(bytes.length, MAX_LOG - logBytes);
      // Keep a whole UTF-8 prefix so truncated logs never emit U+FFFD.
      while (count < bytes.length && count > 0 && (bytes[count] & 0xc0) === 0x80) {
        count--;
      }
      logs += decoder.decode(bytes.subarray(0, count));
      logBytes += count;
    }
    for (const name of ["log", "info", "warn", "error", "debug"]) {
      console[name] = log;
    }

    async function call(op, args) {
      const res = await gateway.fetch("http://gateway/call", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: stringify({ op, args }),
      });
      const text = await res.text();
      const reply = parseJson(text);
      if (reply && reply.error) {
        const err = new Error(reply.error.message ?? reply.error.code);
        err.code = reply.error.code;
        throw err;
      }
      return reply?.ok;
    }

    function failure(err, fallback) {
      return {
        done: false,
        error: {
          code: typeof err?.code === "string" ? err.code : fallback,
          message: String(err?.message ?? err).slice(0, 2000),
        },
        logs,
      };
    }

    let sdkFactory;
    let userProgram;
    try {
      sdkFactory = (await import("./sdk.js")).default;
      userProgram = (await import("./user.js")).default;
      if (typeof userProgram !== "function") {
        throw new Error("no default function");
      }
    } catch (err) {
      return new Response(stringify(failure(err, "compile_error")), {
        headers: { "content-type": "application/json" },
      });
    }

    let frame;
    try {
      let context = sdkFactory(call);
      // Accept either SDK factory spelling; both public names use the same
      // object, broker and program budget. Matrix is the canonical name.
      if (hasOwn(context, "matrix")) {
        context = { ...context, cowboy: context.matrix };
      } else if (hasOwn(context, "cowboy")) {
        context = { ...context, matrix: context.cowboy };
      }
      const value = await userProgram(context);
      try {
        stringify(value);
        frame = { done: true, value: value === undefined ? null : value, logs };
      } catch (err) {
        frame = failure(err, "result_not_json");
      }
    } catch (err) {
      frame = failure(err, "program_error");
    }

    return new Response(stringify(frame), {
      headers: { "content-type": "application/json" },
    });
  },
};
"#;

/// Configuration for Cowboy's contained CodeAct engine.
#[derive(Debug, Clone)]
pub struct BlitzConfig {
    pub workerd: PathBuf,
    pub esbuild: PathBuf,
    pub bwrap: PathBuf,
    pub supervisor: PathBuf,
    pub run_root: PathBuf,
    pub memory_bytes: u64,
}

impl BlitzConfig {
    /// Default per-run memory limit (512 MiB) matching `cowboy-codeact-runtime`.
    #[must_use]
    pub const fn default_memory_bytes() -> u64 {
        DEFAULT_MEMORY_BYTES
    }
}

/// Pool of warm `cowboy-sandbox-supervisor` instances running under `blitz.slice`.
pub struct BlitzPool {
    config: BlitzConfig,
    workerd_closure: ToolClosure,
    esbuild_closure: ToolClosure,
    ca: Option<PathBuf>,
    seccomp_baseline: u32,
    workers: Mutex<Vec<SupervisorClient>>,
    max_workers: usize,
}

struct RunDir(PathBuf);

impl RunDir {
    fn create(root: &Path) -> Result<Self, String> {
        let mut bytes = [0u8; 8];
        rand::thread_rng().fill(&mut bytes);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let dir = root.join(format!("cb-{hex}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("run_dir: {e}"))?;
        for sub in ["code", "sock"] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(dir.join(sub))
                .map_err(|e| format!("run_subdir: {e}"))?;
        }
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn random_hex(bytes_len: usize) -> String {
    let mut bytes = vec![0u8; bytes_len];
    rand::thread_rng().fill(&mut bytes[..]);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn effective_uid() -> Result<u32, String> {
    let status = std::fs::read_to_string("/proc/self/status")
        .map_err(|e| format!("read /proc/self/status: {e}"))?;
    status
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix("Uid:")?;
            rest.split_whitespace().nth(1)?.parse::<u32>().ok()
        })
        .ok_or_else(|| "effective uid unavailable".to_owned())
}

fn validate_private_dir(path: &Path, euid: u32) -> Result<std::fs::Metadata, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("run_root metadata: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("run_root: must not be a symlink".into());
    }
    if !meta.is_dir() {
        return Err("run_root: not a directory".into());
    }
    if meta.uid() != euid {
        return Err("run_root: not owned by current user".into());
    }
    if meta.mode() & 0o077 != 0 {
        return Err("run_root: permissions must be 0700 (no group/other access)".into());
    }
    Ok(meta)
}

/// Validate or atomically create a private (`0700`, owned by effective UID,
/// non-symlink) run root directory with headroom for Unix domain socket paths.
pub fn ensure_private_run_root(path: &Path) -> Result<PathBuf, String> {
    let euid = effective_uid()?;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(_) => validate_private_dir(path, euid)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::DirBuilder::new().mode(0o700).create(path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(format!("run_root create: {err}")),
            }
            validate_private_dir(path, euid)?
        }
        Err(e) => return Err(format!("run_root metadata: {e}")),
    };
    let canon = std::fs::canonicalize(path).map_err(|e| format!("run_root canonicalize: {e}"))?;
    let canon_meta =
        std::fs::symlink_metadata(&canon).map_err(|e| format!("run_root canonical meta: {e}"))?;
    if canon_meta.dev() != meta.dev() || canon_meta.ino() != meta.ino() {
        return Err("run_root: changed during validation".into());
    }
    // <run_root>/cb-<16 hex>/sock/b must stay under 108-byte sun_path limit.
    if canon.as_os_str().len() + 28 > 100 {
        return Err("run_root: path too long for Unix sockets".into());
    }
    Ok(canon)
}

/// Resolve a private run root for Blitz: prefers `XDG_RUNTIME_DIR/cowboy-blitz`,
/// then `/run/user/<euid>/cowboy-blitz`, otherwise atomically creates a random
/// `0700` directory under `/tmp` (never a predictable PID path).
pub fn default_run_root() -> Result<PathBuf, String> {
    let euid = effective_uid()?;
    let mut bases = Vec::with_capacity(2);
    if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        bases.push(PathBuf::from(xdg));
    }
    bases.push(PathBuf::from(format!("/run/user/{euid}")));
    for base in bases {
        if validate_private_dir(&base, euid).is_ok() {
            let candidate = base.join("cowboy-blitz");
            if candidate.as_os_str().len() + 28 <= 100 {
                return ensure_private_run_root(&candidate);
            }
        }
    }
    for _ in 0..16 {
        let candidate = PathBuf::from(format!("/tmp/cb-{}", random_hex(8)));
        match std::fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => return ensure_private_run_root(&candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("default run_root create: {e}")),
        }
    }
    Err("default run_root: exhausted random directory attempts".into())
}

fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    std::io::Write::write_all(&mut file, content.as_bytes())
}

fn capnp_config(nonce: &str) -> String {
    format!(
        r#"using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (
  services = [
    (name = "runner", worker = (
      modules = [(name = "runner.js", esModule = embed "runner.js")],
      compatibilityDate = "2026-10-01",
      globalOutbound = "none",
      bindings = [
        (name = "PROGRAM", service = "program"),
        (name = "NONCE", text = "{nonce}"),
      ],
    )),
    (name = "program", worker = (
      modules = [
        (name = "program_entry.js", esModule = embed "program_entry.js"),
        (name = "sdk.js", esModule = embed "sdk.js"),
        (name = "user.js", esModule = embed "user.js"),
      ],
      compatibilityDate = "2026-10-01",
      globalOutbound = "none",
      bindings = [(name = "GATEWAY", service = "gateway")],
    )),
    (name = "gateway", worker = (
      modules = [(name = "gateway.js", esModule = embed "gateway.js")],
      compatibilityDate = "2026-10-01",
      globalOutbound = "none",
      bindings = [
        (name = "BROKER", service = "broker"),
        (name = "NONCE", text = "{nonce}"),
      ],
    )),
    (name = "broker", external = (address = "unix:/sock/broker.sock", http = ())),
    (name = "none", network = (allow = [])),
  ],
);
"#
    )
}

fn extract_terminal_frame(stdout: &[u8], nonce: &str) -> Option<Value> {
    let prefix = format!("COWBOY_BLITZ_TERMINAL {nonce} ");
    let text = std::str::from_utf8(stdout).ok()?;
    let mut found: Option<Value> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            if found.is_some() {
                return None;
            }
            found = serde_json::from_str::<Value>(rest).ok();
            found.as_ref()?;
        }
    }
    found
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn host_address() -> Result<Option<IpAddr>, ()> {
    for (bind, target) in [
        (
            "0.0.0.0:0",
            SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 80)),
        ),
        (
            "[::]:0",
            SocketAddr::from((Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 1), 80)),
        ),
    ] {
        let sock = match UdpSocket::bind(bind) {
            Ok(s) => s,
            Err(e) if matches!(e.raw_os_error(), Some(97 | 99)) => continue,
            Err(_) => return Err(()),
        };
        match sock.connect(target) {
            Ok(()) => {
                let ip = sock.local_addr().map_err(|_| ())?.ip();
                if !ip.is_loopback() && !ip.is_unspecified() {
                    return Ok(Some(ip));
                }
            }
            Err(e) if matches!(e.raw_os_error(), Some(101 | 113)) => continue,
            Err(_) => return Err(()),
        }
    }
    Ok(None)
}

fn seccomp_probe(
    sup: &mut SupervisorClient,
    esbuild: &Path,
    esbuild_closure: &ToolClosure,
    baseline: u32,
    memory_bytes: u64,
) -> bool {
    let deadline = monotonic_ns().saturating_add(10_000_000_000);
    let v = sup.run_stage(
        esbuild_closure,
        &[],
        &[
            esbuild.display().to_string(),
            "--bundle".into(),
            "--format=esm".into(),
            "--log-level=error".into(),
            "--loader:=text".into(),
        ],
        b"export { default } from '/proc/self/status';\n",
        memory_bytes,
        deadline,
        false,
        None,
    );
    if v["verdict"] != "completed" {
        return false;
    }
    let Some(b64) = v["output_b64"].as_str() else {
        return false;
    };
    let raw = decode_base64(b64);
    let text = String::from_utf8_lossy(&raw);
    let decoded = text.replace("\\n", "\n").replace("\\t", "\t");
    seccomp_filter_count(&decoded).is_some_and(|n| n > baseline)
}

fn egress_probe(
    sup: &mut SupervisorClient,
    workerd: &Path,
    workerd_closure: &ToolClosure,
    ca: Option<&Path>,
    run_root: &Path,
    memory_bytes: u64,
) -> Result<(), String> {
    let ip = host_address().map_err(|()| "egress_probe: host_address failed".to_owned())?;
    let local = TcpListener::bind("127.0.0.1:0")
        .or_else(|_| TcpListener::bind("[::1]:0"))
        .map_err(|e| format!("egress_probe: local bind failed: {e}"))?;
    let public = match ip {
        Some(ip) => Some(
            TcpListener::bind((ip, 0))
                .map_err(|e| format!("egress_probe: public bind failed: {e}"))?,
        ),
        None => None,
    };
    let la = local
        .local_addr()
        .map_err(|e| format!("egress_probe: local addr: {e}"))?;
    local
        .set_nonblocking(true)
        .map_err(|e| format!("egress_probe: nonblocking: {e}"))?;
    let pa = if let Some(ref pub_listener) = public {
        let addr = pub_listener
            .local_addr()
            .map_err(|e| format!("egress_probe: public addr: {e}"))?;
        TcpStream::connect_timeout(&addr, Duration::from_secs(1))
            .map_err(|e| format!("egress_probe: positive control connect: {e}"))?;
        pub_listener
            .accept()
            .map_err(|e| format!("egress_probe: positive control accept: {e}"))?;
        pub_listener
            .set_nonblocking(true)
            .map_err(|e| format!("egress_probe: public nonblocking: {e}"))?;
        Some(addr)
    } else {
        None
    };

    let url = |a: SocketAddr| match a {
        SocketAddr::V4(v) => format!("http://{}:{}/", v.ip(), v.port()),
        SocketAddr::V6(v) => format!("http://[{}]:{}/", v.ip(), v.port()),
    };
    let targets: Vec<String> = pa.into_iter().chain([la]).map(url).collect();
    let run_dir = RunDir::create(run_root)?;
    let code_dir = run_dir.path().join("code");
    let sock_path = run_dir.path().join("sock/b");
    // Create an unused socket file so the capnp broker service path exists.
    let _unused_sock = std::os::unix::net::UnixListener::bind(&sock_path)
        .map_err(|e| format!("egress_probe: sock bind: {e}"))?;
    let nonce = random_hex(16);
    let user_js = format!(
        "export default async function () {{\n  const out = [];\n  for (const u of {}) {{\n    try {{ await fetch(u); out.push('reached'); }} catch {{ out.push('blocked'); }}\n  }}\n  return out;\n}}\n",
        json!(targets)
    );
    let sdk_js = "export default function () { return {}; }\n";
    write_private(&code_dir.join("config.capnp"), &capnp_config(&nonce))
        .map_err(|e| format!("egress_probe: capnp: {e}"))?;
    write_private(&code_dir.join("runner.js"), RUNNER_JS)
        .map_err(|e| format!("egress_probe: runner: {e}"))?;
    write_private(&code_dir.join("gateway.js"), GATEWAY_JS)
        .map_err(|e| format!("egress_probe: gateway: {e}"))?;
    write_private(&code_dir.join("program_entry.js"), PROGRAM_ENTRY_JS)
        .map_err(|e| format!("egress_probe: entry: {e}"))?;
    write_private(&code_dir.join("sdk.js"), sdk_js)
        .map_err(|e| format!("egress_probe: sdk: {e}"))?;
    write_private(&code_dir.join("user.js"), &user_js)
        .map_err(|e| format!("egress_probe: user: {e}"))?;

    let mut binds: Vec<(PathBuf, &str)> = vec![(code_dir, RUN_FILES), (sock_path, BROKER_SOCKET)];
    if let Some(ca_path) = ca {
        binds.push((ca_path.to_path_buf(), CA_BUNDLE));
    }
    let deadline = monotonic_ns().saturating_add(10_000_000_000);
    let v = sup.run_stage(
        workerd_closure,
        &binds,
        &[
            workerd.display().to_string(),
            "test".into(),
            "/run/blitz/config.capnp".into(),
        ],
        b"",
        memory_bytes,
        deadline,
        false,
        None,
    );
    // Neither listener may have received any connection.
    for listener in std::iter::once(&local).chain(public.iter()) {
        match listener.accept() {
            Ok(_) => return Err("egress_probe: sandbox reached host listener".into()),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(format!("egress_probe: listener check failed: {e}")),
        }
    }
    if v["verdict"] != "completed" {
        return Err(format!("egress_probe: verdict {}", v["verdict"]));
    }
    let stdout = decode_base64(v["output_b64"].as_str().unwrap_or(""));
    let frame = extract_terminal_frame(&stdout, &nonce)
        .ok_or_else(|| "egress_probe: missing terminal frame".to_owned())?;
    let want: Vec<Value> = targets.iter().map(|_| json!("blocked")).collect();
    if frame["done"] != true || frame["value"] != Value::Array(want) {
        return Err(format!("egress_probe: unexpected result {frame}"));
    }
    Ok(())
}

fn spawn_and_probe_supervisor(
    cfg: &BlitzConfig,
    esbuild_closure: &ToolClosure,
    seccomp_baseline: u32,
) -> Result<SupervisorClient, String> {
    let mut sup = SupervisorClient::start(
        &cfg.supervisor,
        &cfg.bwrap,
        &cfg.run_root,
        &[cfg.workerd.as_path(), cfg.esbuild.as_path()],
    )?;
    if !seccomp_probe(
        &mut sup,
        &cfg.esbuild,
        esbuild_closure,
        seccomp_baseline,
        cfg.memory_bytes,
    ) {
        return Err("seccomp probe failed".into());
    }
    Ok(sup)
}

fn write_stage_files(
    code_dir: &Path,
    nonce: &str,
    sdk_module: &str,
    compiled_js: String,
) -> std::io::Result<()> {
    let writes = [
        ("config.capnp", capnp_config(nonce)),
        ("runner.js", RUNNER_JS.to_owned()),
        ("gateway.js", GATEWAY_JS.to_owned()),
        ("program_entry.js", PROGRAM_ENTRY_JS.to_owned()),
        ("sdk.js", sdk_module.to_owned()),
        ("user.js", compiled_js),
    ];
    for (name, content) in writes {
        write_private(&code_dir.join(name), &content)?;
    }
    Ok(())
}

fn finalize_workerd_verdict<H: Host>(
    verdict: &Value,
    nonce: &str,
    budget_exceeded: bool,
    accept_failed: bool,
    host: &H,
) -> Value {
    if budget_exceeded {
        return error("budget_exceeded");
    }
    if verdict["verdict"] == "deadline" {
        return error("timeout");
    }
    if verdict["verdict"] == "output_too_large" {
        return error("result_too_large");
    }
    if verdict["verdict"] != "completed" {
        return if accept_failed {
            error("runtime_unavailable")
        } else {
            error("sandbox_failed")
        };
    }
    let stdout = decode_base64(verdict["output_b64"].as_str().unwrap_or(""));
    let Some(frame) = extract_terminal_frame(&stdout, nonce) else {
        return if accept_failed {
            error("runtime_unavailable")
        } else {
            error("sandbox_failed")
        };
    };
    let done = frame["done"].as_bool().unwrap_or(false);
    if accept_failed && !done {
        return error("runtime_unavailable");
    }
    host.finish(done, frame)
}

impl BlitzPool {
    /// Validate tool closures, spawn the initial `cowboy-sandbox-supervisor`, and verify
    /// seccomp-BPF and denied-egress containment before accepting any program.
    pub fn start(mut config: BlitzConfig, max_workers: usize) -> Result<Self, String> {
        config.workerd = std::fs::canonicalize(&config.workerd)
            .map_err(|e| format!("workerd unavailable: {e}"))?;
        config.esbuild = std::fs::canonicalize(&config.esbuild)
            .map_err(|e| format!("esbuild unavailable: {e}"))?;
        config.bwrap =
            std::fs::canonicalize(&config.bwrap).map_err(|e| format!("bwrap unavailable: {e}"))?;
        config.supervisor = std::fs::canonicalize(&config.supervisor)
            .map_err(|e| format!("supervisor unavailable: {e}"))?;
        if config.memory_bytes == 0 {
            config.memory_bytes = DEFAULT_MEMORY_BYTES;
        }
        config.run_root = ensure_private_run_root(&config.run_root)?;

        let workerd_closure = resolve_tool_closure(&config.workerd)
            .ok_or_else(|| "workerd closure unavailable".to_owned())?;
        let esbuild_closure = resolve_tool_closure(&config.esbuild)
            .ok_or_else(|| "esbuild closure unavailable".to_owned())?;
        let ca = std::fs::canonicalize(CA_BUNDLE).ok();

        let seccomp_baseline = std::fs::read_to_string("/proc/thread-self/status")
            .ok()
            .and_then(|s| seccomp_filter_count(&s))
            .ok_or_else(|| "seccomp baseline unavailable".to_owned())?;

        let mut first = spawn_and_probe_supervisor(&config, &esbuild_closure, seccomp_baseline)?;
        egress_probe(
            &mut first,
            &config.workerd,
            &workerd_closure,
            ca.as_deref(),
            &config.run_root,
            config.memory_bytes,
        )?;

        Ok(Self {
            config,
            workerd_closure,
            esbuild_closure,
            ca,
            seccomp_baseline,
            workers: Mutex::new(vec![first]),
            max_workers: max_workers.max(1),
        })
    }

    async fn acquire_supervisor(&self) -> Result<SupervisorClient, String> {
        {
            let mut guard = self.workers.lock().await;
            while let Some(sup) = guard.pop() {
                if sup.healthy() {
                    return Ok(sup);
                }
            }
        }
        let cfg = self.config.clone();
        let esbuild_closure = self.esbuild_closure.clone();
        let baseline = self.seccomp_baseline;
        tokio::task::spawn_blocking(move || {
            spawn_and_probe_supervisor(&cfg, &esbuild_closure, baseline)
        })
        .await
        .map_err(|e| format!("supervisor join: {e}"))?
    }

    async fn release_supervisor(&self, sup: SupervisorClient) {
        if !sup.healthy() {
            return;
        }
        let mut guard = self.workers.lock().await;
        if guard.len() < self.max_workers {
            guard.push(sup);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn compile_stage<H: Host>(
        &self,
        mut sup: SupervisorClient,
        source: &str,
        typescript: bool,
        deadline_ns: u64,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
        host: &H,
    ) -> Result<(SupervisorClient, String), Value> {
        let esbuild_closure = self.esbuild_closure.clone();
        let esbuild_bin = self.config.esbuild.display().to_string();
        let loader = if typescript {
            "--loader=ts"
        } else {
            "--loader=js"
        };
        let src_bytes = source.as_bytes().to_vec();
        let mem = self.config.memory_bytes;
        let cancel_c = Arc::clone(cancel_flag);
        let compile_handle = tokio::task::spawn_blocking(move || {
            let v = sup.run_stage(
                &esbuild_closure,
                &[],
                &[
                    esbuild_bin,
                    loader.to_owned(),
                    "--format=esm".to_owned(),
                    "--log-level=error".to_owned(),
                ],
                &src_bytes,
                mem,
                deadline_ns,
                true,
                Some(&cancel_c),
            );
            (sup, v)
        });
        let compile_res =
            match tokio::time::timeout_at(deadline + HARD_TIMEOUT_GRACE, compile_handle).await {
                Ok(res) => res,
                Err(_) => {
                    cancel_flag.store(true, Ordering::SeqCst);
                    return Err(error("timeout"));
                }
            };
        let Ok((sup, compile_v)) = compile_res else {
            return Err(error("runtime_unavailable"));
        };
        if compile_v["verdict"] == "deadline" {
            self.release_supervisor(sup).await;
            return Err(error("timeout"));
        }
        if compile_v["verdict"] != "completed" {
            let diag = decode_base64(compile_v["diagnostic_b64"].as_str().unwrap_or(""));
            let msg = String::from_utf8_lossy(&diag);
            let msg = msg.trim();
            let message = if msg.is_empty() {
                "compile failed; check JavaScript/TypeScript syntax and the SDK program format"
                    .to_owned()
            } else {
                msg.chars().take(2000).collect()
            };
            self.release_supervisor(sup).await;
            if compile_v["verdict"] == "failed" {
                return Err(host.finish(
                    false,
                    json!({"done": false, "error": {"code": "compile_error", "message": message}, "logs": ""}),
                ));
            }
            return Err(error("runtime_unavailable"));
        }
        let compiled_bytes = decode_base64(compile_v["output_b64"].as_str().unwrap_or(""));
        if compiled_bytes.len() > MAX_COMPILED_BYTES {
            self.release_supervisor(sup).await;
            return Err(host.finish(
                false,
                json!({"done": false, "error": {"code": "compile_error", "message": "Compiled program exceeded 256 KiB; split it into smaller cowboy_read programs"}, "logs": ""}),
            ));
        }
        match String::from_utf8(compiled_bytes) {
            Ok(compiled_js) => Ok((sup, compiled_js)),
            Err(_) => {
                self.release_supervisor(sup).await;
                Err(error("sandbox_failed"))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_workerd_stage<H: Host>(
        &self,
        mut sup: SupervisorClient,
        compiled_js: String,
        sdk_module: &str,
        deadline_ns: u64,
        deadline: Instant,
        cancel_flag: &Arc<AtomicBool>,
        host: &H,
    ) -> Value {
        let Ok(run_dir) = RunDir::create(&self.config.run_root) else {
            self.release_supervisor(sup).await;
            return error("runtime_unavailable");
        };
        let code_dir = run_dir.path().join("code");
        let sock_path = run_dir.path().join("sock/b");
        let nonce = random_hex(16);

        if write_stage_files(&code_dir, &nonce, sdk_module, compiled_js).is_err() {
            self.release_supervisor(sup).await;
            return error("runtime_unavailable");
        }
        let Ok(listener) = UnixListener::bind(&sock_path) else {
            self.release_supervisor(sup).await;
            return error("runtime_unavailable");
        };
        if std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600)).is_err() {
            self.release_supervisor(sup).await;
            return error("runtime_unavailable");
        }

        let workerd_closure = self.workerd_closure.clone();
        let workerd_bin = self.config.workerd.display().to_string();
        let ca = self.ca.clone();
        let mem = self.config.memory_bytes;
        let cancel_w = Arc::clone(cancel_flag);
        let code_bind = code_dir.clone();
        let sock_bind = sock_path.clone();

        let mut stage_handle = tokio::task::spawn_blocking(move || {
            let mut binds: Vec<(PathBuf, &str)> =
                vec![(code_bind, RUN_FILES), (sock_bind, BROKER_SOCKET)];
            if let Some(ref ca_path) = ca {
                binds.push((ca_path.clone(), CA_BUNDLE));
            }
            let v = sup.run_stage(
                &workerd_closure,
                &binds,
                &[
                    workerd_bin,
                    "test".to_owned(),
                    "/run/blitz/config.capnp".to_owned(),
                ],
                b"",
                mem,
                deadline_ns,
                false,
                Some(&cancel_w),
            );
            (sup, v)
        });

        let budget = ReplyBudget::new(MAX_BROKER_BYTES);
        let shutting_down = AtomicBool::new(false);
        let budget_exceeded = AtomicBool::new(false);
        let calls = AtomicUsize::new(0);
        let mut accept_failed = false;

        use futures::StreamExt as _;
        use futures::stream::FuturesUnordered;
        let mut active_calls = FuturesUnordered::new();
        let hard_deadline = deadline + HARD_TIMEOUT_GRACE;
        let hard_timeout = tokio::time::sleep_until(hard_deadline);
        tokio::pin!(hard_timeout);

        let stage_res = loop {
            tokio::select! {
                res = &mut stage_handle => break Some(res),
                () = &mut hard_timeout => {
                    cancel_flag.store(true, Ordering::SeqCst);
                    stage_handle.abort();
                    break None;
                }
                Some(()) = active_calls.next(), if !active_calls.is_empty() => {}
                accept = listener.accept(), if !accept_failed && active_calls.len() < MAX_CONCURRENT_CALLS => {
                    match accept {
                        Ok((stream, _)) => {
                            active_calls.push(handle_broker_connection(
                                stream,
                                &nonce,
                                &budget,
                                &shutting_down,
                                &budget_exceeded,
                                &calls,
                                cancel_flag,
                                deadline,
                                host,
                            ));
                        }
                        Err(_) => {
                            accept_failed = true;
                            shutting_down.store(true, Ordering::Release);
                            budget.close();
                            cancel_flag.store(true, Ordering::SeqCst);
                        }
                    }
                }
            }
        };

        shutting_down.store(true, Ordering::Release);
        budget.close();
        if stage_res.is_some() {
            let _ = tokio::time::timeout_at(hard_deadline, async {
                while active_calls.next().await.is_some() {}
            })
            .await;
        } else {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                while active_calls.next().await.is_some() {}
            })
            .await;
        }
        drop(listener);
        drop(run_dir);

        let Some(stage_res) = stage_res else {
            return error("timeout");
        };
        let Ok((sup, verdict)) = stage_res else {
            return error("runtime_unavailable");
        };
        self.release_supervisor(sup).await;
        finalize_workerd_verdict(
            &verdict,
            &nonce,
            budget_exceeded.load(Ordering::Acquire),
            accept_failed,
            host,
        )
    }

    /// Compile and run one JS/TS program inside `cowboy-sandbox-supervisor` + `workerd`,
    /// preserving Cowboy's async [`Host`] broker, [`ReplyBudget`], parallel
    /// calls, and two-phase `authorize_before_relay` / `commit_after_relay`.
    pub async fn execute<H: Host>(
        &self,
        source: &str,
        typescript: bool,
        timeout_ms: u64,
        sdk_module: &str,
        host: &H,
    ) -> Value {
        if timeout_ms == 0 {
            return error("timeout");
        }
        let timeout_dur = Duration::from_millis(timeout_ms);
        let deadline_ns = monotonic_ns()
            .saturating_add(u64::try_from(timeout_dur.as_nanos()).unwrap_or(u64::MAX));
        let deadline = Instant::now() + timeout_dur;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let _cancel_guard = CancelOnDrop(Arc::clone(&cancel_flag));

        let sup =
            match tokio::time::timeout_at(deadline + HARD_TIMEOUT_GRACE, self.acquire_supervisor())
                .await
            {
                Ok(Ok(sup)) => sup,
                Ok(Err(_)) => return error("runtime_unavailable"),
                Err(_) => return error("timeout"),
            };
        let (sup, compiled_js) = match self
            .compile_stage(
                sup,
                source,
                typescript,
                deadline_ns,
                deadline,
                &cancel_flag,
                host,
            )
            .await
        {
            Ok(pair) => pair,
            Err(err_val) => return err_val,
        };
        self.run_workerd_stage(
            sup,
            compiled_js,
            sdk_module,
            deadline_ns,
            deadline,
            &cancel_flag,
            host,
        )
        .await
    }
}

fn try_charge_or_mark_exceeded(
    budget: &ReplyBudget,
    bytes: usize,
    shutting_down: &AtomicBool,
    budget_exceeded: &AtomicBool,
    cancel_flag: &AtomicBool,
) -> bool {
    if shutting_down.load(Ordering::Acquire) || budget.is_closed() {
        return false;
    }
    if budget.charge(bytes) {
        return true;
    }
    // Only record budget_exceeded for genuine byte exhaustion, never when the
    // broker intentionally closed the budget at stage shutdown or accept error.
    if !shutting_down.load(Ordering::Acquire) && !budget.is_closed() {
        budget_exceeded.store(true, Ordering::Release);
        budget.close();
        cancel_flag.store(true, Ordering::SeqCst);
    }
    false
}

#[allow(clippy::too_many_arguments)]
async fn handle_broker_connection<H: Host>(
    mut stream: tokio::net::UnixStream,
    nonce: &str,
    budget: &ReplyBudget,
    shutting_down: &AtomicBool,
    budget_exceeded: &AtomicBool,
    calls: &AtomicUsize,
    cancel_flag: &AtomicBool,
    deadline: Instant,
    host: &H,
) {
    let Ok(Some(body)) = tokio::time::timeout_at(
        deadline,
        read_http_post_body(&mut stream, nonce, MAX_REPLY_BYTES),
    )
    .await
    else {
        let _ = write_http_problem(&mut stream, 400, "protocol", None).await;
        return;
    };
    if !try_charge_or_mark_exceeded(
        budget,
        body.len() + 1,
        shutting_down,
        budget_exceeded,
        cancel_flag,
    ) {
        if budget_exceeded.load(Ordering::Acquire) {
            let _ = write_http_problem(&mut stream, 200, "budget_exceeded", None).await;
        }
        return;
    }
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        let _ = write_http_problem(&mut stream, 200, "protocol", None).await;
        return;
    };
    let Some(op) = req.get("op").and_then(Value::as_str) else {
        let _ = write_http_problem(&mut stream, 200, "protocol", None).await;
        return;
    };
    let args = req.get("args").cloned().unwrap_or(Value::Null);
    let operations = if op == "query.batch" {
        if !unique::names(&body, &req) {
            let _ = write_http_problem(&mut stream, 200, "invalid_query", Some(op)).await;
            return;
        }
        args["queries"]
            .as_array()
            .map_or(1, |batch| batch.len().max(1))
    } else {
        1
    };
    if calls
        .fetch_add(operations, Ordering::AcqRel)
        .saturating_add(operations)
        > MAX_CALLS
    {
        let _ = write_http_problem(&mut stream, 200, "call_limit", Some(op)).await;
        return;
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    let call_budget = CallBudget::new(budget);
    let echo = args.to_string();
    let reply = match tokio::time::timeout(
        remaining,
        host.call_with_budget(op, args.clone(), remaining, &call_budget),
    )
    .await
    {
        Ok(Ok(value)) => json!({"ok": value}),
        Ok(Err(code)) => json!({"error": host.call_error(op, &echo, code)}),
        Err(_) => json!({"error": problem("timeout", Some(op))}),
    };
    let reserved = call_budget.take_reserved();

    let mut bytes = serde_json::to_vec(&reply).unwrap_or_default();
    let oversized = bytes.len() > MAX_REPLY_BYTES;
    if oversized {
        bytes = serde_json::to_vec(&json!({"error": problem("reply_too_large", Some(op))}))
            .unwrap_or_default();
    }

    let mut held = reserved;
    let mut authorized_ok = false;
    if !oversized && reply.get("ok").is_some() {
        let needed = bytes.len() + 1;
        if needed > held {
            if !try_charge_or_mark_exceeded(
                budget,
                needed - held,
                shutting_down,
                budget_exceeded,
                cancel_flag,
            ) {
                return;
            }
            held = needed;
        }
        match host.authorize_before_relay(op, &args, &reply).await {
            Ok(()) => {
                authorized_ok = true;
            }
            Err(code) => {
                let err = json!({"error": host.call_error(op, &echo, code)});
                bytes = serde_json::to_vec(&err).unwrap_or_default();
            }
        }
    }
    let final_len = bytes.len() + 1;
    if final_len <= held {
        budget.refund(held - final_len);
    } else if !try_charge_or_mark_exceeded(
        budget,
        final_len - held,
        shutting_down,
        budget_exceeded,
        cancel_flag,
    ) {
        return;
    }

    if write_http_json(&mut stream, 200, &bytes).await.is_err() {
        return;
    }
    if authorized_ok {
        host.commit_after_relay(op, &args, &reply).await;
    }
}

async fn read_http_post_body(
    stream: &mut tokio::net::UnixStream,
    expected_nonce: &str,
    max_body: usize,
) -> Option<Vec<u8>> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = (&mut reader)
        .take(4096)
        .read_line(&mut request_line)
        .await
        .ok()?;
    if n == 0 || !request_line.starts_with("POST /call HTTP/1.") {
        return None;
    }
    let mut content_len: Option<usize> = None;
    let mut got_nonce: Option<String> = None;
    let mut header_count = 0usize;
    loop {
        let mut line = String::new();
        let n = (&mut reader).take(4096).read_line(&mut line).await.ok()?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > 64 {
            return None;
        }
        if let Some((name, val)) = line.split_once(':') {
            let name = name.trim();
            let val = val.trim();
            if name.eq_ignore_ascii_case("content-length") {
                content_len = val.parse::<usize>().ok();
            } else if name.eq_ignore_ascii_case("x-blitz-nonce") {
                got_nonce = Some(val.to_owned());
            }
        }
    }
    let nonce_ok = got_nonce
        .as_deref()
        .is_some_and(|n| constant_time_eq(n.as_bytes(), expected_nonce.as_bytes()));
    if !nonce_ok {
        return None;
    }
    let len = content_len?;
    if len > max_body {
        return None;
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).await.ok()?;
    Some(body)
}

async fn write_http_json(
    stream: &mut tokio::net::UnixStream,
    status: u16,
    body: &[u8],
) -> std::io::Result<()> {
    let reason = if status == 200 { "OK" } else { "Bad Request" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn write_http_problem(
    stream: &mut tokio::net::UnixStream,
    status: u16,
    code: &str,
    op: Option<&str>,
) -> std::io::Result<()> {
    let body = json!({"error":problem(code, op)}).to_string();
    write_http_json(stream, status, body.as_bytes()).await
}

#[cfg(test)]
mod broker_tests;

mod unique;
