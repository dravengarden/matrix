//! A pending row survives a dropped HTTP response and service restart.
//! A cache clear never turns a lost response into a second dispatch.
use super::*;
use rusqlite::OptionalExtension;

pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS reader_settings(
      owner TEXT PRIMARY KEY,revision INTEGER NOT NULL,prefs BLOB NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS reader_receipts(
      owner TEXT NOT NULL,operation TEXT NOT NULL,digest TEXT NOT NULL,PRIMARY KEY(owner,operation)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_retries(
      owner TEXT NOT NULL,operation TEXT NOT NULL,PRIMARY KEY(owner,operation)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_cache(
      owner TEXT NOT NULL,key TEXT NOT NULL,route TEXT NOT NULL,provider_model TEXT NOT NULL,text TEXT,PRIMARY KEY(owner,key)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_sources(
      owner TEXT NOT NULL,key TEXT NOT NULL,session TEXT NOT NULL,PRIMARY KEY(owner,key,session)) STRICT;
      CREATE INDEX IF NOT EXISTS reader_sources_session ON reader_sources(session);
      CREATE TABLE IF NOT EXISTS reader_usage(
      owner TEXT NOT NULL,day INTEGER NOT NULL,tokens INTEGER NOT NULL,PRIMARY KEY(owner,day)) STRICT;
      CREATE TABLE IF NOT EXISTS reader_dataset(id TEXT PRIMARY KEY) STRICT;
      INSERT INTO reader_dataset SELECT lower(hex(randomblob(16))) WHERE NOT EXISTS(SELECT 1 FROM reader_dataset);")?;
    Ok(())
}

fn valid(r: &Reader, cfg: &Settings) -> bool {
    r.model_name == cfg.model_name
        && matches!(r.default_mode.as_str(), "en" | "bilingual" | "zh")
        && matches!(r.reasoning_effort.as_str(), "none" | "low" | "medium")
        && (2..=32).contains(&r.target_lang.len())
        && r.target_lang
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
pub(super) fn view(tx: &Transaction<'_>, cfg: &Settings, owner: &str) -> Result<ReaderView> {
    let id: String = tx.query_row("SELECT id FROM reader_dataset", [], |r| r.get(0))?;
    let dataset = digest(serde_json::to_vec(&(
        id,
        owner,
        cfg.account_id.as_str(),
        &cfg.model_name,
    ))?);
    let row: Option<(u64, Vec<u8>)> = tx
        .query_row(
            "SELECT revision,prefs FROM reader_settings WHERE owner=?",
            [&dataset],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (revision, values) = if let Some((rev, bytes)) = row {
        let v: Reader = serde_json::from_slice(&bytes)?;
        ensure!(
            valid(&v, cfg) && (1..=100000).contains(&rev),
            "invalid reader settings"
        );
        (rev, v)
    } else {
        (
            0,
            Reader {
                enabled: false,
                default_mode: "en".into(),
                target_lang: "zh-CN".into(),
                model_name: cfg.model_name.clone(),
                reasoning_effort: "low".into(),
            },
        )
    };
    // Match doc_translation/route.rs. Verified words are per owner and
    // model route. The named account scopes permission and spending separately.
    let route_hash = format!(
        "sha256:{}",
        digest(format!(
            "codex\0codex://subscription\0{}\0{}",
            values.model_name,
            effort(&values)
        ))
    );
    let (total_rows,total_bytes)=tx.query_row("SELECT count(text),coalesce(sum(length(cast(text AS BLOB))),0) FROM reader_cache WHERE owner=?",[owner],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let daily_tokens_used = tx
        .query_row(
            "SELECT tokens FROM reader_usage WHERE owner=? AND day=?",
            (cfg.account_id.as_str(), day()),
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    Ok(ReaderView {
        account_id: cfg.account_id.as_str().into(),
        account_label: cfg.label.clone(),
        account_available: cfg
            .vault
            .existing(&cfg.account_id)
            .and_then(|account| account.status("codex"))
            .is_some_and(|status| status.state == account_vault::State::Ready),
        dataset,
        revision,
        values,
        route_hash,
        daily_tokens_used,
        daily_token_budget: cfg.daily_token_budget,
        total_rows,
        total_bytes,
        deleted_rows: None,
    })
}

pub(super) fn edit(
    tx: &Transaction<'_>,
    cfg: &Settings,
    owner: &str,
    q: Option<ReaderWrite>,
    clear: Option<String>,
    recent: bool,
) -> Result<(Code, ReaderView)> {
    let before = view(tx, cfg, owner)?;
    if let Some(q) = q {
        if q.dataset != before.dataset || !valid(&q.values, cfg) {
            return Ok((Code::UNPROCESSABLE_ENTITY, before));
        }
        let fingerprint = digest(serde_json::to_vec(&q)?);
        let previous: Option<String> = tx
            .query_row(
                "SELECT digest FROM reader_receipts WHERE owner=? AND operation=?",
                (owner, &q.operation),
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = previous {
            return Ok((
                if old == fingerprint {
                    Code::OK
                } else {
                    Code::CONFLICT
                },
                before,
            ));
        }
        if q.expected_revision != before.revision || before.revision >= 100000 {
            return Ok((Code::CONFLICT, before));
        }
        // Match portable::narrowing under the revision lock. Enabling or changing
        // a route requires recent issuer approval.
        let mut permitted = before.values.clone();
        permitted.enabled &= q.values.enabled;
        if !recent && permitted != q.values {
            return Ok((Code::PRECONDITION_REQUIRED, before));
        }
        tx.execute("INSERT INTO reader_settings VALUES(?,?,?) ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,prefs=excluded.prefs",(&q.dataset,before.revision+1,serde_json::to_vec(&q.values)?))?;
        tx.execute(
            "INSERT INTO reader_receipts VALUES(?,?,?)",
            (owner, q.operation, fingerprint),
        )?;
    }
    if let Some(scope) = clear {
        let deleted=tx.execute("DELETE FROM reader_cache WHERE owner=?1 AND text IS NOT NULL AND (?2='all' OR route=?2)",(owner,scope))?;
        tx.execute("DELETE FROM reader_sources WHERE owner=?1 AND NOT EXISTS(SELECT 1 FROM reader_cache c WHERE c.owner=?1 AND c.key=reader_sources.key)",[owner])?;
        let mut after = view(tx, cfg, owner)?;
        after.deleted_rows = Some(deleted as u64);
        return Ok((Code::OK, after));
    }
    Ok((Code::OK, view(tx, cfg, owner)?))
}

fn key(v: &ReaderView, markdown: &str) -> String {
    format!(
        "sha256:{}",
        digest(format!(
            "{markdown}\0{}\0v1\0{}",
            v.values.target_lang, v.route_hash
        ))
    )
}
pub(super) fn lookup(
    tx: &Transaction<'_>,
    owner: &str,
    v: &ReaderView,
    b: &BlockInput,
) -> Result<Option<Option<String>>> {
    let entry: Option<Option<String>> = tx
        .query_row(
            "SELECT text FROM reader_cache WHERE owner=? AND key=? AND route=?",
            (owner, key(v, &b.en_markdown), &v.route_hash),
            |r| r.get(0),
        )
        .optional()?;
    if let Some(Some(text)) = &entry {
        ensure!(
            text.len() <= 65536
                && validator::verify_translation(&b.en_markdown, text)
                    == ValidationOutcome::Verified,
            "bad cached block"
        );
    }
    Ok(entry)
}
/// Remember in which sessions the person read these texts, so that they go with
/// them. False: a text came from a session that is deleted or somebody else's.
pub(super) fn link(
    tx: &Transaction<'_>,
    owner: &str,
    v: &ReaderView,
    blocks: &[BlockInput],
) -> Result<bool> {
    let mut asked = BTreeMap::new();
    for b in blocks {
        let named = b.sessions.as_deref().unwrap_or_default();
        let mut living = named.is_empty();
        for session in named {
            let session = session.as_str();
            if !asked.contains_key(session) {
                asked.insert(session, crate::join::Joined::may_read(tx, owner, session)?);
            }
            if asked[session] {
                living = true;
                tx.prepare_cached(
                    "INSERT OR IGNORE INTO reader_sources SELECT owner,key,?3 FROM reader_cache WHERE owner=?1 AND key=?2",
                )?
                .execute((owner, key(v, &b.en_markdown), session))?;
            }
        }
        if !living {
            return Ok(false);
        }
    }
    Ok(true)
}
pub(super) fn reserve(
    tx: &Transaction<'_>,
    owner: &str,
    v: &ReaderView,
    blocks: &[BlockInput],
    retry: Option<&str>,
) -> Result<Option<Vec<String>>> {
    ensure!(
        blocks
            .iter()
            .all(|b| b.sessions.as_ref().is_some_and(|s| !s.is_empty())),
        "missing source"
    );
    if let Some(operation) = retry {
        ensure!(crate::id("retry", operation).is_ok(), "invalid operation");
        if tx.execute(
            "INSERT INTO reader_retries VALUES(?,?) ON CONFLICT DO NOTHING",
            (owner, operation),
        )? == 0
        {
            return Ok(None);
        }
    }
    let mut fresh = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for b in blocks {
        if seen.insert(&b.block_hash) {
            let added = tx.execute(
                "INSERT INTO reader_cache VALUES(?,?,?,?,NULL) ON CONFLICT DO NOTHING",
                (
                    owner,
                    key(v, &b.en_markdown),
                    &v.route_hash,
                    label(&v.values),
                ),
            )?;
            if added == 1 {
                fresh.push(key(v, &b.en_markdown));
            }
            ensure!(
                added == 1 || (retry.is_some() && lookup(tx, owner, v, b)? == Some(None)),
                "already dispatched"
            );
        }
    }
    let n: u64 = tx.query_row(
        "SELECT count(*) FROM reader_cache WHERE owner=?",
        [owner],
        |r| r.get(0),
    )?;
    ensure!(
        n <= 500000 && v.total_bytes + 524288 <= 268435456,
        "cache full"
    );
    // Rolls back what is reserved above.
    ensure!(link(tx, owner, v, blocks)?, "session deleted");
    Ok(Some(fresh))
}

/// The caller holds the single dispatch lock. An earlier unconfirmed
/// translation never belongs to this reservation, even on an explicit retry.
pub(super) fn not_started(tx: &Transaction<'_>, owner: &str, fresh: &[String]) -> Result<()> {
    for key in fresh {
        if tx.execute(
            "DELETE FROM reader_cache WHERE owner=? AND key=? AND text IS NULL",
            (owner, key),
        )? == 1
        {
            tx.execute(
                "DELETE FROM reader_sources WHERE owner=? AND key=?",
                (owner, key),
            )?;
        }
    }
    Ok(())
}

pub(super) fn finish(
    tx: &Transaction<'_>,
    owner: &str,
    v: &ReaderView,
    sources: &[BlockInput],
    results: &[BlockResult],
    started: u64,
    tokens: u64,
) -> Result<()> {
    ensure!(sources.len() == results.len(), "incomplete result");
    for (source, row) in sources.iter().zip(results) {
        ensure!(
            source.id == row.id && source.block_hash == row.block_hash,
            "mismatched result"
        );
        let k = key(v, &source.en_markdown);
        if row.status == "verified" {
            // A deletion took the row, and then the answer goes nowhere.
            tx.execute(
                "UPDATE reader_cache SET text=? WHERE owner=? AND key=? AND text IS NULL",
                (&row.translated_md, owner, k),
            )?;
        }
        // Unverified answers remain held too. Reopening a document is not a retry.
    }
    tx.execute("INSERT INTO reader_usage VALUES(?,?,?) ON CONFLICT(owner,day) DO UPDATE SET tokens=tokens+excluded.tokens",(&v.account_id,started,tokens))?;
    Ok(())
}
