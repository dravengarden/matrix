//! Limit HTTP projections only. The native transcript remains the full source.
use crate::{generated::*, id, valid_item};
use std::collections::HashSet;

pub(super) fn bounded(mut response: Response) -> Response {
    let page = match &mut response {
        Response::RecordPage(page) => page,
        Response::LookupResult(result) => &mut result.record,
        _ => return response,
    };
    let session = &page.summary.session;
    let mut reserved: HashSet<_> = page.items.iter().map(|row| row.prompt.clone()).collect();
    let mut seen = HashSet::new();
    let mut next = 0;
    for row in &mut page.items {
        let bad_key = id("prompt", &row.prompt).is_err() || !seen.insert(row.prompt.clone());
        if bad_key {
            // A replacement row must never look like another prompt's answer.
            loop {
                next += 1;
                let placeholder = format!("unreadable:{next}");
                if reserved.insert(placeholder.clone()) {
                    row.prompt = placeholder;
                    break;
                }
            }
        }
        if let Visible::Delivered(reply) = &mut row.state
            && let Some((end, _)) = reply.reply.char_indices().nth(8192)
        {
            reply.reply.truncate(end);
            reply
                .reference
                .get_or_insert_with(|| format!("/sessions/{session}/replies/{}", row.prompt));
        }
        if bad_key || !valid_item(row, session) {
            if row.text.trim().is_empty() || row.text.chars().count() > 8192 {
                row.text = "Prompt text unavailable in this view".into();
            }
            row.state = Visible::Held(Held {
                tag: HeldTag::Held,
                reason: "Unreadable history item. Check the original before acting.".into(),
            });
        }
    }
    response
}
