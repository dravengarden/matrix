//! Only the live channel can vouch for a route. A view can ask for the
//! current refusal but cannot use a previous answer as a grant.
use super::*;
use crate::{FloorCheck, Vendor};

// Machine vendor names at 68e580ad7a plus the service's protected aliases.
pub fn vendor(provider: &str) -> Option<Vendor> {
    match provider.to_ascii_lowercase().as_str() {
        "antigravity" | "antigravity.google" | "matrix-pi-gemini" | "matrix-pi.google" => {
            Some(Vendor::Google)
        }
        "claude-code"
        | "claude-code.anthropic"
        | "claude-code.anthropic.subscription"
        | "matrix-pi-anthropic"
        | "matrix-pi.anthropic"
        | "claude"
        | "claude-deepseek"
        | "anthropic" => Some(Vendor::Anthropic),
        _ => None,
    }
}

// Independent of service admission. Only a reviewed release can remove this gate.
const BEFORE_CUTOVER: bool = !cfg!(feature = "claude-open");

impl<L: Ledger> Inner<L> {
    pub(crate) fn required(
        &self,
        launch: &machine_wire::StartSession,
    ) -> Result<Option<Vendor>, Error> {
        let named = vendor(&launch.provider);
        let pinned = self.ledger.plugin_vendor(&launch.session_id)?;
        if launch.provider == "claude-deepseek"
            && pinned.is_none()
            && self.ledger.deepseek_gateway(launch)
        {
            return Ok(None);
        }
        if named.is_some() && pinned.is_some() && named != pinned {
            return Err(Error::Untrusted);
        }
        Ok(named.or(pinned))
    }
    pub(crate) fn floor(&self, required: Option<Vendor>) -> Result<(), String> {
        let Some(vendor) = required else {
            return Ok(());
        };
        self.socket
            .as_ref()
            .ok_or("Machine disconnected")?
            .floor(vendor)?;
        if BEFORE_CUTOVER && vendor == Vendor::Anthropic {
            return Err("Provider not admitted".into());
        }
        Ok(())
    }
}

impl<L: Ledger> Link<L> {
    pub fn floor_reader(&self) -> FloorCheck
    where
        L: 'static,
    {
        let weak = Arc::downgrade(&self.0);
        Arc::new(move |vendor| {
            weak.upgrade()
                .and_then(|link| link.with(|i| Ok(i.floor(Some(vendor)))).ok())
                .unwrap_or(Err("Machine disconnected".into()))
        })
    }

    /// True from the accepted Hello until the line closes.
    pub fn line_reader(&self) -> crate::LineCheck
    where
        L: 'static,
    {
        let weak = Arc::downgrade(&self.0);
        Arc::new(move || {
            weak.upgrade()
                .is_some_and(|link| link.with(|i| Ok(i.socket.is_some())).unwrap_or(false))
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
