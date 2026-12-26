use super::{new_work::NothingNew, *};
use crate::server::task_actor;
use crate::store::{
    Store,
    background_commands::BackgroundCommandRecord as Record,
    notices::moving::WorkCommands,
    tasks::{TaskCommands, steps},
};
/// The way from the Store to the actors.
struct Actors(Arc<Host>, AtomicUsize);

type Sent<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

impl TaskCommands for Actors {
    fn step<'a>(&'a self, id: &'a str, step: steps::Step) -> Sent<'a, Option<(Record, bool)>> {
        let op = format!("task/{}", self.1.fetch_add(1, Ordering::Relaxed));
        Box::pin(async move {
            match super::tasks::say(&self.0, &op, id, step.into()).await? {
                task_actor::Reply::Command(seen) => Ok(Some((seen.record, seen.changed))),
                task_actor::Reply::Unknown => Ok(None),
                other => anyhow::bail!("{other:?}"),
            }
        })
    }

    fn browser<'a>(&'a self, id: &'a str, command: steps::Command) -> Sent<'a, steps::Answer> {
        let op = format!("browser/{}", self.1.fetch_add(1, Ordering::Relaxed));
        Box::pin(async move { super::tasks::browsers::ask(&self.0, &op, id, command).await })
    }
}

/// The Store whose work is in this ledger, as after a start.
pub(super) async fn located(dir: &Path, home: &Path, host: &Arc<Host>) -> Result<Store> {
    let url = format!("sqlite://{}", dir.join("main.sqlite").display());
    let store = Store::connect(&url, dir.join("artifacts")).await?;
    let floor = home.join("floor.json");
    store.locate_notices(Some(home), Some(&floor)).await?;
    // After a restart the operations of this process are new ones.
    let first = usize::from_str_radix(&uuid::Uuid::new_v4().simple().to_string()[..8], 16)?;
    let commands = WorkCommands {
        calls: Arc::new(calls::Commands::new(Arc::clone(host))),
        tasks: Arc::new(Actors(Arc::clone(host), AtomicUsize::new(first))),
        notices: Arc::new(Decides(Arc::clone(host), AtomicUsize::new(first))),
        new: Arc::new(NothingNew),
    };
    store.connect_work(host.ledger(), commands).await?;
    Ok(store)
}
