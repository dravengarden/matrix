//! Counts and digests of the old server, the files and what is served.
use crate::{
    Old,
    export::{history, history_path, info, rows, segment},
    stop,
};
use anyhow::{Context, Result, ensure};
use archive::{Archive, Page, Part, Reason, Sum, digest};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

/// Where the served side is read.
pub struct Served {
    pub url: Url,
    /// The public name, if the address is a loopback one.
    pub host: Option<String>,
    /// The value of the session cookie of a signed-in person.
    pub cookie: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Side {
    pub sessions: u64,
    pub events: u64,
    pub attachments: Option<u64>,
    /// Sessions whose events were all read and summed.
    pub summed: u64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub manifest: String,
    pub made_ms: u64,
    pub left_out: BTreeMap<Reason, u64>,
    pub server: Option<Side>,
    pub export: Side,
    /// "files" if the service's reader was used without the service.
    pub served_by: &'static str,
    pub served: Side,
    pub differences: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    digest: String,
    sessions: Vec<Identified>,
    next: Option<String>,
    #[serde(rename = "made_ms")]
    _made: u64,
    #[serde(rename = "state")]
    _state: Option<serde::de::IgnoredAny>,
    #[serde(rename = "left_out")]
    _left_out: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Identified {
    id: String,
}

#[derive(Deserialize)]
struct About {
    count: u64,
    digest: String,
}

#[derive(Deserialize)]
struct Events {
    events: Vec<Box<serde_json::value::RawValue>>,
    first: u64,
    last: u64,
}

struct Client<'a> {
    http: reqwest::Client,
    at: &'a Served,
}

impl Client<'_> {
    async fn get(&self, path: &str) -> Result<Vec<u8>> {
        let mut request = self
            .http
            .get(self.at.url.join(path)?)
            .header("cookie", format!("__Host-session={}", self.at.cookie));
        if let Some(host) = &self.at.host {
            request = request.header("host", host);
        }
        let Ok(answer) = request.send().await else {
            return stop("the service gave no answer");
        };
        let status = answer.status();
        let body = answer.bytes().await.context("a served answer broke off")?;
        ensure!(
            status == StatusCode::OK,
            "the service refused with {}: {}",
            status.as_u16(),
            String::from_utf8_lossy(&body[..body.len().min(300)])
        );
        Ok(body.into())
    }
}

/// Add up a conversation through pages.
struct Walk {
    sum: Sum,
    first: u64,
    last: u64,
}

impl Walk {
    fn add(&mut self, page: &Page) -> Result<Option<u64>> {
        let border = self.sum.add(&page.events)?;
        if let Some((_, last)) = border
            && self.last == 0
        {
            ensure!(last == page.last, "the served end is wrong");
        }
        (self.first, self.last) = (page.first, page.last);
        Ok(border.map(|(first, _)| first).filter(|f| *f != page.first))
    }
}

