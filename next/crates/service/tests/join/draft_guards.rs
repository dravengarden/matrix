use super::*;

async fn library(host: &Process, path: &str, q: Option<Value>, who: &str) -> Result<(u16, Value)> {
    let binding = format!("{:x}", Sha256::digest("matrix.gui.off:person"));
    let headers = format!("{who}Matrix-Library: {binding}\r\n");
    let (s, b) = host
        .request(
            &format!("/v1/drafts/library{path}"),
            q.map(|v| v.to_string()).as_deref(),
            &headers,
        )
        .await?;
    Ok((s, serde_json::from_str(&b).unwrap_or(Value::String(b))))
}
fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
fn mutation(id: &str, op: &str, rev: u64, change: Value) -> Option<Value> {
    Some(json!({"document_id":id,"operation_id":op,"expected_revision":rev,"change":change}))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn library_batch_purge_and_restart() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let me = person();
    let m = "/mutations";
    let doc = |body: &str, parent: Value, kind: &str| json!({"type":"create","kind":kind,"title":"T","body":body,"parent_id":parent,"attachments":[]});
    for (id, body, parent, kind) in [
        ("fold", "", Value::Null, "folder"),
        ("a", "PURGEMARKER-A", json!("fold"), "document"),
        ("b", "PURGEMARKER-B", Value::Null, "document"),
        ("live", "keep", Value::Null, "document"),
    ] {
        let (s, v) = library(
            &l.host,
            m,
            mutation(id, &format!("c-{id}"), 0, doc(body, parent, kind)),
            &me,
        )
        .await?;
        ensure!(s == 200, "{s} {v}");
    }
    let t = |s: &str| json!({"type":s});
    let ta = library(&l.host, m, mutation("a", "ta", 1, t("trash")), &me)
        .await?
        .1;
    let tb = library(&l.host, m, mutation("b", "tb", 1, t("trash")), &me)
        .await?
        .1;
    let tf = library(&l.host, m, mutation("fold", "tf", 1, t("trash")), &me)
        .await?
        .1;
    let target = |d: &Value| json!({"id":d["id"],"expected_revision":d["revision"],"expected_trashed_at_ms":d["trashed_at_ms"]});
    // Test each precondition independently, without changing the others.
    for field in ["expected_revision", "expected_trashed_at_ms"] {
        let mut stale = target(&tb);
        stale[field] = json!(stale[field].as_i64().unwrap() + 1);
        let batch = json!({"targets":[target(&ta),stale]});
        assert_eq!(
            library(&l.host, "/purge", Some(batch), &me).await?.0,
            409,
            "{field}"
        );
        assert_eq!(library(&l.host, "/a", None, &me).await?.0, 200);
    }
    // The open Trash view is stale after a restore on another device.
    library(&l.host, m, mutation("b", "rb", 2, t("restore")), &me).await?;
    let (s, _) = library(
        &l.host,
        "/purge",
        Some(json!({"targets":[target(&ta), target(&tb)]})),
        &me,
    )
    .await?;
    ensure!(
        s == 409 && library(&l.host, "/a", None, &me).await?.0 == 200,
        "partial purge"
    );
    // a live document, a duplicate, an unknown one
    for q in [
        json!([{"id":"live","expected_revision":1,"expected_trashed_at_ms":0}]),
        json!([target(&ta), target(&ta)]),
        json!([target(&ta), {"id":"none","expected_revision":1,"expected_trashed_at_ms":0}]),
        json!([]),
    ] {
        let (s, _) = library(&l.host, "/purge", Some(json!({"targets":q})), &me).await?;
        ensure!(
            s >= 400
                && library(&l.host, "/a", None, &me).await?.0 == 200
                && library(&l.host, "/live", None, &me).await?.0 == 200
        );
    }
    // agent, no cookie, foreign origin
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    for who in [
        format!("Authorization: Bearer {token}\r\n"),
        String::new(),
        "Origin: https://evil.test\r\nCookie: __Host-session=synthetic\r\n".into(),
    ] {
        for (p, q) in [
            ("", None),
            ("/a", None),
            ("/purge", Some(json!({"targets":[target(&ta)]}))),
        ] {
            let s = library(&l.host, p, q, &who).await?.0;
            ensure!(matches!(s, 401 | 403), "{s} {p}");
        }
    }
    // folder purged first, then its child restored
    let (s, _) = library(
        &l.host,
        "/purge",
        Some(json!({"targets":[target(&tf)]})),
        &me,
    )
    .await?;
    ensure!(s == 200);
    let (s, v) = library(&l.host, m, mutation("a", "ra", 2, t("restore")), &me).await?;
    ensure!(s == 200 && v["body"] == "PURGEMARKER-A" && v["parent_id"].is_null());
    let ta = library(
        &l.host,
        m,
        mutation("a", "ta2", v["revision"].as_u64().unwrap(), t("trash")),
        &me,
    )
    .await?
    .1;
    let q = json!({"targets":[target(&ta)]});
    ensure!(library(&l.host, "/purge", Some(q.clone()), &me).await?.0 == 200);
    assert_eq!(library(&l.host, "/purge", Some(q), &me).await?.0, 409);
    kill_host(&mut l, true, 3).await?;
    assert_eq!(library(&l.host, "/a", None, &me).await?.0, 404);
    assert_eq!(
        library(
            &l.host,
            m,
            mutation("a", "zz", 0, doc("again", Value::Null, "document")),
            &me
        )
        .await?
        .0,
        410
    );
    // Use an actually purgeable target for the second person's request.
    let tb = library(&l.host, m, mutation("b", "again", 3, t("trash")), &me)
        .await?
        .1;
    ensure!(tb["deleted"] == true);
    let target_b = target(&tb);
    let cfg_path = l.cfg.clone();
    let root = l.root().to_owned();
    l.host.stop().await?;
    other_owner(&cfg_path, &root, target_b).await
}

