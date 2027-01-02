#![allow(clippy::disallowed_methods)]
use actor_contract::{EffectClass, Proposal};
use anyhow::Result;
use pack_host::{Catalog, Directory, Limits, Rejected, Runtime, Sample};
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};

fn input(id: &str) -> Vec<u8> {
    json!({"now_ms":1,"input_id":id,"state":"21","input":{"tag":"message","payload":"hello"}})
        .to_string()
        .into_bytes()
}

fn samples() -> [Sample; 1] {
    [Sample {
        input: input("probe"),
        answer: br#"{"state":"42","log":[],"messages":[],"timers":[],"effects":[]}"#.to_vec(),
    }]
}

struct Pack {
    source: String,
    modules: BTreeMap<String, Vec<u8>>,
}

struct Harness {
    catalog: Catalog,
    limits: Limits,
}

impl Harness {
    async fn start(limits: Limits, pack: Pack) -> Result<Self> {
        let host = Self {
            catalog: Catalog::default(),
            limits,
        };
        host.install(pack, &samples()).await?;
        Ok(host)
    }

    async fn install(&self, pack: Pack, replay: &[Sample]) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manifest = json!({"id":"test","version":"1","contract_version":"1","actors":["demo"],
            "settings_schema":"{}","requested_rights":["publish","message:other"]});
        std::fs::write(dir.path().join("manifest.json"), manifest.to_string())?;
        std::fs::write(dir.path().join("index.js"), pack.source)?;
        for (name, bytes) in pack.modules {
            std::fs::write(dir.path().join(format!("{name}.wasm")), bytes)?;
        }
        let directory = Directory::read(dir.path())?;
        let approved = directory.digest().to_owned();
        let current = self.catalog.pin("test").ok().map(|p| p.digest().to_owned());
        let runtime = Runtime::pinned()
            .await?
            .with_rights(BTreeMap::from([(
                "publish".into(),
                EffectClass::NeverRepeat,
            )]))
            .with_targets(["other".to_owned()].into());
        self.catalog
            .install(
                directory,
                &approved,
                current.as_deref(),
                runtime,
                self.limits,
                replay,
            )
            .await
    }

    async fn turn(&self, input: &[u8]) -> Result<Proposal> {
        self.catalog.pin("test")?.turn("demo", input).await
    }

    async fn restart(&self) -> Result<()> {
        self.catalog.pin("test")?.restart().await
    }
}

fn pack(code: &str) -> Pack {
    let source = format!(
        r#"
        export function turn(input, modules) {{
            let state = "42";
            if (input.input_id !== "probe") {{ {code} }}
            return {{state,log:[],messages:[],timers:[],effects:[]}};
        }}"#
    );
    Pack {
        source,
        modules: BTreeMap::new(),
    }
}

async fn start(code: &str) -> Result<Harness> {
    Harness::start(Limits::default(), pack(code)).await
}

#[tokio::test]
async fn rust_wasm_by_digest() -> Result<()> {
    let digest = "7a2429f4d8fc09f5e83fd8acf990f8cea76cdc427c321824595bc05b32d5cde1";
    let wasm = Pack {
        source: format!(
            r#"
            export function turn(input, modules) {{
                const module = modules.get("{digest}");
                if (!module) return null;
                const twice = new WebAssembly.Instance(module).exports["twice"];
                if (typeof twice !== "function") return null;
                return {{state:String(twice(Number(input.state))),log:[],messages:[],timers:[],effects:[]}};
            }}"#
        ),
        modules: BTreeMap::from([(digest.to_owned(), include_bytes!("tiny.wasm").to_vec())]),
    };
    let host = Harness::start(Limits::default(), wasm).await?;
    let live = String::from_utf8(input("live"))?.replace("21", "23");
    assert_eq!(host.turn(live.as_bytes()).await?.state, "46");
    let mut bad = pack("");
    bad.modules
        .insert("0".repeat(64), include_bytes!("tiny.wasm").to_vec());
    assert!(
        host.install(bad, &samples())
            .await
            .unwrap_err()
            .to_string()
            .contains("digest")
    );
    Ok(())
}