pub async fn compare(
    path: &Path,
    old: Option<&mut Old>,
    served: Option<&Served>,
    samples: usize,
) -> Result<Report> {
    let archive = Archive::open(path)?;
    archive.verify()?;
    let manifest = &archive.manifest;
    let totals = manifest.totals();
    let mut differences = Vec::new();
    let count = manifest.sessions.len();
    let step = count.div_ceil(samples.max(1)).max(1);
    let sampled = |at: usize| samples > 0 && at.is_multiple_of(step);

    let server = match old {
        None => None,
        Some(old) => {
            let listing = old.listing().await?;
            let mut side = Side::default();
            let mut seen = BTreeSet::new();
            let known = manifest.left_out.iter();
            let known: BTreeSet<_> = known
                .filter(|l| l.reason == Reason::Refused)
                .map(|l| &l.id)
                .collect();
            for row in rows(&listing.rows)?
                .iter()
                .filter(|r| r.refused().is_none() && !known.contains(&r.id))
            {
                seen.insert(row.id.clone());
                let Some((_, now)) = info(old, &row.id).await? else {
                    continue;
                };
                side.sessions += 1;
                side.events += now.event_count;
                let Some(at) = archive.position(&row.id) else {
                    differences.push(format!("{}: on the server, not archived", row.id));
                    continue;
                };
                let entry = &manifest.sessions[at];
                if entry.server_events != now.event_count {
                    differences.push(format!(
                        "{}: {} events on the server, {} at the export",
                        row.id, now.event_count, entry.server_events
                    ));
                }
                if sampled(at) {
                    let mut sum = Sum::default();
                    let path = history_path(&row.id);
                    history(old, &path, "", i64::MAX as u64, |page| {
                        sum.add(page).map(drop)
                    })
                    .await?;
                    side.summed += 1;
                    if sum.finish() != (entry.events, entry.digest.clone()) {
                        differences.push(format!("{}: the server has other events", row.id));
                    }
                }
            }
            for entry in &manifest.sessions {
                if !seen.contains(&entry.id) {
                    differences.push(format!("{}: archived, not on the server", entry.id));
                }
            }
            Some(side)
        }
    };

    for entry in &manifest.sessions {
        if entry.events != entry.server_events {
            differences.push(format!(
                "{}: the server counted {} events and showed {}",
                entry.id, entry.server_events, entry.events
            ));
        }
    }

    let client = served
        .map(|at| {
            let http = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(60))
                .build()?;
            anyhow::Ok(Client { http, at })
        })
        .transpose()?;
    let mut side = Side {
        attachments: Some(0),
        ..Side::default()
    };
    if let Some(client) = &client {
        let mut after = String::new();
        let mut ids = Vec::new();
        loop {
            let list: List =
                serde_json::from_slice(&client.get(&format!("/v1/archive{after}")).await?)?;
            if list.digest != manifest.digest {
                differences.push("the service serves another archive".to_owned());
            }
            ids.extend(list.sessions.into_iter().map(|s| s.id));
            let Some(next) = list.next else { break };
            after = format!("?after={}", segment(&next));
        }
        if !ids.iter().eq(manifest.sessions.iter().map(|s| &s.id)) {
            differences.push("the served list differs".to_owned());
        }
    }
    for (at, entry) in manifest.sessions.iter().enumerate() {
        side.sessions += 1;
        let path = format!("/v1/archive/{}", segment(&entry.id));
        if let Some(client) = &client {
            let about: About =
                serde_json::from_slice(&client.get(&format!("{path}/about")).await?)?;
            side.events += about.count;
            if (about.count, &about.digest) != (entry.events, &entry.digest) {
                differences.push(format!("{}: served with another count", entry.id));
            }
            if !sampled(at) {
                continue;
            }
        }
        let mut walk = Walk {
            sum: Sum::default(),
            first: 0,
            last: 0,
        };
        let mut before = None;
        loop {
            let page = match &client {
                Some(client) => {
                    let query = before.map_or(String::new(), |b| format!("?before={b}"));
                    let page: Events =
                        serde_json::from_slice(&client.get(&format!("{path}{query}")).await?)?;
                    Page {
                        events: page.events,
                        first: page.first,
                        last: page.last,
                    }
                }
                None => archive
                    .page(&entry.id, Part::Main, before)?
                    .context("a session is missing")?,
            };
            before = walk.add(&page)?;
            if before.is_none() {
                break;
            }
        }
        side.summed += 1;
        let (count, digest) = walk.sum.finish();
        if client.is_none() {
            side.events += count;
        }
        if (count, &digest) != (entry.events, &entry.digest) {
            differences.push(format!("{}: served with other events", entry.id));
        }
    }
    for (name, object) in &manifest.attachments {
        let bytes = match &client {
            Some(client) => {
                client
                    .get(&format!("/v1/archive/attachments/{name}"))
                    .await?
            }
            None => archive
                .attachment(name)?
                .context("an attachment is missing")?,
        };
        if digest(&bytes) == *object {
            side.attachments = side.attachments.map(|n| n + 1);
        } else {
            differences.push(format!("attachment {name}: served with other bytes"));
        }
    }
    Ok(Report {
        manifest: manifest.digest.clone(),
        made_ms: manifest.made_ms,
        left_out: manifest.reasons(),
        server,
        export: Side {
            sessions: totals.sessions,
            events: totals.events,
            attachments: Some(totals.attachments),
            summed: totals.sessions,
        },
        served_by: if client.is_some() { "service" } else { "files" },
        served: side,
        differences,
    })
}
