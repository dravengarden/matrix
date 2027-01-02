//! The open conversation, sent as it grows. A notice of the watch says only
//! that something changed, and the page then asks: that is one more way there
//! and back for every word of an answer. This stream begins where the page
//! stands and never repeats a frame. The page checks every position, and reads
//! as before when the stream ends.
use super::{
    reads::{person, refused, transcript_page},
    *,
};
use axum::{
    Extension,
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response as Reply},
};
use clock::Instant;
use futures_util::{StreamExt, stream};
use tokio::{
    sync::{broadcast, watch},
    time::Duration,
};

/// Frames that arrive within this time go in one line.
const TOGETHER: Duration = Duration::from_millis(50);

struct Growing {
    joined: Joined,
    who: Caller,
    headers: HeaderMap,
    session: String,
    after: u64,
    finished: Option<u64>,
    rx: broadcast::Receiver<(String, u64)>,
    /// Whether something may be new without another notice.
    due: bool,
    last: Option<Instant>,
    told: Option<Value>,
    replies: reply::Replies,
}

impl Growing {
    /// The state of the messages, unless it is the one told before. How far the
    /// conversation went is not part of it: the frames say so themselves.
    async fn record(&mut self) -> Result<Option<RecordPage>> {
        let request = Request::History(crate::generated::History {
            tag: crate::generated::HistoryTag::History,
            session: self.session.clone(),
            after: self.finished.map(|position| PageCursor { position }),
        });
        let Caller::Person { subject } = &self.who else {
            anyhow::bail!("person required")
        };
        let owner = Principal::Person(subject.clone());
        let joined = self.joined.clone();
        let mut replies = std::mem::take(&mut self.replies);
        let (response, replies) = tokio::task::spawn_blocking(move || -> Result<_> {
            request.validate().map_err(|p| anyhow::anyhow!(p.rule))?;
            let service = joined.select_account(&request)?;
            let response = service.read_with_replies(&owner, &request, &mut replies)?;
            Ok((response, replies))
        })
        .await??;
        self.replies = replies;
        let mut response = crate::presentation::bounded(response);
        crate::http::readable(&mut response, &self.headers);
        let Response::RecordPage(mut page) = response else {
            anyhow::bail!("no history")
        };
        let mut seen = serde_json::to_value(&page)?;
        for moving in ["last", "changed_ms", "context", "order"] {
            seen["summary"]
                .as_object_mut()
                .context("summary")?
                .remove(moving);
        }
        if self.told.as_ref() == Some(&seen) {
            return Ok(None);
        }
        if self.told.is_none()
            && let Some(known) = self.headers.get("matrix-known")
        {
            let order = page.summary.order.take();
            let version = crate::http::version(&(subject, &page));
            page.summary.order = order;
            if version.as_ref().is_some_and(|v| known == v.as_str()) {
                self.told = Some(seen);
                return Ok(None);
            }
        }
        self.told = Some(seen);
        Ok(Some(page))
    }

    async fn next(&mut self) -> Result<Followed> {
        loop {
            while !self.due {
                // Lag ends the stream: a missed notice must not look like quiet.
                self.due = self.rx.recv().await?.0 == self.session;
            }
            if let Some(last) = self.last {
                clock::sleep_until(last + TOGETHER).await;
            }
            // From here on a notice is about something this read may miss.
            loop {
                match self.rx.try_recv() {
                    Ok(_) => {}
                    Err(broadcast::error::TryRecvError::Empty) => break,
                    Err(e) => return Err(e.into()),
                }
            }
            let order = self.joined.notices.next();
            let (joined, who) = (self.joined.clone(), self.who.clone());
            let answers =
                joined.offers.answer_history && crate::http::reads(&self.headers, "answers");
            let ask = TranscriptAsk {
                session: self.session.clone(),
                after: Some(self.after),
                before: None,
                limit: None,
            };
            let page = tokio::task::spawn_blocking(move || {
                joined.check_read(Some(&who), &ask.session)?;
                joined.read_open(&ask.session, |tx| transcript_page(tx, &ask, answers))
            })
            .await??;
            if let Some(event) = page.events.last() {
                self.after = event.position;
            }
            self.due = self.after < page.last;
            // A long way to catch up shows its frames first.
            let record = if self.due { None } else { self.record().await? };
            self.last = Some(Instant::now());
            // The number says up to which change this line and the ones before
            // it tell everything. A page that knows it waits for one after each
            // notice, also when the notice was about nothing that is shown.
            let order = (!self.due && crate::http::reads(&self.headers, "order")).then_some(order);
            if !page.events.is_empty() || record.is_some() || order.is_some() {
                return Ok(Followed {
                    page,
                    record,
                    order,
                });
            }
        }
    }
}

impl Joined {
    pub(super) async fn grow(
        self,
        identity: Option<Extension<Caller>>,
        stop: Option<Extension<watch::Receiver<bool>>>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Reply {
        if !person(identity.clone()) {
            return refused(StatusCode::FORBIDDEN, "person required");
        }
        if !self.offers.transcript_follow {
            return refused(StatusCode::NOT_FOUND, "not offered");
        }
        let (Ok(q), Some(Extension(who))) = (serde_json::from_slice::<FollowAsk>(&body), identity)
        else {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, "invalid request");
        };
        let mut growing = Growing {
            rx: self.notices.subscribe(),
            joined: self,
            who,
            headers,
            session: q.session,
            after: q.after,
            finished: q.finished,
            due: true,
            last: None,
            told: None,
            replies: reply::Replies::default(),
        };
        // The first line tells what is wrong with the question as a status.
        let Ok(first) = growing.next().await else {
            return refused(StatusCode::CONFLICT, "session transcript unavailable");
        };
        let rest = stream::unfold(growing, |mut growing| async move {
            // The end of the stream says that the page has to read by itself.
            growing.next().await.ok().map(|line| (line, growing))
        });
        let lines = stream::once(async { first })
            .chain(rest)
            .map(|line| serde_json::to_string(&line).map(|s| s + "\n"));
        (
            [
                (header::CONTENT_TYPE, "application/x-ndjson"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Body::from_stream(lines.take_until(async move {
                if let Some(Extension(mut stop)) = stop {
                    let _ = stop.wait_for(|done| *done).await;
                } else {
                    std::future::pending::<()>().await;
                }
            })),
        )
            .into_response()
    }
}
