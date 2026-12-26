//! A real binding turn for the Core receipt tests, including across a restart.
use super::{
    Arc, ContextTables, HOME, Here, Ledger, Path, PhantomData, Places, Result, SessionDomain,
    Stored, WriteClass, put,
};
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    session_rows::{self, SessionTables, Tx},
};

pub struct Fixture {
    ledger: Ledger,
    here: Arc<Here>,
}

impl Fixture {
    pub fn open(home: &Path) -> Result<Self> {
        let mut writer = HomeWriter::open(
            home,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        writer.install_core::<SessionTables>()?;
        writer.install_core::<Places>()?;
        writer.install_core::<ContextTables>()?;
        writer.core::<SessionTables, _>(|tx| {
            if session_rows::generation(tx, "s")?.is_none() {
                session_rows::take(tx, "s")?;
                let own = tx.of::<ContextTables>();
                put(&own, "s", HOME, "test")?;
                ContextTables::write(&own, "s", &Stored::default())?;
            }
            Ok(())
        })?;
        let ledger = Ledger::start(writer);
        let at = super::super::At {
            session: "s".into(),
            generation: "test".into(),
            home: home.to_owned(),
            ledger: ledger.clone(),
        };
        let here = Here(super::super::Here {
            at: Arc::new(at),
            part: PhantomData,
        });
        Ok(Self {
            ledger,
            here: Arc::new(here),
        })
    }

    pub async fn turn<T: Send + 'static>(
        &self,
        run: impl FnOnce(&Here, &Tx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let here = self.here.clone();
        self.ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| run(&here, tx))
            .await
    }
}
