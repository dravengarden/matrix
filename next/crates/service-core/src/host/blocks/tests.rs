// All credentials and answers are synthetic. No socket, Machine or provider.
use super::*;
use crate::join::Shelf;
use account_vault::{Bundle, Contract, Vault};
use machine_wire::{MachineEvent, ProviderAccountId, translation::PortableTranslationRequest};
use portable::{Link, Place};
use serde_json::{Value, json};
use std::sync::Mutex as Lock;
use tokio::sync::oneshot;
use tower::ServiceExt;

const ID: &str = "00000000-0000-4000-8000-000000000001";
#[derive(Default)]
struct Fake {
    sent: Lock<Vec<(String, Value)>>,
    legacy: bool,
    answer: Lock<Option<(&'static str, bool)>>,
}
impl Link for Fake {
    fn places(&self, owner: &str, account: &ProviderAccountId) -> Result<Vec<Place>, &'static str> {
        assert_eq!(owner, "owner");
        assert_eq!(account.as_str(), ID);
        Ok(["first", "second"]
            .into_iter()
            .map(|machine| Place {
                connection: None,
                machine: machine.into(),
                enrolment: "enrolled".into(),
                plugin_id: "codex".into(),
                plugin_version: "3.6.113".into(),
                generation_digest: "signed".into(),
                protocol: 81,
                refresh_free: !self.legacy,
            })
            .collect())
    }
    fn enqueue(
        &self,
        p: &Place,
        id: &str,
        q: &PortableTranslationRequest,
    ) -> Result<oneshot::Receiver<MachineEvent>, &'static str> {
        assert_eq!(q.account_id.as_str(), ID);
        assert_eq!(q.auth_generation, 13);
        assert_eq!(q.collector_input()["token_refresh"], false);
        assert!(!serde_json::to_string(q).unwrap().contains("auth_json"));
        self.sent
            .lock()
            .unwrap()
            .push((p.machine.clone(), q.collector_input()));
        let (tx, rx) = oneshot::channel();
        let failure = self.answer.lock().unwrap().take();
        if let Some(("cut", _)) = failure {
            return Ok(rx);
        }
        let texts: BTreeMap<_, _> = q
            .blocks
            .iter()
            .filter(|b| b.en_markdown != "omitted")
            .map(|b| {
                (
                    &b.id,
                    if b.en_markdown == "bad" {
                        "错误 `added`"
                    } else {
                        "译文"
                    },
                )
            })
            .collect();
        let _ = tx.send(MachineEvent::PluginHostResponse {
            request_id: id.into(),
            accepted: failure.is_none(),
            started: failure.is_none_or(|f| f.1),
            busy: None,
            payload: Some(json!({"translations":texts,"tokens_used":7})),
            detail: failure.map(|f| f.0.into()),
        });
        Ok(rx)
    }
}

