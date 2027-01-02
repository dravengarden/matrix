use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

const DATA: &[u8] = b"verified";

fn digest() -> String {
    format!("{:x}", Sha256::digest(DATA))
}
async fn ask(
    s: &Joined,
    who: &str,
    session: &str,
    put: Option<&[u8]>,
    extra: (&str, &str),
) -> Result<axum::response::Response> {
    let mut r = HttpRequest::builder()
        .method(if put.is_some() { "PUT" } else { "GET" })
        .uri(format!("/v1/uploads/{}", digest()))
        .header("content-type", "image/png")
        .header(extra.0, extra.1);
    if !session.is_empty() {
        r = r.header("matrix-session", session);
    }
    let mut r = r.body(Body::from(put.unwrap_or_default().to_vec()))?;
    if !who.is_empty() {
        r.extensions_mut().insert(if who == "agent" {
            Caller::AgentSession {
                session: "n-0".into(),
            }
        } else {
            Caller::Person {
                subject: who.into(),
            }
        });
    }
    Ok(s.upload_routes().oneshot(r).await?)
}
const PLAIN: (&str, &str) = ("accept", "*/*");

#[tasks::test]
async fn every_transfer_requires_the_bound_person_and_session() -> Result<()> {
    let (_root, s) = fixture(2)?;
    let s = s.with_uploads().with_link("reader")?;
    assert_eq!(
        ask(&s, "reader", "n-0", Some(DATA), PLAIN).await?.status(),
        200
    );
    for (who, session) in [
        ("", "n-0"),
        ("agent", "n-0"),
        ("other", "n-0"),
        ("reader", ""),
        ("reader", "n-gone"),
    ] {
        for put in [None, Some(DATA)] {
            assert!(
                !ask(&s, who, session, put, PLAIN)
                    .await?
                    .status()
                    .is_success()
            );
        }
    }
    assert_eq!(ask(&s, "reader", "n-1", None, PLAIN).await?.status(), 404);
    assert_eq!(
        ask(&s, "reader", "n-0", None, ("matrix-session", "n-1"))
            .await?
            .status(),
        403
    );
    assert_eq!(
        ask(&s, "reader", "n-0", None, ("range", "bytes=0-1"))
            .await?
            .status(),
        416
    );
    let tag = format!("\"{}\"", digest());
    for (who, session, status) in [
        ("reader", "n-0", 304),
        ("other", "n-0", 403),
        ("reader", "n-1", 404),
    ] {
        assert_eq!(
            ask(&s, who, session, None, ("if-none-match", &tag))
                .await?
                .status(),
            status
        );
    }
    for tag in ["prompt", "save_draft"] {
        let request: Request = serde_json::from_value(
            json!({"tag":tag,"operation":"one","session":"n-1","text":"x","content":[{"type":"image","name":"image","digest":digest()}]}),
        )?;
        assert!(
            s.prepare_more(&Principal::Person("reader".into()), &request)
                .is_err()
        );
    }
    Ok(())
}

#[tasks::test]
async fn whole_hash_and_limits_even_for_conditional_reads() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s.with_uploads().with_link("reader")?;
    for bad in [b"changed".as_slice(), &DATA[..3]] {
        assert_eq!(
            ask(&s, "reader", "n-0", Some(bad), PLAIN).await?.status(),
            422
        );
    }
    assert_eq!(
        ask(
            &s,
            "reader",
            "n-0",
            Some(&vec![0; uploads::LIMIT + 1]),
            PLAIN
        )
        .await?
        .status(),
        413
    );
    let part = json!({"type":"image","name":"image","digest":digest()});
    let excessive =
        json!({"tag":"prompt","operation":"one","session":"n-0","text":"x","content":vec![part;9]});
    assert!(serde_json::from_value::<Request>(excessive).is_err());
    assert_eq!(
        post(
            &s,
            "/v1/transcript",
            json!({"session":"n-0","limit":129}),
            true
        )
        .await
        .status(),
        422
    );
    assert_eq!(
        ask(&s, "reader", "n-0", Some(DATA), PLAIN).await?.status(),
        200
    );
    s.db.write_with(|tx| {
        tx.execute("UPDATE service_uploads SET data=x'01'", [])?;
        Ok(())
    })?;
    assert_eq!(
        ask(
            &s,
            "reader",
            "n-0",
            None,
            ("if-none-match", &format!("\"{}\"", digest()))
        )
        .await?
        .status(),
        404
    );
    Ok(())
}

