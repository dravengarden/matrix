//! Only the live channel can vouch for a route. A view can ask for the
//! current refusal but cannot use a previous answer as a grant.
use super::*;
use crate::FloorCheck;

pub fn google(provider: &str) -> bool {
    matches!(
        provider,
        "antigravity" | "antigravity.google" | "matrix-pi-gemini" | "matrix-pi.google"
    )
}

impl<L: Ledger> Inner<L> {
    pub(crate) fn google(&self) -> Result<(), String> {
        self.socket.as_ref().ok_or("Machine disconnected")?.google()
    }
}

impl<L: Ledger> Link<L> {
    pub fn floor_reader(&self) -> FloorCheck
    where
        L: 'static,
    {
        let weak = Arc::downgrade(&self.0);
        Arc::new(move || {
            weak.upgrade()
                .and_then(|link| link.with(|i| Ok(i.google())).ok())
                .unwrap_or(Err("Machine disconnected".into()))
        })
    }

    /// Only the serving socket runs this timer. Never splice a Ping into
    /// a partially written data frame.
    pub fn refresh_floor(&self, conn: Connection) -> Result<Option<std::time::Duration>, Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.pending.is_some() {
                return Ok(Some(std::time::Duration::from_millis(50)));
            }
            i.socket.as_mut().ok_or(Error::Closed)?.refresh_floor()
        })
    }
}