struct Lab {
    _root: tempfile::TempDir,
    shelf: Shelf,
    fake: Arc<Fake>,
    settings: Settings,
    router: Router,
}
impl Lab {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let shelf = Shelf::new()?;
        // The rollback check decodes every log entry. Register a source
        // without the synthetic actor messages of a purge fixture.
        shelf.db().write_with(|tx| {
            let reg = json!({"owner":{"Person":"owner"},"provider":"fixture",
                "digest":"digest","creation":"first","idle_restart":false});
            tx.execute(
                "INSERT INTO service_sessions VALUES('source',?)",
                [serde_json::to_vec(&reg)?],
            )?;
            Ok(())
        })?;
        let vault = Arc::new(Vault::open(root.path())?);
        let fake = Arc::new(Fake::default());
        let settings = Settings {
            owner: "owner".into(),
            account_id: ID.to_owned().try_into().unwrap(),
            label: "Example".into(),
            model_name: "gpt-6-luna".into(),
            daily_token_budget: 100,
            vault,
            link: fake.clone(),
        };
        let account = settings.vault.account(&settings.account_id)?;
        let contract = Contract {
            provider: "codex".into(),
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            portable_schema: "codex-auth-v1".into(),
            projection_schema: "codex-home-v1".into(),
            method: "chatgpt".into(),
            values: ["auth_json".into()].into(),
        };
        let bundle = Bundle {
            portable_schema: contract.portable_schema.clone(),
            method_id: contract.method.clone(),
            values: BTreeMap::from([("auth_json".into(), "e30=".into())]),
        };
        account.commit(&contract, &bundle, None, 12)?;
        account.delivered("codex", ("first", "enrolled"), 13)?;
        account.delivered("codex", ("second", "enrolled"), 13)?;
        let router = routes(Some(settings.clone()), shelf.db())?.unwrap();
        Ok(Self {
            _root: root,
            shelf,
            fake,
            settings,
            router,
        })
    }
    fn enable(&self) -> Result<()> {
        self.shelf.db().write_with(|tx| {
            let v = cache::view(tx, &self.settings, "owner")?;
            let q = ReaderWrite {
                dataset: v.dataset,
                expected_revision: 0,
                operation: "yes".into(),
                values: Reader {
                    enabled: true,
                    ..v.values
                },
            };
            for (recent, expected) in [(false, 428), (true, 200)] {
                let (code, _) =
                    cache::edit(tx, &self.settings, "owner", Some(q.clone()), None, recent)?;
                assert_eq!(code, expected);
            }
            Ok(())
        })
    }
    async fn post(&self, path: &str, who: &str, body: Value) -> (u16, Value) {
        let req = axum::http::Request::post(path)
            .header("content-type", "application/json")
            .extension(Caller::Person {
                subject: who.into(),
            })
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let r = self.router.clone().oneshot(req).await.unwrap();
        let status = r.status().as_u16();
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or_default())
    }
    async fn ask(&self, body: Value) -> Value {
        let (status, reply) = self.post("/v1/translation/blocks", "owner", body).await;
        assert_eq!(status, 200, "{reply}");
        reply
    }
    fn count(&self) -> usize {
        self.fake.sent.lock().unwrap().len()
    }
}
fn query(text: &str) -> Value {
    json!({"target_lang":"zh-CN","blocks":[{"id":"b1","sessions":["source"],"block_hash":digest(text),"en_markdown":text}]})
}

#[tokio::test]
async fn named_replica_only_and_verified_cache_without_credentials() -> Result<()> {
    let mut l = Lab::new()?;
    let q = query("Example");
    assert!(routes(None, l.shelf.db())?.is_none());
    assert_eq!(
        l.post("/v1/translation/blocks", "other", q.clone()).await.0,
        403
    );
    assert_eq!(l.ask(q.clone()).await["degraded_reason"], "disabled");
    assert_eq!(l.count(), 0);
    l.enable()?;
    let account = l.settings.vault.existing(&l.settings.account_id).unwrap();
    account.delivered("codex", ("first", "previous-enrolment"), 13)?;
    let ok = l.ask(q.clone()).await;
    assert_eq!(ok["results"][0]["translated_md"], "译文");
    assert_eq!(ok["provider_model"], "codex/gpt-6-luna:low");
    assert_eq!(l.fake.sent.lock().unwrap()[0].0, "second");
    assert_eq!(
        l.shelf.texts("SELECT provider_model FROM reader_cache")?,
        ["codex/gpt-6-luna:low"]
    );
    // Route and cache bytes of the subscription path on main, 444e09200a.
    assert_eq!(
        l.shelf.texts("SELECT route FROM reader_cache")?,
        ["sha256:54ba7360a6f32fc140d9b6bb2d784a256087fad065b896f1fe5f8e54e701fedb"]
    );
    assert_eq!(
        l.shelf.texts("SELECT key FROM reader_cache")?,
        ["sha256:7833d51e23da1f87ddff31ecda21885b1b3174af5b113e09acd637e673e01440"]
    );
    assert_eq!(account.status("codex").unwrap().generation, 13);
    account.sign_out("codex")?;
    l.router = routes(Some(l.settings.clone()), l.shelf.db())?.unwrap();
    assert_eq!(
        l.post("/v1/translation/cached", "owner", q.clone()).await.1,
        ok
    );
    assert_eq!(l.ask(q).await, ok);
    let refused = l.ask(query("another")).await;
    assert_eq!(refused["degraded_reason"], "sign_in_required");
    assert_eq!(refused["results"][0]["failure_code"], "sign_in_required");
    assert_eq!(
        refused["results"][0]["unverified_reason"],
        refused["degraded_message"]
    );
    assert!(
        refused["degraded_message"]
            .as_str()
            .unwrap()
            .contains("Example")
    );
    assert_eq!(l.count(), 1);
    Ok(())
}