#[tasks::test]
async fn count_and_byte_ceilings_rollback_the_binding() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s.with_uploads().with_link("reader")?;
    for (count, bytes) in [(1024, 1), (128, 8388608)] {
        s.db.write_with(|tx| {
            tx.execute("DELETE FROM service_link_uploads", [])?;
            for n in 0..count {
                tx.execute(
                    "INSERT INTO service_link_uploads VALUES('reader','n-0',?,?)",
                    (n.to_string(), bytes),
                )?;
            }
            Ok(())
        })?;
        assert_eq!(
            ask(&s, "reader", "n-0", Some(DATA), PLAIN).await?.status(),
            409
        );
        assert_eq!(ask(&s, "reader", "n-0", None, PLAIN).await?.status(), 404);
    }
    Ok(())
}

#[tasks::test]
async fn old_uploads_require_an_actual_reference_in_the_same_session() -> Result<()> {
    let (_root, s) = fixture(2)?;
    let s = s.with_uploads();
    assert_eq!(
        ask(&s, "reader", "", Some(DATA), PLAIN).await?.status(),
        200
    );
    let s = s.with_link("reader")?;
    assert_eq!(ask(&s, "reader", "n-0", None, PLAIN).await?.status(), 404);
    s.db.write_with(|tx| {
        let body =
            json!({"text":"ok","content":[{"type":"image","name":"image","digest":digest()}]});
        tx.execute(
            "INSERT INTO service_prompt_more VALUES('n-0','x',?)",
            [serde_json::to_vec(&body)?],
        )?;
        Ok(())
    })?;
    assert_eq!(ask(&s, "reader", "n-0", None, PLAIN).await?.status(), 200);
    // A historical reference does not grant access in an agent-owned session.
    s.db.write_with(|tx| {
        let raw: Vec<u8> = tx.query_row(
            "SELECT registration FROM service_sessions WHERE session='n-0'",
            [],
            |r| r.get(0),
        )?;
        let mut v: Value = serde_json::from_slice(&raw)?;
        v["owner"] = json!({"Agent":"n-parent"});
        tx.execute(
            "UPDATE service_sessions SET registration=? WHERE session='n-0'",
            [serde_json::to_vec(&v)?],
        )?;
        Ok(())
    })?;
    let tag = format!("\"{}\"", digest());
    for header in [PLAIN, ("if-none-match", tag.as_str())] {
        assert_eq!(ask(&s, "reader", "n-0", None, header).await?.status(), 404);
    }
    assert_eq!(ask(&s, "reader", "n-1", None, PLAIN).await?.status(), 404);
    Ok(())
}

#[tasks::test]
async fn another_person_cannot_read_transcript_pages_or_submit_parts() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s.with_uploads().with_link("other")?;
    assert!(
        !post(&s, "/v1/transcript", json!({"session":"n-0"}), true)
            .await
            .status()
            .is_success()
    );
    assert_eq!(
        ask(&s, "other", "n-0", Some(DATA), PLAIN).await?.status(),
        403
    );
    Ok(())
}

#[tasks::test]
async fn prompt_total_is_bounded_even_for_repeated_digest() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s.with_uploads().with_link("reader")?;
    let bytes = vec![0; uploads::LIMIT / 2 + 1];
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let scope = s.transfer("reader", "n-0")?;
    s.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_uploads VALUES(?,'image/png',?)",
            (&digest, &bytes),
        )?;
        scope.bind(tx, &digest, bytes.len() as u64)
    })?;
    let part = json!({"type":"image","name":"image","digest":digest});
    for count in [1, 2] {
        let req = serde_json::from_value(
            json!({"tag":"prompt","operation":"one","session":"n-0","text":"x","content":vec![part.clone();count]}),
        )?;
        assert_eq!(
            s.prepare_more(&Principal::Person("reader".into()), &req)
                .is_ok(),
            count == 1
        );
    }
    Ok(())
}

#[tasks::test]
async fn partial_put_never_creates_a_binding_even_if_the_bytes_match() -> Result<()> {
    let (_root, s) = fixture(1)?;
    let s = s.with_uploads().with_link("reader")?;
    let piece = ("content-range", "bytes 0-7/16");
    assert_eq!(
        ask(&s, "reader", "n-0", Some(DATA), piece).await?.status(),
        416
    );
    assert_eq!(ask(&s, "reader", "n-0", None, PLAIN).await?.status(), 404);
    Ok(())
}

