//! The images of an event, before the writer takes it.

use anyhow::Result;

use crate::agent_model::Event;
use crate::artifacts::{ArtifactStore, EventPins};
use crate::persistence::compact_inbound_event;

/// Give an event its final images. A replay of the event gets the same ones.
/// Hand the pins to [`super::writer::TranscriptWriter::keep_images`].
///
/// After an error the event waits with its worker, as it does when the ledger
/// is out of order. To keep the image inline, or to note that it is lost, would
/// let the moment decide what the transcript says. Blocking.
pub fn prepare(artifacts: &ArtifactStore, mut event: Event) -> Result<(Event, EventPins)> {
    compact_inbound_event(&mut event);
    let pins = match &mut event {
        Event::Update { update } => artifacts.prepare_images(update)?,
        Event::PermissionRequest { tool_call, .. } => artifacts.prepare_images(tool_call)?,
        _ => EventPins::default(),
    };
    Ok((event, pins))
}

/// Blocking preparation for a Home that has moved pictures. Durable name
/// holders survive the interval before the transcript commit and replay.
pub fn prepare_cas(
    images: &crate::artifacts::images_cas::ImageReader,
    mut event: Event,
) -> Result<Event> {
    compact_inbound_event(&mut event);
    match &mut event {
        Event::Update { update } => images.prepare(update)?,
        Event::PermissionRequest { tool_call, .. } => images.prepare(tool_call)?,
        _ => {}
    }
    Ok(event)
}