#[tokio::test]
async fn switch_and_return_between_inputs() -> Result<()> {
    let host = start("state='old'").await?;
    assert_eq!(host.turn(&input("first")).await?.state, "old");
    host.install(pack("state='new'"), &samples()).await?;
    assert_eq!(host.turn(&input("second")).await?.state, "new");
    host.install(pack("state='old'"), &samples()).await?;
    assert_eq!(host.turn(&input("third")).await?.state, "old");
    Ok(())
}

#[tokio::test]
async fn failed_preflight_preserves_active_plugin() -> Result<()> {
    let host = start("state='old'").await?;
    host.install(pack("state='new'"), &samples()).await?;
    let mut bad = pack("");
    bad.source
        .push_str("export function health(){return false}");
    assert!(
        host.install(bad, &samples())
            .await
            .unwrap_err()
            .to_string()
            .contains("unhealthy")
    );
    let mut changed = samples();
    changed[0].answer[10] = b'9';
    assert!(
        host.install(pack(""), &changed)
            .await
            .unwrap_err()
            .to_string()
            .contains("mismatch")
    );
    assert!(host.install(pack(""), &[]).await.is_err());
    assert_eq!(host.turn(&input("first")).await?.state, "new");
    host.install(pack("state='old'"), &samples()).await?;
    assert_eq!(host.turn(&input("second")).await?.state, "old");
    Ok(())
}

#[tokio::test]
async fn unknown_effect_is_kept() -> Result<()> {
    let host = start("return {state, log:[],messages:[],timers:[],effects:[{effect_id:'id',kind:'other',class:'lookup',payload:'kept'}]}").await?;
    let err = host.turn(&input("live")).await.unwrap_err();
    let rejected = err.downcast_ref::<Rejected>().unwrap();
    assert!(rejected.to_string().contains("Proposal.effects[0].kind"));
    assert!(String::from_utf8_lossy(&rejected.answer).contains("kept"));
    Ok(())
}

#[tokio::test]
async fn limits_and_explicit_recovery() -> Result<()> {
    let limits = Limits {
        deadline: Duration::from_millis(700),
        bytes: 256,
        memory_mb: 64,
    };
    let host = Harness::start(
        limits,
        pack(
            "
        if(input.input_id==='slow') while(true) {}
        if(input.input_id==='big') state='a'.repeat(257)
    ",
        ),
    )
    .await?;
    assert!(
        host.turn(&vec![0; (1 << 20) + 1])
            .await
            .unwrap_err()
            .to_string()
            .contains("oversized Pack input")
    );
    assert!(
        host.turn(&input("big"))
            .await
            .unwrap_err()
            .to_string()
            .contains("oversized isolate")
    );
    host.restart().await?;
    assert!(
        tokio::time::timeout(Duration::from_secs(2), host.turn(&input("slow")))
            .await
            .expect("turn deadline was not enforced")
            .unwrap_err()
            .to_string()
            .contains("timeout")
    );
    assert_eq!(host.turn(&input("next")).await?.state, "42");
    Ok(())
}