/// Only what this message brought goes, and only while nothing else has it.
#[tasks::test]
async fn a_refused_message_of_a_session_takes_back_its_own_files() -> Result<()> {
    use control::{Order, content::Message};
    let (_root, s) = fixture(2)?;
    let s = s.with_uploads().with_link("reader")?;
    let order = Order {
        caller: "n-1".into(),
        operation: "one".into(),
        digest: "d".into(),
        receipt: json!({}),
        watch: None,
        turn: None,
        plain: false,
        asleep: None,
        seen: None,
        certain: false,
        place: None,
        route: None,
        helps: false,
    };
    let block = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(DATA)});
    let message = Message::new("x", &[block]).map_err(anyhow::Error::msg)?;
    let left = |s: &Joined| {
        s.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT (SELECT count(*) FROM service_uploads),(SELECT count(*) FROM service_link_uploads)",
                [],
                |r| Ok((r.get::<_, u64>(0)?, r.get::<_, u64>(1)?)),
            )?)
        })
    };
    let (_, added) = s.attach("n-0", &message)?;
    assert_eq!(left(&s)?, (1, 1));
    s.detach("n-0", &order, added)?;
    assert_eq!(left(&s)?, (0, 0));
    // The page of another session got the same file meanwhile.
    let (_, added) = s.attach("n-0", &message)?;
    ask(&s, "reader", "n-1", Some(DATA), PLAIN).await?;
    s.detach("n-0", &order, added)?;
    assert_eq!(left(&s)?, (1, 1));
    // The page had it here before the message.
    ask(&s, "reader", "n-0", Some(DATA), PLAIN).await?;
    let (_, added) = s.attach("n-0", &message)?;
    s.detach("n-0", &order, added)?;
    assert_eq!(left(&s)?, (1, 2));
    // An error after the commit takes nothing back.
    s.db.write_with(|tx| {
        tx.execute_batch("DELETE FROM service_link_uploads; DELETE FROM service_uploads")?;
        Ok(())
    })?;
    let (_, added) = s.attach("n-0", &message)?;
    s.keep(&order)?;
    s.detach("n-0", &order, added)?;
    assert_eq!(left(&s)?, (1, 1));
    Ok(())
}

#[tasks::test]
async fn larger_picture_is_readable_after_storage_and_checked_as_encoded_blocks() -> Result<()> {
    let (_root, s) = fixture(2)?;
    let s = s.with_uploads().with_link("reader")?;
    let who = Caller::Person {
        subject: "reader".into(),
    };
    for (size, accepted) in [(9 * 1024 * 1024 + 1, true), (12 * 1024 * 1024, false)] {
        let data = vec![42u8; size];
        let digest = format!("{:x}", Sha256::digest(&data));
        let path = format!("/v1/uploads/{digest}");
        let request = HttpRequest::put(&path)
            .header("content-type", "image/png")
            .header("matrix-session", "n-0")
            .extension(who.clone())
            .body(Body::from(data.clone()))?;
        assert_eq!(s.upload_routes().oneshot(request).await?.status(), 200);
        let req = serde_json::from_value(
            json!({"tag":"prompt","operation":"one","session":"n-0","text":"x",
            "content":[{"type":"image","name":"image","digest":digest}]}),
        )?;
        let more = s.prepare_more(&Principal::Person("reader".into()), &req);
        if !accepted {
            assert!(more.is_err());
            continue;
        }
        let more = more?.context("missing attachment")?;
        s.db.write_with(|tx| more.save(tx, "n-0", "id"))?;
        let restored = s
            .more("n-0", "id", &more.reference()?)?
            .context("missing body")?;
        s.db.read_with(|tx| {
            assert_eq!(uploads::read(tx, &digest)?.1, data);
            assert_eq!(
                restored.preview_blocks(tx)?[0]["data"]
                    .as_str()
                    .unwrap()
                    .len(),
                size.div_ceil(3) * 4
            );
            Ok(())
        })?;
        let other = HttpRequest::get(path)
            .header("matrix-session", "n-1")
            .extension(who.clone())
            .body(Body::empty())?;
        assert!(
            !s.upload_routes()
                .oneshot(other)
                .await?
                .status()
                .is_success()
        );
    }
    Ok(())
}
