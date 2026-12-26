//! Domains that only move together have one commit for their marks, and one for their
//! rows in the ledger. So their marks are the same, and the ledger has all of them from
//! one move, or none. Everything else is damage, and then none of them may be used: the
//! others would be read as if the work were complete.
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use tokio::task::spawn_blocking;

use super::{
    ANOTHER_MOVE, Arc, Connection, Domain, Home, Ledger, MOVED, MOVING, NO_WITNESS, Source, Store,
    generation, move_mark, moved_table, open_read_only, says,
};

const DIFFERENT_MARKS: &str = "their marks in the main Store are not of one move";

/// For each one `says`, and the generation if it is there.
type Seen = Vec<Option<Option<String>>>;

fn seen(db: &Connection, names: &[&str]) -> Result<Seen> {
    let one = |name: &&str| {
        Ok(match says(db, &moved_table(name))? {
            None => None,
            Some(false) => Some(None),
            Some(true) => Some(Some(generation(db, name)?)),
        })
    };
    names.iter().map(one).collect()
}

/// Why none of them may be used, if the mark that they share does not fit to `seen`.
fn problem(mark: Option<&str>, seen: &Seen) -> Option<&'static str> {
    let same = seen.windows(2).all(|two| two[0] == two[1]);
    let here = seen.iter().any(|one| matches!(one, Some(Some(_))));
    let Some(mark) = mark else {
        // The tables may be prepared for some of them only.
        return here.then_some(ANOTHER_MOVE);
    };
    if !same {
        return Some(ANOTHER_MOVE);
    }
    match (mark.split_once(':'), seen.first()?) {
        (_, None) => Some(NO_WITNESS),
        (Some((_, of)), Some(Some(there))) if of == there => None,
        // The move ended before its commit, or the way back after it.
        (Some((MOVING, _)), Some(None)) => None,
        _ => Some(ANOTHER_MOVE),
    }
}

impl Store {
    /// Read a group without the startup path that can finish its move. The
    /// ledger rows and generations share a snapshot. For Main, check the marks
    /// again after reading so a concurrent move cannot silently empty a page.
    pub(in crate::store) async fn read_group<D: Domain, T: Send + 'static>(
        &self,
        home: PathBuf,
        main: impl Future<Output = Result<T>>,
        read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let names = D::TOGETHER;
        ensure!(names.contains(&D::NAME), "domain has no move group");
        let mark = self.moved_mark::<D>().await?;
        for name in names.iter().filter(|name| **name != D::NAME) {
            ensure!(self.mark(name).await? == mark, DIFFERENT_MARKS);
        }
        if let Some(value) = &mark {
            ensure!(
                matches!(value.split_once(':'), Some((MOVED, generation)) if !generation.is_empty()),
                "the move is unfinished or unknown"
            );
        }
        let rows = spawn_blocking(move || -> Result<Option<T>> {
            let Some(db) = open_read_only(&home)? else {
                ensure!(mark.is_none(), NO_WITNESS);
                return Ok(None);
            };
            let tx = db.unchecked_transaction()?;
            if let Some(reason) = problem(mark.as_deref(), &seen(&tx, names)?) {
                anyhow::bail!(reason);
            }
            mark.map(|_| read(&tx)).transpose()
        })
        .await??;
        if let Some(rows) = rows {
            return Ok(rows);
        }
        let rows = main.await?;
        ensure!(
            self.moved_mark::<D>().await?.is_none(),
            "a move began during the read"
        );
        Ok(rows)
    }

    /// Look at all of them at once, before one is used. If they fit, note for all of
    /// them how their move ended, in one commit. Otherwise change nothing, and say why
    /// none may be used. A ledger that cannot be read says nothing here.
    ///
    /// # Errors
    /// When the main Store cannot be read or written.
    pub(in crate::store) async fn fit_together(
        &self,
        names: &'static [&'static str],
        home: Option<PathBuf>,
        ledger: Option<Ledger>,
    ) -> Result<Option<&'static str>> {
        let mut marks = Vec::new();
        for name in names {
            marks.push(self.mark(name).await?);
        }
        if marks.windows(2).any(|two| two[0] != two[1]) {
            return Ok(Some(DIFFERENT_MARKS));
        }
        let mark = marks.into_iter().next().flatten();
        let Some(home) = home else {
            return Ok(None);
        };
        let look = move || look(&home, ledger.as_ref(), names);
        let Ok(found) = spawn_blocking(look).await? else {
            return Ok(None);
        };
        let problem = problem(mark.as_deref(), &found);
        if problem.is_none()
            && let Some((MOVING, of)) = mark.as_deref().and_then(|mark| mark.split_once(':'))
        {
            let there = matches!(found.first(), Some(Some(Some(_))));
            let mark = there.then(|| move_mark(MOVED, of));
            self.set_marks(names, mark.as_deref()).await?;
        }
        Ok(problem)
    }

    /// This process does not use the rows of `home` any more, unless something else is in
    /// its place meanwhile.
    pub(in crate::store) async fn close_home<D: Domain>(&self, home: &Arc<Home>, reason: &str) {
        let mut source = D::place(self).source.write().await;
        if matches!(&*source, Source::Home(now) if Arc::ptr_eq(now, home)) {
            *source = Source::Lost(reason.into());
            tracing::error!(reason, domain = D::NAME, "a moved domain is unavailable");
        }
    }

    /// Why nobody can use the domain, if so.
    pub(in crate::store) async fn why_closed<D: Domain>(&self) -> Option<Arc<str>> {
        match &*D::place(self).source.read().await {
            Source::Lost(reason) | Source::Unreadable { reason, .. } => Some(Arc::clone(reason)),
            Source::Main | Source::Home(_) => None,
        }
    }

    /// This process does not use the domain.
    pub(in crate::store) async fn close_domain<D: Domain>(&self, reason: &'static str) {
        *D::place(self).source.write().await = Source::Lost(reason.into());
        #[cfg(any(test, feature = "test-support"))]
        let located = &D::place(self).order.located;
        #[cfg(any(test, feature = "test-support"))]
        located.store(true, std::sync::atomic::Ordering::SeqCst);
        tracing::error!(reason, domain = D::NAME, "a moved domain is unavailable");
    }
}

fn look(home: &Path, ledger: Option<&Ledger>, names: &[&str]) -> Result<Seen> {
    match ledger {
        Some(ledger) => ledger.read(|db| seen(db, names)),
        None => match open_read_only(home)? {
            // One transaction, so that all are of the same commit.
            Some(db) => seen(&*db.unchecked_transaction()?, names),
            None => Ok(vec![None; names.len()]),
        },
    }
}