#[tokio::test]
async fn only_a_known_non_start_can_move_and_only_a_person_can_repeat() -> Result<()> {
    let mut l = Lab::new()?;
    l.enable()?;
    *l.fake.answer.lock().unwrap() = Some(("account_busy", false));
    assert_eq!(
        l.ask(query("first")).await["results"][0]["status"],
        "verified"
    );
    assert_eq!(l.count(), 2);
    for (reason, text) in [("account_busy", "busy"), ("cut", "timeout")] {
        *l.fake.answer.lock().unwrap() = Some((reason, true));
        let before = l.count();
        let q = query(text);
        let r = l.ask(q.clone()).await;
        assert!(
            r["results"][0]["unverified_reason"]
                .as_str()
                .unwrap()
                .contains(if reason == "cut" { "time" } else { "busy" })
        );
        assert!(r["degraded_reason"].is_null());
        l.router = routes(Some(l.settings.clone()), l.shelf.db())?.unwrap();
        assert_eq!(l.ask(q).await["results"][0]["status"], "failed");
        assert_eq!(l.count(), before + 1);
    }
    let mut bad = query("bad");
    assert_eq!(
        l.ask(bad.clone()).await["results"][0]["status"],
        "unverified"
    );
    assert_eq!(
        l.post("/v1/translation/cached", "owner", bad.clone())
            .await
            .1["results"],
        json!([])
    );
    bad["retry"] = json!("tap");
    assert_eq!(
        l.post("/v1/translation/cached", "owner", bad.clone())
            .await
            .0,
        422
    );
    let before = l.count();
    l.ask(bad.clone()).await;
    l.ask(bad).await;
    assert_eq!(l.count(), before + 1);
    l.shelf.check_return()?;
    Ok(())
}

