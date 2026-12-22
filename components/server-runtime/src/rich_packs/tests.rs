use super::{
    mutable_doc::{MutableDoc, MutableDocError},
    pack_bridge::{EvidenceQuery, EvidenceSource, MemberResult, PackOutput, Spawn},
    stream_broker::StreamBroker,
};
use crate::actor_ledger::{
    Authority, EffectClass, EffectIntent, HomeWriter, LedgerReads, Message, ObjectRef,
    RecoveryEvidence, Startup, Transition, TransitionPriority,
};
use crate::widgets::{DOCUMENT_BYTES, SCHEMA};
use anyhow::Result;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::time::Duration;
use tempfile::{TempDir, tempdir};

const AUTH: Authority<'static> = Authority {
    owner_scope: "session",
    device: "matrix.local-loopback",
    generation: 1,
};

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn home() -> Result<(TempDir, HomeWriter)> {
    let dir = tempdir()?;
    let writer = HomeWriter::open(
        dir.path(),
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    Ok((dir, writer))
}

fn commit(
    writer: &mut HomeWriter,
    base: i64,
    messages: &[Message<'_>],
    effects: &[EffectIntent<'_>],
    objects: &[ObjectRef],
) -> Result<i64> {
    let op = format!("op-{base}");
    Ok(writer
        .commit(&Transition {
            priority: TransitionPriority::Foreground,
            authority: AUTH,
            actor: "leader",
            home_epoch: writer.epoch()?,
            expected_revision: base,
            op_id: &op,
            request_digest: [0; 32],
            created_at_ms: now(),
            state: br#"{"state":{}}"#,
            messages,
            wakes: &[],
            effects,
            objects,
        })?
        .revision)
}

fn scalar(writer: &HomeWriter, sql: &str) -> Result<i64> {
    writer
        .checkpoints()
        .with_reader(|db| Ok(db.query_row(sql, [], |r| r.get(0))?))
}

#[test]
fn stream_bytes_never_reach_sqlite_and_finalize_seals() -> Result<()> {
    let (dir, mut writer) = home()?;
    commit(&mut writer, 0, &[], &[], &[])?;
    let cas = writer.cas().clone();
    let home = Mutex::new(writer);
    let mut broker = StreamBroker::bind(&home, 1, "audio", "turn", "leader", now() + 60_000, 6)?;
    let initial = broker.binding();
    let grant = broker.renew(&initial, now() + 120_000)?;
    assert!(broker.append(&initial, b"old").is_err());
    let frames = home.lock().checkpoints().status().total_frames;
    broker.append(&grant, b"abc")?;
    broker.append(&grant, b"def")?;
    assert!(broker.append(&grant, b"g").is_err());
    assert_eq!(broker.read(&grant)?, b"abcdef");
    assert_eq!(home.lock().checkpoints().status().total_frames, frames);
    assert_eq!(
        scalar(
            &home.lock(),
            "SELECT (SELECT count(*) FROM messages)+(SELECT count(*) FROM effects)+(SELECT count(*) FROM objects)+(SELECT count(*) FROM wakes)"
        )?,
        0
    );
    assert_eq!(scalar(&home.lock(), "SELECT count(*) FROM log")?, 1);
    let pin = broker.finalize_to_cas(&cas, &grant)?;
    assert!(broker.read(&grant).is_err());
    assert!(broker.append(&grant, b"x").is_err());
    assert!(broker.close(&grant).is_err());
    assert_eq!(pin.digest(), crate::digest::hex_sha256(b"abcdef"));
    assert_eq!(scalar(&home.lock(), "SELECT count(*) FROM objects")?, 0);
    let digest = pin.digest().to_owned();
    commit(&mut home.lock(), 1, &[], &[], &[pin])?;
    assert_eq!(scalar(&home.lock(), "SELECT count(*) FROM log_objects")?, 1);
    drop(home);
    assert_eq!(
        std::fs::read(dir.path().join("objects").join(&digest))?,
        b"abcdef"
    );
    assert_eq!(cas.read(&digest)?, b"abcdef");
    Ok(())
}

#[test]
fn expired_foreign_revoked_and_superseded_streams_are_fenced() -> Result<()> {
    let (_dir, mut writer) = home()?;
    commit(&mut writer, 0, &[], &[], &[])?;
    let cas = writer.cas().clone();
    let home = Mutex::new(writer);
    let mut old = StreamBroker::bind(&home, 1, "audio", "turn", "leader", now() + 1_000, 8)?;
    let first = old.binding();
    while now() < first.expires_at_ms {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(old.read(&first).is_err());
    assert!(old.append(&first, b"x").is_err());
    assert!(old.close(&first).is_err());
    assert!(old.renew(&first, now() + 1000).is_err());
    assert!(old.finalize_to_cas(&cas, &first).is_err());
    let mut next = StreamBroker::bind(&home, 1, "audio", "turn", "leader", now() + 60_000, 8)?;
    let live = next.binding();
    assert_eq!(live.generation, first.generation + 1);
    next.append(&live, b"fresh")?;
    assert!(!old.cleanup()?);
    assert!(!old.cleanup()?);
    assert!(old.read(&live).is_err());
    for invalid in [
        first,
        crate::actor_ledger::ResourceBinding {
            owner_actor: "other".into(),
            ..live.clone()
        },
        crate::actor_ledger::ResourceBinding {
            scope_ref: "other".into(),
            ..live.clone()
        },
        crate::actor_ledger::ResourceBinding {
            expires_at_ms: i64::MAX,
            ..live.clone()
        },
        crate::actor_ledger::ResourceBinding {
            home_epoch: 2,
            ..live.clone()
        },
    ] {
        assert!(next.append(&invalid, b"x").is_err());
        assert!(next.read(&invalid).is_err());
        assert!(next.close(&invalid).is_err());
        assert!(next.finalize_to_cas(&cas, &invalid).is_err());
    }
    assert_eq!(next.read(&live)?, b"fresh");
    assert!(home.lock().revoke(&live)?);
    assert!(next.append(&live, b"x").is_err());
    assert!(next.read(&live).is_err());
    assert!(next.close(&live).is_err());
    Ok(())
}

#[test]
fn swarm_messages_pins_and_holds_commit_atomically() -> Result<()> {
    let (_dir, mut writer) = home()?;
    let cas = writer.cas().clone();
    let mut members = [
        Spawn {
            member: "a",
            effect_id: "run-a",
            class: EffectClass::Idempotent,
            reserved_minor: 4,
            payload: b"first",
        },
        Spawn {
            member: "b",
            effect_id: "run-b",
            class: EffectClass::Unverifiable,
            reserved_minor: 7,
            payload: b"second",
        },
    ];
    let send = |writer: &mut HomeWriter, output: &PackOutput<'_>| {
        commit(
            writer,
            0,
            &output.messages(),
            &output.effects(),
            output.objects(),
        )
    };
    let over = PackOutput::fan_out(&cas, &members)?;
    assert!(send(&mut writer, &over).is_err());
    for table in ["objects", "effects", "budget", "messages", "log"] {
        assert_eq!(
            scalar(&writer, &format!("SELECT count(*) FROM {table}"))?,
            0
        );
    }
    members[1].reserved_minor = -1;
    assert!(PackOutput::fan_out(&cas, &members).is_err());
    members[1].reserved_minor = 6;
    let output = PackOutput::fan_out(&cas, &members)?;
    for (pin, member) in output.objects().iter().zip(&members) {
        assert_eq!(cas.read(pin.digest())?, member.payload);
    }
    assert_eq!(send(&mut writer, &output)?, 1);
    assert_eq!(scalar(&writer, "SELECT sum(reserved) FROM budget")?, 10);
    assert_eq!(scalar(&writer, "SELECT count(*) FROM messages")?, 2);
    for (member, message) in members.iter().zip(output.messages()) {
        let effect = writer.effect(AUTH, member.effect_id)?;
        assert_eq!(effect.class, member.class);
        assert_eq!(effect.payload, message.payload);
        assert_eq!(message.recipient, member.member);
        let payload: Value = serde_json::from_slice(message.payload)?;
        assert_eq!(payload["sha256"], crate::digest::hex_sha256(member.payload));
    }
    let results = PackOutput::aggregate(
        &cas,
        "leader",
        &[
            MemberResult {
                member: "a",
                payload: b"one",
            },
            MemberResult {
                member: "b",
                payload: b"two",
            },
        ],
    )?;
    assert!(results.effects().is_empty());
    let message: Value = serde_json::from_slice(results.messages()[0].payload)?;
    assert_eq!(message["members"]["b"], crate::digest::hex_sha256(b"two"));
    commit(&mut writer, 1, &results.messages(), &[], results.objects())?;
    assert_eq!(scalar(&writer, "SELECT count(*) FROM log_objects")?, 4);
    Ok(())
}

#[test]
fn evidence_is_bounded_discovered_and_pinned_before_k1() -> Result<()> {
    use EvidenceSource::*;
    let (_dir, mut writer) = home()?;
    assert!(EvidenceQuery::new(Evals, "", 1).is_err());
    assert!(EvidenceQuery::new(Vela, "scope", 101).is_err());
    assert!(EvidenceQuery::new(Evals, "one,two", 1).is_err());
    assert!(EvidenceQuery::new(Zion, "x();", 1).is_err());
    for (base, source) in [Evals, Vela, Zion].into_iter().enumerate() {
        let query = EvidenceQuery::new(source, "scope", 1)?;
        let (name, filter, path) = match source {
            Evals => ("evals.overview", "domain", "/domains"),
            Vela => ("diagnostics.observability_overview", "build", "/slo_rows"),
            Zion => ("diagnostics.logs", "session", "/items"),
        };
        let plan = serde_json::to_value(query.intents()?)?;
        assert_eq!(plan[0]["tool"], "matrix_status");
        assert_eq!(plan[1]["tool"], "matrix_read");
        assert_eq!(plan[2]["tool"], "matrix_read");
        assert!(crate::agent_api::control::find(name).is_some_and(|op| !op.write));
        assert_eq!(
            plan[1]["arguments"]["code"],
            format!("return matrix.control.describe({name:?});")
        );
        let code = plan[2]["arguments"]["code"].as_str().unwrap();
        assert!(code.starts_with(&format!(
            "const result = await matrix.control.read({name:?},"
        )));
        assert!(code.contains(r#""limit":1"#));
        assert!(code.contains(&format!(r#""{filter}":"scope""#)));
        assert!(code.contains(&format!(r#""path":"{path}""#)));
        assert!(query.snapshot(writer.cas(), b"[1,2]").is_err());
        assert!(query.snapshot(writer.cas(), &vec![b' '; 16385]).is_err());
        let pin = query.snapshot(writer.cas(), br#"[{"score":1}]"#)?;
        let follow =
            serde_json::to_value(EvidenceQuery::draft_intents(&pin, "draft-one", 1, "pin-1")?)?;
        assert_eq!(follow[0]["tool"], "matrix_execute");
        assert_eq!(follow[1]["tool"], "matrix_receipt");
        let action = follow[0]["arguments"]["action"].as_str().unwrap();
        let domain = follow[1]["arguments"]["domain"].as_str().unwrap();
        assert!(crate::agent_api::INVOKE_OPERATIONS.contains(&action));
        assert_eq!((action, domain), ("documents.mutate", "documents"));
        assert!(
            crate::agent_api::ACTION_SDK
                .lines()
                .any(|line| line.contains("matrix_receipt({domain:")
                    && line.contains(&format!("{domain:?}")))
        );
        assert_eq!(
            follow[0]["arguments"]["operation"],
            follow[1]["arguments"]["operation"]
        );
        assert_eq!(
            follow[0]["arguments"]["arguments"]["change"]["body"],
            format!("sha256:{}", pin.digest())
        );
        let data: Value = serde_json::from_slice(&writer.cas().read(pin.digest())?)?;
        assert_eq!(data["query"]["source"], json!(source));
        assert_eq!(data["rows"][0]["score"], 1);
        assert_eq!(
            scalar(&writer, "SELECT count(*) FROM objects")?,
            base as i64
        );
        commit(&mut writer, base as i64, &[], &[], &[pin])?;
    }
    assert_eq!(scalar(&writer, "SELECT count(*) FROM log_objects")?, 3);
    Ok(())
}

fn document(schema: &str) -> Value {
    json!({"schema":schema,"title":"Report","root":{"id":"summary","type":"text","text":"Ready"}})
}

#[test]
fn both_formats_share_canonical_revisions_and_guarded_patches() -> Result<()> {
    let (_dir, mut writer) = home()?;
    let cas = writer.cas().clone();
    let flat = json!({"schema":"/json-render/1","title":"Report","root":"summary",
        "elements":{"summary":{"type":"text","props":{"text":"Ready"}}}});
    let first = MutableDoc::publish_revision(&cas, 0, &serde_json::to_vec(&flat)?)?;
    let tree = first.read(&cas)?;
    assert_eq!(tree, document(SCHEMA));
    assert_eq!(first.revision, 1);
    let snapshot = crate::actor_runtime::ActorSnapshot {
        actor_id: "leader".into(),
        version: 0,
        state: Value::Null,
    };
    let proposal = first.proposal(&snapshot, "create")?;
    assert_eq!(proposal["objects"][0]["sha256"], first.object.digest());
    assert_eq!(
        proposal["objects"][0]["sizeBytes"],
        serde_json::to_vec(&tree)?.len()
    );
    assert_eq!(proposal["state"]["revision"], 1);
    assert_eq!(
        first.object.digest(),
        crate::digest::hex_sha256(&serde_json::to_vec(&tree)?)
    );
    let mut full = flat;
    full["schema"] = json!(SCHEMA.replace("/1", "/json-render/1"));
    for input in [document("1"), document("/1"), document(SCHEMA), full] {
        let doc = MutableDoc::publish_revision(&cas, 0, &serde_json::to_vec(&input)?)?;
        assert_eq!(doc.object.digest(), first.object.digest());
    }
    assert_eq!(scalar(&writer, "SELECT count(*) FROM objects")?, 0);
    assert_eq!(
        commit(
            &mut writer,
            0,
            &[],
            &[],
            std::slice::from_ref(&first.object)
        )?,
        first.revision
    );
    let second = first.patch(
        &cas,
        br##"[{"op":"set","path":"#summary/text","value":"Done"}]"##,
    )?;
    assert_eq!(second.read(&cas)?["root"]["text"], "Done");
    assert_eq!(first.read(&cas)?["root"]["text"], "Ready");
    assert_eq!(second.revision, 2);
    assert!(second.proposal(&snapshot, "update").is_err());
    assert_eq!(commit(&mut writer, 1, &[], &[], &[second.object])?, 2);
    assert!(
        first
            .patch(
                &cas,
                br#"[{"op":"set","path":"/root","value":{"type":"link","label":"bad","to":{"kind":"url","url":"javascript:run()"}}}]"#
            )
            .is_err()
    );
    assert!(matches!(
        first.patch(&cas, br#"[{"op":"set","path":"/root/type","value":"app"}]"#),
        Err(MutableDocError::AppRetired)
    ));
    assert!(MutableDoc::publish_revision(&cas, i64::MAX, &serde_json::to_vec(&tree)?).is_err());
    Ok(())
}

#[test]
fn raw_and_canonical_bounds_are_independent() -> Result<()> {
    let (_dir, writer) = home()?;
    let cas = writer.cas();
    let mut raw = serde_json::to_vec(&document(SCHEMA))?;
    raw.resize(DOCUMENT_BYTES, b' ');
    MutableDoc::publish_revision(cas, 0, &raw)?;
    raw.push(b' ');
    assert!(matches!(
        MutableDoc::publish_revision(cas, 0, &raw),
        Err(MutableDocError::TooLarge)
    ));
    // Each CJK character uses three bytes. Expanding the short schema
    // crosses the byte limit without hitting the per-node character limit.
    let mut doc = document("1");
    doc["root"]["text"] = json!("");
    let room = DOCUMENT_BYTES - serde_json::to_vec(&doc)?.len();
    doc["root"]["text"] = json!("界".repeat(room / 3));
    let raw = serde_json::to_vec(&doc)?;
    assert!(raw.len() <= DOCUMENT_BYTES);
    assert!(matches!(
        MutableDoc::publish_revision(cas, 0, &raw),
        Err(MutableDocError::TooLarge)
    ));
    Ok(())
}

#[test]
fn retired_kinds_and_nested_channels_are_denied_before_publication() -> Result<()> {
    let (dir, writer) = home()?;
    let publish =
        |doc: Value| MutableDoc::publish_revision(writer.cas(), 0, doc.to_string().as_bytes());
    for kind in [" app ", "DOM_App", "mcp_app", " Html_APP "] {
        let mut doc = document(SCHEMA);
        doc["root"] = json!({"type":"stack","children":[{"type":kind,"script":"bad"}]});
        assert!(matches!(publish(doc), Err(MutableDocError::AppRetired)));
        assert!(matches!(
            publish(json!({"kind":kind})),
            Err(MutableDocError::AppRetired)
        ));
    }
    for key in [
        "script",
        "html",
        "onClick",
        " STYLE ",
        "css",
        "remote_fetch",
        "state_binding",
        "$bind",
        "dangerouslySetInnerHTML",
    ] {
        let mut doc = document(SCHEMA);
        doc["root"] = json!({"type":"list","items":[{"text":"item",(key):"bad"}]});
        assert!(publish(doc).is_err(), "{key}");
    }
    for url in [
        "javascript:alert(1)",
        "  JaVa\nScript:boom",
        "data:text/html,bad",
        "vbscript:run",
        "https://example.org/\tbad",
        "https://",
        "http://example.org",
    ] {
        let mut doc = document(SCHEMA);
        doc["root"] = json!({"type":"link","label":"Report","to":{"kind":"url","url":url}});
        assert!(publish(doc).is_err());
    }
    let mut prompt = document(SCHEMA);
    prompt["root"] = json!({"id":"approve","type":"button","label":"Approve","action":{"kind":"prompt","text":"hidden"}});
    assert!(publish(prompt).is_err());
    assert!(publish(document("untrusted/1")).is_err());
    assert!(publish(json!({"schema":"1","title":"Missing root"})).is_err());
    assert!(
        publish(json!({"schema":"/json-render/1","title":"Test","root":"a",
        "elements":{"a":{"type":"text","props":{"text":"Hello","onLoad":"x"}}}}))
        .is_err()
    );
    assert_eq!(std::fs::read_dir(dir.path().join("objects"))?.count(), 0);
    Ok(())
}

#[test]
fn reports_preserve_inert_text_but_reject_hidden_fields() -> Result<()> {
    let (_dir, writer) = home()?;
    let publish = |root: Value| {
        let mut doc = document(SCHEMA);
        doc["root"] = root;
        MutableDoc::publish_revision(writer.cas(), 0, doc.to_string().as_bytes())
    };
    let report = json!({"type":"card","title":"Bundle","children":[
        {"type":"text","text":"JavaScript: 40% of the bundle"},
        {"type":"table","columns":["Diagnostic"],"rows":[[{"v":"Missing <script> tag in index.html","to":{"kind":"url","url":"https://example.org/report"}}]]},
        {"type":"choice","label":"Include","id":"pick","options":[{"value":"css","label":"a <style> block"}]}
    ]});
    assert_eq!(publish(report.clone())?.read(writer.cas())?["root"], report);
    for node in [
        json!({"type":"button","id":"yes","label":"Yes","detail":"hidden","action":{"kind":"prompt"}}),
        json!({"type":"choice","id":"pick","label":"Pick","text":"hidden","options":[{"value":"yes","label":"Yes"}]}),
        json!({"type":"choice","id":"pick","label":"Pick","options":[{"value":"yes","label":"Yes","text":"hidden"}]}),
        json!({"type":"table","columns":["a"],"rows":[[{"v":"ok","detail":"hidden"}]]}),
        json!({"type":"link","label":"go","to":{"kind":"url","url":"https://example.org","text":"hidden"}}),
        json!({"type":"text","text":"ok","tone":{"script":"bad"}}),
    ] {
        assert!(publish(node.clone()).is_err(), "{node}");
    }
    Ok(())
}

#[test]
fn immutable_images_require_resolved_sources_on_publish_and_patch() -> Result<()> {
    let (_dir, writer) = home()?;
    let cas = writer.cas();
    let artifact = json!({"kind":"artifact","url":format!("/api/artifacts/{}.png","a".repeat(64))});
    for root in [
        json!({"type":"image","alt":"chart","src":artifact}),
        json!({"type":"gallery","images":[{"alt":"chart","src":artifact}]}),
    ] {
        let mut doc = document(SCHEMA);
        let path = if root["type"] == "image" {
            "/root/src"
        } else {
            "/root/images/0/src"
        };
        doc["root"] = root;
        let original = MutableDoc::publish_revision(cas, 0, &serde_json::to_vec(&doc)?)?;
        let patch = |src: &Value| {
            original.patch(
                cas,
                json!([{"op":"set","path":path,"value":src}])
                    .to_string()
                    .as_bytes(),
            )
        };
        assert_eq!(patch(&artifact)?.read(cas)?, doc);
        for src in [
            json!({"kind":"file","path":"local.png"}),
            json!({"kind":"event","seq":2}),
            json!({"kind":"artifact","url":"javascript:bad"}),
            json!({"kind":"artifact","url":artifact["url"],"path":"hidden"}),
        ] {
            *doc.pointer_mut(path).unwrap() = src.clone();
            assert!(MutableDoc::publish_revision(cas, 0, &serde_json::to_vec(&doc)?).is_err());
            assert!(patch(&src).is_err());
        }
    }
    Ok(())
}

#[test]
fn oversized_patch_reports_the_same_size_error_as_publication() -> Result<()> {
    let (_dir, writer) = home()?;
    let mut doc = document(SCHEMA);
    doc["root"] = json!({"type":"stack","children":[{"type":"text","text":"界".repeat(8100)}]});
    let original = MutableDoc::publish_revision(writer.cas(), 0, &serde_json::to_vec(&doc)?)?;
    let patch = json!([{"op":"append","path":"/root/children","value":{"type":"text","text":"x".repeat(500)}}]);
    assert!(matches!(
        original.patch(writer.cas(), &serde_json::to_vec(&patch)?),
        Err(MutableDocError::TooLarge)
    ));
    assert_eq!(original.read(writer.cas())?, doc);
    Ok(())
}

mod runtime;