async fn other_owner(
    cfg_path: &std::path::Path,
    root: &std::path::Path,
    target_b: Value,
) -> Result<()> {
    let mut cfg: Value = serde_json::from_slice(&fs::read(cfg_path)?)?;
    cfg["signin"]["owner"] = json!("second");
    fs::write(cfg_path, cfg.to_string())?;
    let expires = Time.now().day_ms / 1000 + 300;
    fs::write(
        root.join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"second"))),
        json!({"issuer":cfg["signin"]["issuer"],"subject":"second","expires":expires}).to_string(),
    )?;
    let host = Process::start(cfg_path).await?;
    let you = format!("Origin: https://{NAME}\r\nCookie: __Host-session=second\r\n");
    ensure!(
        library(&host, "", None, &you).await?.0 == 403,
        "binding of the other person"
    );
    let binding = format!("{:x}", Sha256::digest("matrix.gui.off:second"));
    let h = format!("{you}Matrix-Library: {binding}\r\n");
    let r = host.request("/v1/drafts/library", None, &h).await?;
    ensure!(r.0 == 200 && !r.1.contains("live"));
    ensure!(host.request("/v1/drafts/library/live", None, &h).await?.0 == 404);
    let q = json!({"targets":[target_b]}).to_string();
    ensure!(
        host.request("/v1/drafts/library/purge", Some(&q), &h)
            .await?
            .0
            == 409
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn moving_rights_race_and_limits() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    api(&l.host, &create("n-c")).await?;
    let me = person();
    async fn mv(h: &Process, who: &str, q: Value) -> Result<(u16, String)> {
        h.request("/v1/drafts/move", Some(&q.to_string()), who)
            .await
    }
    let q = |to: &str, op: &str, id: &str, rev: u64| json!({"session":"n-a","to_session":to,"operation":op,"draft":mark(id, rev)});
    let read = |s: &'static str| json!({"tag":"drafts","session":s});
    api(&l.host, &save("d1", "one")).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    ensure!(
        mv(
            &l.host,
            &format!("Authorization: Bearer {token}\r\n"),
            q("n-b", "x", "d1", 1)
        )
        .await?
        .0 == 409
    );
    ensure!(drafts(&l).await?[0]["id"] == "d1", "agent moved it");
    ensure!(mv(&l.host, &me, q("n-a", "x", "d1", 1)).await?.0 == 409);
    ensure!(mv(&l.host, &me, q("n-none", "x", "d1", 1)).await?.0 == 409);
    ensure!(mv(&l.host, &me, q("n-b", "x", "d1", 7)).await?.0 == 409);
    // Send and two moves at the same time: exactly one place.
    for round in 0..15 {
        let id = format!("r{round}");
        api(&l.host, &save(&id, &id)).await?;
        let (m1, m2) = (
            q("n-b", &format!("m1{round}"), &id, 1),
            q("n-c", &format!("m2{round}"), &id, 1),
        );
        let go = with(more(&format!("go{round}")), "draft", mark(&id, 1));
        let (a, b, c) = tokio::join!(
            mv(&l.host, &me, m1),
            mv(&l.host, &me, m2),
            api(&l.host, &go)
        );
        let won = [a?.0 == 200, b?.0 == 200, c.is_ok()]
            .iter()
            .filter(|x| **x)
            .count();
        let mut places = 0;
        for s in ["n-a", "n-b", "n-c"] {
            let mut after: Option<Value> = None;
            loop {
                let mut r = read(s);
                if let Some(a) = &after {
                    r["after"] = a.clone();
                }
                let p = api(&l.host, &r).await?;
                places += p["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|d| d["id"] == id.as_str())
                    .count();
                if p.get("next").is_none() || p["next"].is_null() {
                    break;
                }
                after = Some(p["next"].clone());
            }
        }
        let queued = queue(&l)
            .await?
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| **t == json!(format!("go{round}")))
            .count();
        ensure!(
            won == 1 && places + queued == 1,
            "round {round} won {won} places {places} queued {queued}"
        );
    }
    // Full target, target in Trash
    let have = {
        let mut n = 0;
        let mut after: Option<Value> = None;
        loop {
            let mut r = read("n-b");
            if let Some(a) = &after {
                r["after"] = a.clone();
            }
            let p = api(&l.host, &r).await?;
            n += p["items"].as_array().unwrap().len();
            if p["next"].is_null() {
                break n;
            }
            after = Some(p["next"].clone());
        }
    };
    for i in have..100 {
        let mut s = save(&format!("f{i}"), "x");
        s["session"] = json!("n-b");
        api(&l.host, &s).await?;
    }
    assert_eq!(mv(&l.host, &me, q("n-b", "full", "d1", 1)).await?.0, 409);
    ensure!(
        drafts(&l)
            .await?
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "d1" && d["revision"] == 1),
        "lost at full target"
    );
    api(
        &l.host,
        &json!({"tag":"trash","session":"n-c","operation":"bin"}),
    )
    .await?;
    ensure!(mv(&l.host, &me, q("n-c", "tr", "d1", 1)).await?.0 == 409);
    kill_host(&mut l, true, 3).await?;
    ensure!(
        drafts(&l)
            .await?
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "d1")
    );
    l.host.stop().await
}