#[tokio::test]
async fn last_session_deletion_removes_cached_text_and_late_results() -> Result<()> {
    let l = Lab::new()?;
    l.enable()?;
    for name in ["one", "two"] {
        l.shelf.add(name, &json!([]), &json!([]))?
    }
    let mut q = query("shared");
    q["blocks"][0]["sessions"] = json!(["one", "two"]);
    assert_eq!(l.ask(q).await["results"][0]["status"], "verified");
    let cached = || {
        l.shelf
            .texts("SELECT text FROM reader_cache WHERE text IS NOT NULL")
    };
    l.shelf.erase(&["one"])?;
    assert_eq!(cached()?, ["译文"]);
    let mut late = query("late");
    late["blocks"][0]["sessions"] = json!(["two"]);
    let b: BlockInput = serde_json::from_value(late["blocks"][0].clone())?;
    let v = l.shelf.db().write_with(|tx| {
        let v = cache::view(tx, &l.settings, "owner")?;
        cache::reserve(tx, "owner", &v, std::slice::from_ref(&b), None)?;
        Ok(v)
    })?;
    l.shelf.erase(&["two"])?;
    l.shelf.db().write_with(|tx| {
        cache::finish(
            tx,
            "owner",
            &v,
            std::slice::from_ref(&b),
            &[item(&b, "迟到".into(), None)],
            day(),
            1,
        )
    })?;
    assert!(cached()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn bad_input_and_spent_account_budget_do_not_dispatch() -> Result<()> {
    let mut l = Lab::new()?;
    l.settings.daily_token_budget = 7;
    l.router = routes(Some(l.settings.clone()), l.shelf.db())?.unwrap();
    l.enable()?;
    let mut q = query("source");
    q["blocks"][0]["en_markdown"] = json!("mismatch");
    assert_eq!(l.post("/v1/translation/blocks", "owner", q).await.0, 422);
    let mut many = query("source");
    many["blocks"] = Value::Array(
        (0..65)
            .map(|i| {
                let mut b = query("source")["blocks"][0].clone();
                b["id"] = json!(format!("b{i}"));
                b
            })
            .collect(),
    );
    assert_eq!(l.post("/v1/translation/blocks", "owner", many).await.0, 422);
    assert_eq!(l.count(), 0);
    let done = l.ask(query("first")).await;
    assert_eq!(
        l.ask(query("second")).await["degraded_reason"],
        "daily_budget_exceeded"
    );
    assert_eq!(l.ask(query("first")).await, done);
    assert_eq!(l.count(), 1);
    Ok(())
}

#[tokio::test]
async fn no_default_account_or_collector_that_can_refresh() -> Result<()> {
    let mut l = Lab::new()?;
    l.enable()?;
    let fake = Arc::new(Fake {
        legacy: true,
        ..Default::default()
    });
    l.settings.link = fake.clone();
    l.router = routes(Some(l.settings.clone()), l.shelf.db())?.unwrap();
    assert_eq!(
        l.ask(query("legacy")).await["degraded_reason"],
        "machine_update_required"
    );
    assert!(fake.sent.lock().unwrap().is_empty());
    l.settings.account_id = "default".to_owned().try_into().unwrap();
    assert!(routes(Some(l.settings), l.shelf.db()).is_err());
    Ok(())
}

#[tokio::test]
async fn no_new_text_without_a_living_source() -> Result<()> {
    let l = Lab::new()?;
    l.enable()?;
    for sessions in [Value::Null, json!(["gone"])] {
        let mut q = query("orphan");
        if sessions.is_null() {
            q["blocks"][0].as_object_mut().unwrap().remove("sessions");
        } else {
            q["blocks"][0]["sessions"] = sessions;
        }
        assert_eq!(l.post("/v1/translation/blocks", "owner", q).await.0, 409);
    }
    assert!(l.shelf.texts("SELECT key FROM reader_cache")?.is_empty());
    assert!(l.shelf.texts("SELECT key FROM reader_sources")?.is_empty());
    assert_eq!(l.count(), 0);
    Ok(())
}

#[tokio::test]
async fn a_proven_non_start_releases_only_new_blocks() -> Result<()> {
    let l = Lab::new()?;
    l.enable()?;
    *l.fake.answer.lock().unwrap() = Some(("cut", true));
    let mut retry = query("uncertain");
    assert_eq!(l.ask(retry.clone()).await["results"][0]["status"], "failed");
    let account = l.settings.vault.existing(&l.settings.account_id).unwrap();
    for machine in ["first", "second"] {
        account.delivered("codex", (machine, "old"), 13)?;
    }
    let new = query("new");
    let mut second = new["blocks"][0].clone();
    second["id"] = json!("b2");
    retry["blocks"].as_array_mut().unwrap().push(second);
    retry["retry"] = json!("again");
    assert_eq!(l.ask(retry).await["results"][1]["status"], "failed");
    assert_eq!(l.count(), 1);
    assert_eq!(l.shelf.texts("SELECT key FROM reader_cache")?.len(), 1);
    assert_eq!(l.shelf.texts("SELECT key FROM reader_sources")?.len(), 1);
    account.delivered("codex", ("first", "enrolled"), 13)?;
    assert_eq!(
        l.ask(query("uncertain")).await["results"][0]["status"],
        "failed"
    );
    assert_eq!(l.ask(new).await["results"][0]["status"], "verified");
    assert_eq!(l.count(), 2);
    Ok(())
}

#[tokio::test]
async fn an_omitted_block_keeps_its_neighbour_and_counts_tokens() -> Result<()> {
    let mut l = Lab::new()?;
    l.settings.daily_token_budget = 7;
    l.router = routes(Some(l.settings.clone()), l.shelf.db())?.unwrap();
    l.enable()?;
    let mut q = query("good");
    let mut second = query("omitted")["blocks"][0].clone();
    second["id"] = json!("b2");
    q["blocks"].as_array_mut().unwrap().push(second);
    let reply = l.ask(q).await;
    assert_eq!(reply["results"][0]["translated_md"], "译文");
    assert_eq!(reply["results"][1]["status"], "failed");
    assert_eq!(reply["results"][1]["failure_code"], "upstream");
    assert_eq!(
        l.ask(query("good")).await["results"][0]["status"],
        "verified"
    );
    assert_eq!(
        l.ask(query("third")).await["degraded_reason"],
        "daily_budget_exceeded"
    );
    assert_eq!(l.count(), 1);
    Ok(())
}
