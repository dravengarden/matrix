//! Read contract for one committed view. The caller derives the scope from
//! current authority on each read, including continuation pages.

use serde::{Deserialize, Serialize};

/// Derived from authenticated call context. A cursor cannot supply authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reader {
    Person { id: String, can_copy: bool },
    Agent(String),
    Delegated(String),
}

/// Independent committed positions across all sessions in each database.
/// Never compare one database's position to the other's. A session's own
/// row revision is local to that session and is independent of both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub main: u64,
    pub home: u64,
}

/// The scope changes on transfer, rights changes or either file's restore.
/// Restore identities come from the host's durable restore marks, independent
/// of the database positions that can rewind and later repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub authority: u64,
    pub main_restore: u64,
    pub home_restore: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub owner: String,
    pub reader: Reader,
    /// Stable across ordinary data changes and new admissions.
    pub generation: Generation,
    pub revision: Revision,
    pub session: Option<(String, String)>,
    pub notices_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor<K> {
    pub scope: Scope,
    pub after: K,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<K, T> {
    pub revision: Revision,
    pub rows: Vec<T>,
    pub next: Option<Cursor<K>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    StaleCursor,
    InvalidLimit,
    Unordered,
    Unavailable,
}

/// Implement on a read transaction. Scan only the requested scope, including
/// closed sessions. Verify current authority in both stores on every page.
/// Include only admissions at or below the first page's cutoff in their
/// origin database. Read current dispositions. Return immutable keys strictly
/// after the supplied key, in order. Keep an undecodable value as a gap.
/// A missing body has its own row. An unreadable index fails the whole read.
pub trait History<K, T> {
    /// # Errors
    /// Refuse when scope or revision cannot be verified in this snapshot.
    fn scan(
        &self,
        scope: &Scope,
        cutoff: Revision,
        after: Option<&K>,
        count: usize,
    ) -> Result<Vec<(K, T)>, ReadError>;
}

/// Read one extra key to avoid a spurious continuation on an exact boundary.
///
/// # Errors
/// Reject a changed view, invalid bound or inconsistent ordering.
pub fn history_page<K: Ord, T>(
    reader: &impl History<K, T>,
    scope: &Scope,
    cursor: Option<&Cursor<K>>,
    limit: usize,
) -> Result<Page<K, T>, ReadError> {
    if !(1..=100).contains(&limit) {
        return Err(ReadError::InvalidLimit);
    }
    let first = cursor.map_or(scope, |c| &c.scope);
    if first.owner != scope.owner
        || first.generation != scope.generation
        || first.reader != scope.reader
        || first.session != scope.session
        || first.notices_only != scope.notices_only
    {
        return Err(ReadError::StaleCursor);
    }
    if first.revision.main > scope.revision.main || first.revision.home > scope.revision.home {
        return Err(ReadError::Unavailable);
    }
    let after = cursor.map(|c| &c.after);
    let mut rows = reader.scan(scope, first.revision, after, limit + 1)?;
    if rows.len() > limit + 1
        || rows
            .first()
            .is_some_and(|(k, _)| after.is_some_and(|a| k <= a))
        || rows.windows(2).any(|pair| pair[0].0 >= pair[1].0)
    {
        return Err(ReadError::Unordered);
    }
    let more = rows.len() > limit;
    rows.truncate(limit);
    let mut page = Page {
        revision: scope.revision,
        rows: Vec::with_capacity(rows.len()),
        next: None,
    };
    for (key, row) in rows {
        page.rows.push(row);
        if more && page.rows.len() == limit {
            page.next = Some(Cursor {
                scope: first.clone(),
                after: key,
            });
        }
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rows(Vec<u32>);

    impl History<u32, u32> for Rows {
        fn scan(
            &self,
            _: &Scope,
            _: Revision,
            _: Option<&u32>,
            count: usize,
        ) -> Result<Vec<(u32, u32)>, ReadError> {
            Ok(self.0.iter().take(count).map(|&n| (n, n)).collect())
        }
    }

    fn scope() -> Scope {
        Scope {
            owner: "o1".into(),
            generation: Generation {
                authority: 2,
                main_restore: 0,
                home_restore: 0,
            },
            reader: Reader::Person {
                id: "o1".into(),
                can_copy: true,
            },
            revision: Revision { main: 7, home: 2 },
            session: None,
            notices_only: false,
        }
    }

    #[test]
    fn history_page_binds_the_complete_scope() {
        let original = scope();
        let cursor = Cursor {
            scope: original.clone(),
            after: 1,
        };
        for changed in [
            Scope {
                owner: "o2".into(),
                ..scope()
            },
            Scope {
                generation: Generation {
                    authority: 3,
                    ..scope().generation
                },
                ..scope()
            },
            Scope {
                reader: Reader::Agent("a".into()),
                ..scope()
            },
            Scope {
                session: Some(("s1".into(), "i1".into())),
                ..scope()
            },
            Scope {
                notices_only: true,
                ..scope()
            },
        ] {
            assert_eq!(
                history_page(&Rows(vec![2]), &changed, Some(&cursor), 1),
                Err(ReadError::StaleCursor)
            );
        }
    }

    #[test]
    fn history_page_rejects_a_restored_cutoff_even_after_positions_catch_up() {
        let cursor = Cursor {
            scope: scope(),
            after: 1,
        };
        for main in [true, false] {
            let mut restored = scope();
            if main {
                restored.generation.main_restore += 1;
            } else {
                restored.generation.home_restore += 1;
            }
            assert_eq!(
                history_page(&Rows(vec![2]), &restored, Some(&cursor), 1),
                Err(ReadError::StaleCursor)
            );
        }
    }

    #[test]
    fn history_page_requires_strict_order() {
        let cursor = Cursor {
            scope: scope(),
            after: 1,
        };
        for keys in [vec![1], vec![2, 2], vec![3, 2]] {
            assert_eq!(
                history_page(&Rows(keys), &scope(), Some(&cursor), 2),
                Err(ReadError::Unordered)
            );
        }
    }

    #[test]
    fn history_page_preserves_the_boundary_row() -> Result<(), ReadError> {
        let rows = Rows(vec![1, 2, 3]);
        for n in [0, 101] {
            assert_eq!(
                history_page(&rows, &scope(), None, n),
                Err(ReadError::InvalidLimit)
            );
        }
        let first = history_page(&rows, &scope(), None, 2)?;
        assert_eq!(first.rows, [1, 2]);
        assert_eq!(
            first.next,
            Some(Cursor {
                scope: scope(),
                after: 2
            })
        );
        let last = history_page(&Rows(vec![3]), &scope(), first.next.as_ref(), 1)?;
        assert_eq!(last.rows, [3]);
        assert_eq!(last.revision, scope().revision);
        assert_eq!(last.next, None);
        Ok(())
    }
}