#[tokio::test]
async fn candidate_cannot_change_granted_class() -> Result<()> {
    let good = "return {state, log:[],messages:[],timers:[],effects:[{effect_id:'id',kind:'publish',class:'never_repeat',payload:'ok'}]}";
    let host = Harness::start(Limits::default(), pack(good)).await?;
    assert_eq!(host.turn(&input("before")).await?.effects.len(), 1);
    let bad = good.replace("never_repeat", "repeatable");
    let sample = Sample { input: input("live"), answer: br#"{"state":"42","log":[],"messages":[],"timers":[],"effects":[{"effect_id":"id","kind":"publish","class":"repeatable","payload":"ok"}]}"#.to_vec() };
    assert!(
        host.install(pack(&bad), &[sample])
            .await
            .unwrap_err()
            .to_string()
            .contains("no grant")
    );
    assert_eq!(
        host.turn(&input("after")).await?.effects[0].class,
        EffectClass::NeverRepeat
    );
    Ok(())
}

#[tokio::test]
async fn nested_bounds_checked_on_live_answers() -> Result<()> {
    let host = start(r#"
        if(input.input_id==="count") return {state,log:Array(129).fill(""),messages:[],timers:[],effects:[]};
        const timer = {tag:"timer", timer_id:"bad id", payload:""};
        return {state,log:[],messages:[],timers:[{due_ms:0,timer}],effects:[]};
    "#).await?;
    for (id, field) in [("count", "Proposal.log"), ("token", "Timer.timer_id")] {
        let err = host.turn(&input(id)).await.unwrap_err();
        assert!(
            err.downcast_ref::<Rejected>()
                .unwrap()
                .to_string()
                .contains(field),
            "{err}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn invalid_input_never_reaches_pack() -> Result<()> {
    let host = start("").await?;
    let bytes=br#"{"now_ms":9007199254740992,"input_id":"x","state":"","input":{"tag":"message","payload":"a"}}"#;
    assert!(
        host.turn(bytes)
            .await
            .unwrap_err()
            .to_string()
            .contains("ActorInput.now_ms")
    );
    assert!(
        host.turn(&input("bad id"))
            .await
            .unwrap_err()
            .to_string()
            .contains("ActorInput.input_id")
    );
    assert_eq!(host.turn(&input("valid")).await?.state, "42");
    Ok(())
}

#[tokio::test]
async fn cancelled_evaluation_leaves_an_isolate_available() -> Result<()> {
    let host = start("if(input.input_id==='cancel') while(true){}").await?;
    assert!(
        tokio::time::timeout(Duration::from_millis(80), host.turn(&input("cancel")))
            .await
            .is_err()
    );
    assert_eq!(host.turn(&input("another")).await?.state, "42");
    assert_eq!(host.turn(&input("probe")).await?.state, "42");
    Ok(())
}

#[tokio::test]
async fn replay_checks_the_answer_even_before_comparison() -> Result<()> {
    let host = start("state='current'").await?;
    let candidate = Pack {
        source: "export function turn(){return {state:'bad',log:[],messages:[],timers:[],effects:[],extra:true}}".into(),
        modules: BTreeMap::new(),
    };
    let err = host.install(candidate, &samples()).await.unwrap_err();
    let rejected = err.downcast_ref::<Rejected>().unwrap();
    assert!(rejected.to_string().contains("extra"));
    assert_eq!(host.turn(&input("live")).await?.state, "current");
    Ok(())
}

#[tokio::test]
async fn a_pack_cannot_report_an_attempt_result() -> Result<()> {
    let host = start(r#"
        const input = {tag:"effect_result",attempt_id:"a1",outcome:{tag:"written"}};
        return {state:"delivered",log:[],messages:[{actor:"other",input_id:"i1",input}],timers:[],effects:[]};
    "#).await?;
    let err = host.turn(&input("live")).await.unwrap_err();
    let rejected = err.downcast_ref::<Rejected>().unwrap();
    assert!(String::from_utf8_lossy(&rejected.answer).contains("a1"));
    Ok(())
}

#[tokio::test]
async fn messages_need_specific_targets() -> Result<()> {
    let host = start(
        r#"
        const message = actor => ({actor,input_id:"i1",input:{tag:"message",payload:"hello"}});
        const messages = [message("other")];
        if (input.input_id==="mixed") messages.push(message("publish"));
        return {state,log:[],messages,timers:[],effects:[]};
    "#,
    )
    .await?;
    assert_eq!(host.turn(&input("allowed")).await?.messages.len(), 1);
    let err = host.turn(&input("mixed")).await.unwrap_err();
    assert!(err.to_string().contains("messages[1].actor"), "{err}");
    Ok(())
}

#[tokio::test]
async fn small_reply_budget_still_admits_stop() -> Result<()> {
    let host = Harness::start(
        Limits {
            bytes: 256,
            ..Limits::default()
        },
        pack(""),
    )
    .await?;
    let stop = json!({"now_ms":1,"input_id":"stop","state":"x".repeat(190),"input":{"tag":"message","payload":"stop"}});
    assert_eq!(host.turn(&serde_json::to_vec(&stop)?).await?.state, "42");
    Ok(())
}

#[tokio::test]
async fn escaped_state_leaves_room_for_the_next_input() -> Result<()> {
    let host = start(r#"
        if (input.input_id==="old") state="a".repeat(1048400);
        if (input.input_id==="over") state="a".repeat(106497);
        if (input.input_id==="edge") state=String.fromCharCode(1).repeat(106496);
        if (input.input_id==="out") {
            const input={tag:"message",payload:"a".repeat(65537)};
            return {state,log:[],messages:[{actor:"other",input_id:"m",input}],timers:[],effects:[]};
        }
        if (input.input_id==="stop") state="stopped";
        if (input.input.tag==="timer") state=String(input.state.length+input.input.payload.length);
    "#).await?;
    for (id, field) in [
        ("old", "Proposal.state"),
        ("over", "Proposal.state"),
        ("out", "Message.payload"),
    ] {
        let err = host.turn(&input(id)).await.unwrap_err();
        assert!(err.to_string().contains(field), "{err}");
    }
    let state = host.turn(&input("edge")).await?.state;
    assert_eq!(state, "\x01".repeat(106496));
    let timer = json!({"now_ms":9007199254740991_u64,"input_id":"x".repeat(256),"state":state,
        "input":{"tag":"timer","timer_id":"y".repeat(256),"payload":"\x01".repeat(65536)}});
    assert_eq!(
        host.turn(&serde_json::to_vec(&timer)?).await?.state,
        "172032"
    );
    let stop = json!({"now_ms":1,"input_id":"stop","state":state,"input":{"tag":"message","payload":"stop"}});
    assert_eq!(
        host.turn(&serde_json::to_vec(&stop)?).await?.state,
        "stopped"
    );
    Ok(())
}

#[test]
fn reject_long_text_before_acceptance() -> Result<()> {
    for size in [65536, 65537, 1048576] {
        let item = json!({"now_ms":1,"input_id":"prompt","state":"","input":{"tag":"message","payload":"x".repeat(size)}});
        let result = pack_host::check_input(&serde_json::to_vec(&item)?);
        match size {
            65536 => assert_eq!(result?, "prompt"),
            65537 => {
                let err = result.unwrap_err();
                assert!(err.to_string().contains("Message.payload"), "{err}");
            }
            _ => assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("oversized Pack input")
            ),
        }
    }
    Ok(())
}

#[tokio::test]
async fn outbound_fetch_is_denied() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let mut bundle = pack(&format!(
        r#"
        if (input.input_id==="try") {{
            fetch("http://{}/").then(()=>result="open",()=>result="denied");
        }}
        state=result;
    "#,
        listener.local_addr()?
    ));
    bundle.source.push_str("let result='pending';");
    let host = Harness::start(Limits::default(), bundle).await?;
    let attempt = async {
        let mut state = host.turn(&input("try")).await?.state;
        while state == "pending" {
            tokio::task::yield_now().await;
            state = host.turn(&input("check")).await?.state;
        }
        assert_eq!(state, "denied");
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        biased;
        _=listener.accept()=>anyhow::bail!("Pack reached loopback"),
        result=tokio::time::timeout(Duration::from_secs(2),attempt)=>result??,
    }
    Ok(())
}
