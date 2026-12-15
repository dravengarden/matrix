//! Optional, non-authoritative diagnostics. Only a pinned executable may opt in.
use super::{Profile, digest, schema};
use serde_json::{Value, json};
use std::{collections::BTreeMap, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::Mutex,
};

const URI_TS: &str = "file:///project/program.ts";
const URI_JS: &str = "file:///project/program.js";
struct Checker {
    child: Child,
    output: BufReader<ChildStdout>,
    _root: tempfile::TempDir,
    version: u64,
    cache: BTreeMap<String, Value>,
    profile: String,
}
impl Checker {
    async fn start(tsgo: &str, strict: bool, profile: String, operator: Profile) -> Option<Self> {
        let dir = tempfile::tempdir().ok()?;
        let config = json!({"compilerOptions":{"noLib":true,"noResolve":true,"types":[],"plugins":[],"allowJs":true,"checkJs":true,"useUnknownInCatchVariables":false,"strictNullChecks":strict,"noImplicitAny":false,"noUncheckedIndexedAccess":false,"noUnusedLocals":false,"noUnusedParameters":false,"target":"esnext","module":"esnext"},"files":["core.d.ts","program.js","program.ts"]});
        for (name, text) in [
            ("core.d.ts", schema::declarations(operator)),
            ("tsconfig.json", config.to_string()),
            ("program.js", String::new()),
            ("program.ts", String::new()),
        ] {
            tokio::fs::write(dir.path().join(name), text).await.ok()?;
        }
        let bwrap = option_env!("MATRIX_AGENT_SANDBOX_BWRAP")
            .or(option_env!("COWBOY_AGENT_SANDBOX_BWRAP"))
            .unwrap_or("bwrap");
        let mut child = Command::new(bwrap)
            .env_clear()
            .env("GOMAXPROCS", "2")
            .args([
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--ro-bind",
                tsgo,
                "/tsgo",
                "--symlink",
                "/tsgo",
                "/proc/self/exe",
                "--ro-bind",
            ])
            .arg(dir.path())
            .args([
                "/project",
                "--chdir",
                "/project",
                "--remount-ro",
                "/",
                "/tsgo",
                "--lsp",
                "--stdio",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let output = BufReader::new(child.stdout.take()?);
        let mut c = Self {
            child,
            output,
            _root: dir,
            version: 1,
            cache: BTreeMap::new(),
            profile,
        };
        c.request("initialize",json!({"processId":null,"rootUri":"file:///project","capabilities":{"textDocument":{"diagnostic":{}}}})).await?;
        c.send("initialized", json!({}), None).await?;
        c.send(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":URI_JS,"version":1,"languageId":"javascript","text":""}}),
            None,
        )
        .await?;
        c.send(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":URI_TS,"version":1,"languageId":"typescript","text":""}}),
            None,
        )
        .await?;
        Some(c)
    }
    async fn send(&mut self, method: &str, params: Value, id: Option<u64>) -> Option<()> {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if let Some(id) = id {
            msg["id"] = json!(id)
        }
        let body = msg.to_string();
        let data = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.child
            .stdin
            .as_mut()?
            .write_all(data.as_bytes())
            .await
            .ok()
    }
    async fn request(&mut self, method: &str, params: Value) -> Option<Value> {
        tokio::time::timeout(Duration::from_secs(2), self.exchange(method, params))
            .await
            .ok()
            .flatten()
    }
    async fn exchange(&mut self, method: &str, params: Value) -> Option<Value> {
        self.send(method, params, Some(self.version)).await?;
        loop {
            let mut len = None;
            loop {
                let mut line = String::new();
                if self.output.read_line(&mut line).await.ok()? == 0 {
                    return None;
                }
                if line == "\r\n" {
                    break;
                }
                if let Some(s) = line.strip_prefix("Content-Length:") {
                    len = s.trim().parse::<usize>().ok()
                }
            }
            let mut bytes = vec![0; len.filter(|n| *n <= 1_048_576)?];
            self.output.read_exact(&mut bytes).await.ok()?;
            let mut msg: Value = serde_json::from_slice(&bytes).ok()?;
            if msg.get("method").is_some() && msg.get("id").is_some() {
                let result = match msg["method"].as_str()? {
                    "client/registerCapability" | "workspace/diagnostic/refresh" => Value::Null,
                    "workspace/configuration" => {
                        json!(vec![Value::Null; msg["params"]["items"].as_array()?.len()])
                    }
                    _ => return None,
                };
                let body = json!({"jsonrpc":"2.0","id":msg["id"],"result":result}).to_string();
                self.child
                    .stdin
                    .as_mut()?
                    .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
                    .await
                    .ok()?;
                continue;
            }
            if msg["id"] == self.version && msg.get("method").is_none() {
                return msg.get_mut("result").map(Value::take);
            }
        }
    }
    async fn change(&mut self, uri: &str, text: &str) -> Option<()> {
        self.version += 1;
        self.send("textDocument/didChange",json!({"textDocument":{"uri":uri,"version":self.version},"contentChanges":[{"text":text}]}),None).await
    }
    async fn check(&mut self, code: &str, typescript: bool) -> Option<Value> {
        let key = digest(&json!([self.profile, typescript, code]));
        if let Some(v) = self.cache.get(&key) {
            return Some(v.clone());
        }
        let uri = if typescript { URI_TS } else { URI_JS };
        let name = if typescript {
            "program_ts"
        } else {
            "program_js"
        };
        self.change(uri, &format!("async function {name}(){{\n{code}\n}}"))
            .await?;
        let reply = self
            .request(
                "textDocument/diagnostic",
                json!({"textDocument":{"uri":uri}}),
            )
            .await?;
        self.change(uri, "").await?;
        let errors: Vec<_> = reply["items"]
            .as_array()?
            .iter()
            .filter_map(|d| diagnostic(code, d))
            .take(3)
            .collect();
        let v = json!(errors);
        if self.cache.len() >= 128 {
            self.cache.clear()
        }
        self.cache.insert(key, v.clone());
        Some(v)
    }
}
fn diagnostic(code: &str, d: &Value) -> Option<Value> {
    let start = &d["range"]["start"];
    let line = start["line"].as_u64()?.checked_sub(1)?;
    let text = code.lines().nth(line as usize)?;
    let n = d["code"].as_u64()?;
    let col = start["character"].as_u64()?;
    let prefix =
        String::from_utf16(&text.encode_utf16().take(col as usize).collect::<Vec<_>>()).ok()?;
    let argument = prefix
        .rsplit_once("matrix.")
        .is_some_and(|(_, s)| s.contains('(') && !s.contains(')'));
    let message = d["message"].as_str()?.lines().next()?;
    if !(matches!(n, 1000..=1999 | 2339 | 2551 | 2353 | 2561)
        || n == 2304
            && message.split(char::from(39)).nth(1).is_some_and(|name| {
                !matches!(
                    name,
                    "Date"
                        | "Error"
                        | "Symbol"
                        | "console"
                        | "BigInt"
                        | "RegExp"
                        | "Intl"
                        | "URL"
                        | "Number"
                        | "Boolean"
                        | "TextEncoder"
                        | "TextDecoder"
                        | "undefined"
                        | "NaN"
                        | "Infinity"
                        | "parseInt"
                        | "parseFloat"
                        | "isNaN"
                        | "isFinite"
                        | "globalThis"
                        | "crypto"
                        | "structuredClone"
                        | "encodeURIComponent"
                        | "decodeURIComponent"
                )
            })
        || argument && matches!(n, 2345 | 2322 | 2554 | 2820))
    {
        return None;
    }
    Some(
        json!({"code":n,"line":line+1,"column":col+1,"message":message.chars().take(180).collect::<String>()}),
    )
}
static WARM: Mutex<Option<Checker>> = Mutex::const_new(None);
pub(crate) async fn prepare(
    code: &str,
    typescript: bool,
    host: &impl super::super::Host,
    remaining: u64,
) -> (Profile, Option<Value>) {
    let winner = cowboy::portolan::cards::RELEASE.winner;
    let deadline = winner.map_or(150, |w| w.deadline_ms.clamp(75, 300));
    let mut scope = Profile::OFF;
    let check = async {
        scope = host.query_profile().await;
        let settings = winner.filter(|w| w.checker)?;
        let tsgo = option_env!("MATRIX_TSGO")?;
        if scope == Profile::OFF
            || (!code.contains("matrix.") && !code.contains("cowboy."))
            || code.contains("import")
            || code.contains("///")
        {
            return None;
        }
        checked(
            tsgo,
            code,
            typescript,
            settings.strict_null_checks,
            deadline,
            scope,
        )
        .await
    };
    let diag = tokio::time::timeout(Duration::from_millis(remaining.min(deadline)), check)
        .await
        .ok()
        .flatten();
    (scope, diag)
}
async fn checked(
    tsgo: &str,
    code: &str,
    typescript: bool,
    strict: bool,
    deadline_ms: u64,
    operator: Profile,
) -> Option<Value> {
    let check = async {
        let profile = digest(&json!([tsgo, strict, schema::declarations(operator)]));
        let mut slot = WARM.lock().await;
        // Taking ownership means cancellation drops the child. A late
        // response can never be mistaken for the next program's result.
        let mut checker = match slot.take() {
            Some(c) if c.profile == profile => c,
            _ => Checker::start(tsgo, strict, profile, operator).await?,
        };
        let errors = checker.check(code, typescript).await?;
        *slot = Some(checker);
        if errors.as_array()?.is_empty() {
            return None;
        }
        Some(json!({"schema":1,"state":"error","error":{"code":"type_error","diagnostics":errors}}))
    };
    tokio::time::timeout(Duration::from_millis(deadline_ms.clamp(75, 300)), check)
        .await
        .ok()
        .flatten()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn program(q: &Value, curried: bool) -> String {
        if curried {
            let mut opts = q.clone();
            let fields = opts.as_object_mut().unwrap();
            for (root, op) in [("from", "find"), ("kind", "diff"), ("describe", "describe")] {
                if let Some(name) = fields.remove(root) {
                    let name = name.as_str().unwrap();
                    if super::super::kind(name).is_ok() {
                        return format!("return await matrix.{name}.{op}({opts})");
                    }
                }
            }
            if let Some((name, _)) = q["ref"]
                .as_str()
                .or_else(|| q["ref"][0].as_str())
                .and_then(|r| r.split_once(':'))
            {
                return format!("return await matrix.{name}.get({q})");
            }
        }
        format!("return await matrix.query({q})")
    }

    #[tokio::test]
    async fn valid_program_corpus() {
        let Ok(tsgo) = std::env::var("TEST_TSGO") else {
            return;
        };
        let tasks: Vec<Value> = serde_json::from_str(include_str!("tasks-v1.json")).unwrap();
        let mut cells = 0;
        for strict in [false, true] {
            let mut checker = Checker::start(&tsgo, strict, String::new(), Profile::ALL)
                .await
                .unwrap();
            for valid in [
                "return await matrix.describe()",
                "return await matrix.describe('agent', {pointer:'/facts/runtime'})",
                "return await matrix.describe({kind:'agent',pointer:'/facts/runtime'})",
                "return (await matrix.agent.find({take:1})).take",
                "return (await matrix.query({from:'agent',take:1})).take",
                "return (await matrix.agent.find({explain:true})).cost.bytes",
                "return (await matrix.query({from:'agent',explain:true})).cost.nodes",
                "return (await matrix.agent.get({ref:'agent:a',explain:true})).index",
                "return (await matrix.session.get({ref:'s',facet:'stream',select:['position']})).data",
                "return (await matrix.query({ref:'session:a',facet:'stream',take:2})).take",
                "const page = await matrix.session.get({ref:'s',facet:'stream'}); return [page.take,page.next]",
                "return (await matrix.query({ref:'session:a',facet:'stream'})).data.map(x=>x.position)",
                "return (await matrix.agent.get({ref:['a','b']})).map(x=>x.error ?? x.facts.runtime)",
                "return (await matrix.agent.get({ref:'agent:a',expand:{account:{select:['name'],take:1}}})).expand?.account?.[0]?.name",
                "return (await matrix.agent.find({source:'main'})).main?.pushRev",
                "return (await matrix.agent.find({take:1})).refine.state",
                "return (await matrix.query({ref:'agent:a',ifRev:'r'})).unchanged",
                "return (await matrix.session.get({ref:'s',facet:'stream'})).error",
                "return (await matrix.agent.get('a')).error",
            ] {
                assert_eq!(
                    checker.check(valid, true).await.unwrap(),
                    json!([]),
                    "{valid}"
                );
                assert_eq!(
                    checker.check(valid, false).await.unwrap(),
                    json!([]),
                    "js {valid}"
                );
            }
            if !strict {
                assert_eq!(
                    checker
                        .check(
                            "const out = {}; try { await cowboy.machines.read(42); } catch (e) { out.argument = [e.code, e.message]; } return out;",
                            false
                        )
                        .await
                        .unwrap(),
                    json!([])
                );
                for non_strict_valid in [
                    "return (await matrix.agent.get({ref:'agent:a',expand:{account:{select:['name'],take:1}}})).expand.account[0].name",
                    "return (await matrix.agent.find({source:'main'})).main.pushRev",
                    "const refs = ['agent:b', 'agent:a']; return (await matrix.agent.get({ref:refs})).map(x=>x.ref)",
                ] {
                    assert_eq!(
                        checker.check(non_strict_valid, false).await.unwrap(),
                        json!([]),
                        "{non_strict_valid}"
                    );
                }
                for typo in [
                    "return (await matrix.agent.get({ref:'agent:a',select:['facts.runtime']})).facts.rntime",
                    "return await matrix.agent.get({ref:'agent:a',select:['facts.rntime']})",
                    "return await matrix.agent.find({where:{'facts.runtime':'codex'}})",
                    "return (await matrix.agent.find({})).itmes",
                    "return await matrix.agent.get({ref:'agent:a',expand:{accounts:{select:['name'],take:1}}})",
                    "return await matrix.agent.get({ref:'agent:a',expand:{account:{select:['name'],take:2}}})",
                ] {
                    for ts in [false, true] {
                        assert!(
                            !checker
                                .check(typo, ts)
                                .await
                                .unwrap()
                                .as_array()
                                .unwrap()
                                .is_empty(),
                            "expected diagnostic for typo (ts={ts}): {typo}"
                        );
                    }
                }
            }
            for task in &tasks {
                let q = &task["q"];
                let result = super::super::tests::evaluate(q.clone(), "fixture")
                    .unwrap_or_else(super::super::problem);
                for curried in [false, true] {
                    let code = program(q, curried);
                    let diagnostics = checker.check(&code, false).await.unwrap();
                    for enabled in [false, true] {
                        cells += 1;
                        if enabled && result.get("error").is_none() {
                            assert_eq!(diagnostics, json!([]), "{code} strict={strict}");
                        }
                    }
                }
            }
        }
        assert_eq!(cells, 320);
        eprintln!("{cells} fixture cells, zero false blocks on valid programs");
        assert!(
            checked(
                "/missing/tsgo",
                "return matrix.query({})",
                false,
                false,
                150,
                Profile::ALL
            )
            .await
            .is_none()
        );
    }

    #[tokio::test]
    async fn hawk_tsgo() {
        let Ok(tsgo) = std::env::var("TEST_TSGO") else {
            return;
        };
        let t = std::time::Instant::now();
        let mut c = Checker::start(&tsgo, false, String::new(), Profile::ALL)
            .await
            .expect("initialize");
        let sample = "const items = [await matrix.query({ref:'agent:a'})]; return items.map(x=>x.facts.rntime)";
        let v = c.check(sample, false).await.expect("diagnostic");
        assert!(!v.as_array().unwrap().is_empty(), "{v}");
        assert!(matches!(v[0]["code"].as_u64(), Some(2339 | 2551)), "{v}");
        let cold = t.elapsed();
        let mut warm = vec![];
        for i in 0..100 {
            let t = std::time::Instant::now();
            let v = c.check(&format!("{sample} // {i}"), false).await.unwrap();
            assert!(!v.as_array().unwrap().is_empty());
            warm.push(t.elapsed());
        }
        warm.sort();
        assert_eq!(
            c.check(&sample.replace("rntime", "runtime"), false)
                .await
                .unwrap(),
            json!([])
        );
        let shared = std::sync::Arc::new(Mutex::new(c));
        let mut tasks = tokio::task::JoinSet::new();
        for i in 0..32 {
            let shared = shared.clone();
            tasks.spawn(async move {
                let t = std::time::Instant::now();
                let diagnostics = shared
                    .lock()
                    .await
                    .check(&format!("{sample} // concurrent {i}"), false)
                    .await
                    .unwrap();
                assert!(!diagnostics.as_array().unwrap().is_empty());
                t.elapsed()
            });
        }
        let mut parallel = tasks.join_all().await;
        parallel.sort();
        eprintln!(
            "32 simultaneous requests p50 {:?} p95 {:?}",
            parallel[15], parallel[30]
        );
        let mut c = std::sync::Arc::into_inner(shared).unwrap().into_inner();
        for _ in 0..3 {
            c.child.kill().await.unwrap();
            assert!(c.check("matrix.query({})", false).await.is_none());
            c = Checker::start(&tsgo, false, String::new(), Profile::ALL)
                .await
                .unwrap();
            assert_eq!(c.check(sample, false).await.unwrap(), v);
        }
        eprintln!(
            "cold {cold:?} p50 {:?} p95 {:?} restarts 3/3",
            warm[49], warm[94]
        );
    }
}