fn open_ledger(root: &std::path::Path) -> Result<Journal> {
    Journal::open(&root.join("ledger"), &root.join("witness"))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn moving_refuses_another_owner() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    api(&l.host, &create("n-b")).await?;
    api(&l.host, &save("d1", "one")).await?;
    l.host.child.kill().await?;
    open_ledger(l.root())?.write_with(|tx| {
        let raw: Vec<u8> = tx.query_row(
            "SELECT registration FROM service_sessions WHERE session=?",
            ["n-b"],
            |r| r.get(0),
        )?;
        let mut target: Value = serde_json::from_slice(&raw)?;
        assert_eq!(target["owner"]["Person"], "person");
        target["owner"]["Person"] = json!("someone");
        tx.execute(
            "UPDATE service_sessions SET registration=? WHERE session=?",
            (serde_json::to_vec(&target)?, "n-b"),
        )?;
        Ok(())
    })?;
    l.host = Process::start(&l.cfg).await?;
    let q = json!({"session":"n-a","to_session":"n-b","operation":"x","draft":mark("d1",1)});
    let a = l
        .host
        .request("/v1/drafts/move", Some(&q.to_string()), &person())
        .await?;
    ensure!(a.0 == 409);
    ensure!(drafts(&l).await?[0]["id"] == "d1");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn library_purge_overwrites_body_history_and_discarded_pages() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let ledger = l.root().join("ledger/ledger.sqlite");
    let me = person();
    let create = |text: &str| json!({"type":"create","kind":"document","title":"sample","body":text,"attachments":[]});
    let markers = [
        "discarded-large-page-750",
        "old-history-text-751",
        "trashed-body-752",
    ];
    let keep = "untouched-control-753";
    let has = |data: &[u8], word: &str| data.windows(word.len()).any(|b| b == word.as_bytes());
    let write = |text: &str| json!({"type":"write","body":text,"attachments":[]});
    for (id, op, rev, change) in [
        ("keep", "start", 0, create(keep)),
        ("gone", "save", 0, create(markers[1])),
        ("gone", "expand", 1, write(&markers[0].repeat(1024))),
        ("gone", "shrink", 2, write(markers[2])),
        ("gone", "trash", 3, json!({"type":"trash"})),
    ] {
        let (status, doc) =
            library(&l.host, "/mutations", mutation(id, op, rev, change), &me).await?;
        assert_eq!(status, 200, "{op}");
        // The open ledger is two files. The purge has to clear both.
        let both = || -> Result<Vec<u8>> {
            let log = ledger.with_file_name("ledger.sqlite-wal");
            Ok([fs::read(&ledger)?, fs::read(log)?].concat())
        };
        if op == "expand" {
            assert!(has(&both()?, markers[0]))
        }
        if op == "trash" {
            assert_eq!(
                library(&l.host, "/gone/history/1", None, &me).await?.1["body"],
                markers[1]
            );
            let before = both()?;
            assert!(has(&before, markers[1]) && has(&before, markers[2]));
            let purge = json!({"targets":[{"id":id,"expected_revision":doc["revision"],"expected_trashed_at_ms":doc["trashed_at_ms"]}]});
            assert_eq!(library(&l.host, "/purge", Some(purge), &me).await?.0, 200);
        }
    }
    kill_host(&mut l, true, 3).await?;
    for p in ["/gone", "/gone/history/1"] {
        assert_eq!(library(&l.host, p, None, &me).await?.0, 404);
    }
    assert_eq!(
        library(&l.host, "/gone/history/index", None, &me).await?,
        (200, json!([]))
    );
    assert_eq!(library(&l.host, "/keep", None, &me).await?.1["body"], keep);
    l.host.stop().await?;
    let after = fs::read(ledger)?;
    assert!(has(&after, keep));
    let remaining = markers.map(|word| has(&after, word));
    assert_eq!(
        remaining, [false; 3],
        "readable text in discarded pages, history or current document"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn library_live_flag_blocks_purge_even_with_matching_timestamp() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let me = person();
    let create =
        json!({"type":"create","kind":"document","title":"live","body":"keep","attachments":[]});
    assert_eq!(
        library(
            &l.host,
            "/mutations",
            mutation("live", "save", 0, create),
            &me
        )
        .await?
        .0,
        200
    );
    // Simulate a restored document with a stale timestamp in its saved record.
    l.host.child.kill().await?;
    open_ledger(l.root())?.write_with(|tx| {
        let raw: Vec<u8> = tx.query_row(
            "SELECT document FROM library_documents WHERE id=?",
            ["live"],
            |r| r.get(0),
        )?;
        let mut doc: Value = serde_json::from_slice(&raw)?;
        assert_eq!(doc["deleted"], false);
        doc["trashed_at_ms"] = json!(1234);
        tx.execute(
            "UPDATE library_documents SET document=? WHERE id=?",
            (serde_json::to_vec(&doc)?, "live"),
        )?;
        Ok(())
    })?;
    l.host = Process::start(&l.cfg).await?;
    let q = json!({"targets":[{"id":"live","expected_revision":1,"expected_trashed_at_ms":1234}]});
    assert_eq!(library(&l.host, "/purge", Some(q), &me).await?.0, 409);
    assert_eq!(
        library(&l.host, "/live", None, &me).await?.1["body"],
        "keep"
    );
    l.host.stop().await
}
