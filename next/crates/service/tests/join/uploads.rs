use super::*;
#[test]
fn upload_contract() {
    let req = json!({"tag":"prompt","session":"n-a","operation":"p","text":"x".repeat(262144),"content":[{"type":"image","digest":"a".repeat(64),"name":"sample"}]});
    let r = serde_json::from_value::<Request>(req.clone()).unwrap();
    assert!(r.validate().is_ok());
    assert_eq!(serde_json::to_value(r).unwrap(), req);
}

use axum::{
    body::{Body, to_bytes},
    http::{Request as Http, StatusCode},
};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

async fn upload(
    s: &Joined,
    method: &str,
    digest: &str,
    data: &[u8],
    person: bool,
) -> Result<(StatusCode, Vec<u8>)> {
    let mut req = Http::builder()
        .method(method)
        .uri(format!("/v1/uploads/{digest}"))
        .header("content-type", "image/png")
        .body(Body::from(data.to_vec()))?;
    req.extensions_mut().insert(if person {
        Caller::Person {
            subject: "reader".into(),
        }
    } else {
        Caller::AgentSession {
            session: "n-a".into(),
        }
    });
    let response = s.upload_routes().oneshot(req).await?;
    Ok((
        response.status(),
        to_bytes(response.into_body(), 9 * 1024 * 1024)
            .await?
            .to_vec(),
    ))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_upload_receipt_and_restart_deliver_one_complete_prompt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let witness = root.path().join("stamp");
    let db = Journal::create(&path, &witness)?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let off = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let data = vec![42u8; 5 * 1024 * 1024];
    let digest = format!("{:x}", Sha256::digest(&data));
    assert_eq!(upload(&off, "GET", &digest, &[], true).await?.0, 404);
    let text = "🦀".repeat(65536);
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture"});
    let prompt = json!({"tag":"prompt","session":"n-a","operation":"two","text":text,"content":[{"type":"image","digest":digest,"name":"image"}]});
    call(&off, create).await?;
    assert_eq!(post(&off, prompt.clone()).await?.0, 409);
    let s = off.with_uploads();
    assert_eq!(post(&s, prompt.clone()).await?.0, 409);
    assert_eq!(upload(&s, "PUT", &digest, b"bad", true).await?.0, 422);
    assert_eq!(upload(&s, "PUT", &digest, &data, false).await?.0, 403);
    assert_eq!(upload(&s, "PUT", &digest, &data, true).await?.0, 200);
    drop(s);
    drop(db);
    let db = Journal::open(&path, &witness)?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into()).with_uploads();
    let (status, bytes) = upload(&s, "PUT", &digest, &data, true).await?;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes)?,
        json!({"digest":digest,"media":"image/png","bytes":data.len()})
    );
    assert_eq!(upload(&s, "GET", &digest, &[], false).await?.0, 403);
    assert_eq!(upload(&s, "GET", &digest, &[], true).await?.1, data);
    let waits = || -> Result<bool> {
        let refusal = calls::refusal(&path)?;
        if let Some(text) = &refusal {
            assert!(
                text.contains("no rollback for n-a")
                    || text.contains("withdraw pictures before rollback for n-a"),
                "{text}"
            );
        }
        Ok(refusal.is_some())
    };
    assert!(!waits()?);
    call(&s, prompt.clone()).await?;
    assert!(waits()?);
    drop(s);
    drop(db);
    let db = Journal::open(&path, &witness)?;
    let s = fixture_service(db.clone(), cat, "fixture".into()).with_uploads();
    call(&s, prompt.clone()).await?;
    let mut different = prompt.clone();
    different["content"][0]["name"] = json!("other");
    assert_eq!(post(&s, different).await?.0, 409);
    let h = history(&s).await?;
    assert_eq!(h["items"].as_array().unwrap().len(), 1);
    assert_eq!(h["items"][0]["content"], prompt["content"]);
    assert_eq!(h["items"][0]["text"], text);
    let store = Store::default();
    let link = machine_link::Link::new(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(session("n-a", None)).unwrap();
    let c = link.connect(peer.clone(), challenge("first"), 0).unwrap();
    let feed = |raw: String| link.receive(c, &raw, 1).unwrap();
    feed(hello("first").to_string());
    feed(inventory(vec![]));
    let start = s.reserve("n-a")?.unwrap();
    let attempt = start.request().attempt.clone();
    start.send(&link).await?;
    link.bind(session("n-a", Some("w"))).unwrap();
    feed(frame(json!({"type":"snapshot","worker":worker(0)})));
    feed(event(0, json!({"event":"status","state":"running"})));
    s.record_result(
        &attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    s.step("n-a", 1).await?;
    s.step("n-a", 1).await?;
    let p = s.reserve("n-a")?.unwrap();
    assert!(waits()?);
    let attempt = p.request().attempt.clone();
    p.send(&link).await?;
    assert!(waits()?);
    assert!(s.reserve("n-a")?.is_none());
    let sent = peer.commands();
    assert_eq!(sent.len(), 2);
    let blocks = &sent[1]["content"];
    assert_eq!(blocks[1]["text"], text);
    assert_eq!(blocks[0]["type"], "image");
    use base64::Engine;
    assert!(
        base64::engine::general_purpose::STANDARD.decode(blocks[0]["data"].as_str().unwrap())?
            == data
    );
    s.record_result(
        &attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    // A delivered picture blocks for good.
    assert!(waits()?);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn long_prompt_pages_fit_even_with_json_escaping() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db, catalog().await?, "fixture".into()).with_uploads();
    let text = "x\0".repeat(131072);
    call(
        &s,
        json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":text}),
    )
    .await?;
    for n in 0..6 {
        call(
            &s,
            json!({"tag":"prompt","session":"n-a","operation":format!("later{n}"),"text":text}),
        )
        .await?;
    }
    let mut q = json!({"tag":"history","session":"n-a"});
    let mut count = 0;
    loop {
        let page = call(&s, q.clone()).await?;
        for i in page["items"].as_array().unwrap() {
            assert!(i["text"] == text);
            count += 1;
        }
        if page["next"].is_null() {
            break;
        }
        q["after"] = page["next"].clone();
    }
    assert_eq!(count, 7);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn upload_withdrawn_allows_the_way_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let db = Journal::create(&path, &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into()).with_uploads();
    let data = b"picture";
    let digest = format!("{:x}", Sha256::digest(data));
    assert_eq!(upload(&s, "PUT", &digest, data, true).await?.0, 200);
    call(
        &s,
        json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"first"}),
    )
    .await?;
    assert_eq!(calls::refusal(&path)?, None);
    for (id, mut prompt) in [
        ("long", json!({"text":"x".repeat(8193)})),
        (
            "picture",
            json!({"text":"see","content":[{"type":"image","digest":digest,"name":"image"}]}),
        ),
    ] {
        prompt["tag"] = json!("prompt");
        prompt["session"] = json!("n-a");
        prompt["operation"] = json!(id);
        call(&s, prompt).await?;
        let text = calls::refusal(&path)?.unwrap_or_default();
        assert!(
            text.contains("withdraw pictures before rollback for n-a"),
            "{text}"
        );
        call(
            &s,
            json!({"tag":"withdraw","session":"n-a","operation":format!("no-{id}"),"prompt":id}),
        )
        .await?;
        assert_eq!(calls::refusal(&path)?, None);
    }
    db.write_with(|tx| {
        tx.execute_batch(
            "INSERT INTO service_projects VALUES('n-a','node','/source',NULL,NULL);
            INSERT INTO service_colocated VALUES('n-a',x'00');",
        )?;
        Ok(())
    })?;
    let text = calls::refusal(&path)?.unwrap_or_default();
    assert!(text.contains("no rollback for n-a"), "{text}");
    Ok(())
}
