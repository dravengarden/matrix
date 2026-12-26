//! One placement guard per operation, including work spanning several modules.
//! Acquire it before opening the caller's Main transaction and keep it through
//! commit. The Home closure runs synchronously in a single checked transaction.
use super::{Connection, CoreTx, Result, Store, Tables};
use crate::store::ledger_place::Stay;

pub(super) struct Handle<'a>(Stay<'a>);

impl<'a> Handle<'a> {
    pub(super) async fn acquire(store: &'a Store) -> Result<Self> {
        let stay = store.stay::<Tables>().await?;
        if stay.home().is_none() {
            store.still_in_main::<Tables>().await?;
        }
        Ok(Self(stay))
    }

    pub(super) async fn read<T: Send + 'static>(
        &self,
        main: impl Future<Output = Result<T>>,
        home: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        match self.0.home() {
            Some(place) => place.read::<Tables, _>(home).await,
            None => main.await,
        }
    }

    pub(super) async fn write<T: Send + 'static>(
        &self,
        main: impl Future<Output = Result<T>>,
        home: impl FnOnce(&CoreTx<'_, Tables>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        match self.0.home() {
            Some(place) => place.write::<Tables, _>(home).await,
            None => main.await,
        }
    }
}
