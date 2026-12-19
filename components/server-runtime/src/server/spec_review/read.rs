//! Physical Session reads through the existing Code adapter operations.
//! Remote operations keep the original connection and root observation;
//! colocated operations use the same local CodeProvider as the adapter.

use super::super::{CodeReadScope, CodeState, ResolvedCodeContext, no_store_json};
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use cowboy::{
    code_adapter::{CodeAdapterResponse, CodeOperation},
    code_review::{
        ChangeList, CodeProvider as _, CodeTreePage, DiffDocument, FILE_PAGE_BYTES, FileDocument,
        GitCommitDetail, GitRepositorySnapshot, LocalCodeProvider, parse_file_cursor,
        select_session_base_comparison,
    },
};
use matrix_server_code::server::remote_code_request;
use std::collections::BTreeSet;

pub(in crate::server) const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT_PAGES: usize = 2 * (MAX_FILE_BYTES / FILE_PAGE_BYTES) + 2;
pub(in crate::server) const TREE_LIMIT: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum ReadError {
    NotFound,
    InvalidPath,
    Changed,
    NotText,
    TooLarge,
    NotRepository,
    LocalUnavailable,
    RemoteUnavailable,
    Incomplete,
}

impl ReadError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotFound => "Spec path or object not found",
            Self::InvalidPath => "Invalid spec path, change ID or blob OID",
            Self::Changed => "Spec snapshot changed; reload it",
            Self::NotText => "Spec file is not UTF-8 text",
            Self::TooLarge => "Spec preview exceeds the byte cap",
            Self::NotRepository => "Session has no Git worktree",
            Self::LocalUnavailable => "Session spec read unavailable",
            Self::RemoteUnavailable => "Protocol-70 Machine spec read unavailable",
            Self::Incomplete => "Spec inspection exceeds the bounded read limit",
        }
    }

    fn from_code(error: &str, unavailable: Self) -> Self {
        match error {
            "file not found"
            | "directory not found"
            | "blob not found"
            | "No such file or directory (os error 2)" => Self::NotFound,
            "invalid path" | "invalid directory" | "invalid blob oid" => Self::InvalidPath,
            "file snapshot changed" => Self::Changed,
            "binary file" | "file is not UTF-8" => Self::NotText,
            "blob too large" | "file too large" => Self::TooLarge,
            "not a git worktree" => Self::NotRepository,
            error if error.starts_with("fatal: not a git repository") => Self::NotRepository,
            _ => unavailable,
        }
    }
}

impl IntoResponse for ReadError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::InvalidPath => StatusCode::BAD_REQUEST,
            Self::Changed => StatusCode::CONFLICT,
            Self::NotText => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::TooLarge | Self::Incomplete => StatusCode::PAYLOAD_TOO_LARGE,
            Self::NotRepository | Self::LocalUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::RemoteUnavailable => StatusCode::BAD_GATEWAY,
        };
        no_store_json(status, serde_json::json!({"error": self.message()}))
    }
}

/// Do not admit Git internals, aliases, traversal or Code's aggregate
/// projects projection. Every child is validated again before using it.
pub(in crate::server) fn clean_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
        && !matches!(path.split('/').next(), Some("projects"))
}

pub(in crate::server) fn full_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|ch| ch.is_ascii_hexdigit())
}

// Pinned-doc state classification is qualified against Protocol 70; the
// lower session-code transport floor alone does not admit that contract.
const PINNED_DOC_PROTOCOL_FLOOR: u16 = 70;

/// A non-HTTP caller (REST pin or the authenticated parent MCP domain) has
/// already checked its exact Session owner. Observe that Session's physical
/// route, never resolve a workspace alias or fall back to a Controller path.
pub(in crate::server) async fn observe_session(
    state: &CodeState,
    owner: &str,
    session: &str,
) -> Result<ResolvedCodeContext, ReadError> {
    let scope = super::code_reads::session::resolve(
        &state.hub,
        &state.machine_control,
        &state.service_id,
        session,
    )
    .ok_or(ReadError::RemoteUnavailable)?;
    let mut context = ResolvedCodeContext {
        cwd: scope.cwd().to_owned(),
        scope,
    };
    let CodeReadScope::Session(scope) = &context.scope else {
        return Err(ReadError::RemoteUnavailable);
    };
    if scope.session().owner_user_id() != Some(owner) {
        return Err(ReadError::Changed);
    }
    if let Some(connection) = scope.connection()
        && !state
            .machine_control
            .connection_protocol(scope.session().machine_id())
            .is_some_and(|(current, protocol)| {
                connection.same(&current) && protocol >= PINNED_DOC_PROTOCOL_FLOOR
            })
    {
        return Err(ReadError::RemoteUnavailable);
    }
    // Refuse old remote protocols before asking for an observation.
    Reader::new(state, &context)?;
    let CodeReadScope::Session(scope) = &mut context.scope else {
        unreachable!("resolved a Session scope")
    };
    state
        .machine_control
        .observe_session_read_root(scope)
        .await
        .map_err(|_| ReadError::RemoteUnavailable)?;
    verify_session(state, &context).await?;
    Ok(context)
}

pub(in crate::server) async fn verify_session(
    state: &CodeState,
    context: &ResolvedCodeContext,
) -> Result<(), ReadError> {
    let CodeReadScope::Session(scope) = &context.scope else {
        return Err(ReadError::Changed);
    };
    if !state
        .machine_control
        .session_read_root_is_current(scope)
        .await
        || !super::code_reads::session::current(&state.hub, &state.machine_control, scope)
    {
        return Err(ReadError::Changed);
    }
    Ok(())
}

pub(in crate::server) struct Reader<'a> {
    state: &'a CodeState,
    context: &'a ResolvedCodeContext,
    local: bool,
}

impl<'a> Reader<'a> {
    pub fn new(state: &'a CodeState, context: &'a ResolvedCodeContext) -> Result<Self, ReadError> {
        let CodeReadScope::Session(scope) = &context.scope else {
            return Err(ReadError::NotFound);
        };
        let local = state
            .machine_control
            .session_read_is_colocated(scope)
            .map_err(|_| ReadError::LocalUnavailable)?;
        if !local {
            let supported = state
                .machine_control
                .connection_protocol(scope.session().machine_id())
                .is_some_and(|(connection, protocol)| {
                    scope
                        .connection()
                        .is_some_and(|pinned| pinned.same(&connection))
                        && protocol >= crate::machine_protocol::session_code::PROTOCOL_VERSION
                });
            if !supported {
                return Err(ReadError::RemoteUnavailable);
            }
        }
        Ok(Self {
            state,
            context,
            local,
        })
    }

    fn unavailable(&self) -> ReadError {
        if self.local {
            ReadError::LocalUnavailable
        } else {
            ReadError::RemoteUnavailable
        }
    }

    async fn request(&self, operation: CodeOperation) -> Result<CodeAdapterResponse, ReadError> {
        if self.local {
            let CodeReadScope::Session(scope) = &self.context.scope else {
                return Err(ReadError::NotFound);
            };
            if !super::code_reads::session::current(
                &self.state.hub,
                &self.state.machine_control,
                scope,
            ) {
                return Err(ReadError::Changed);
            }
            let cwd = self.context.cwd.clone();
            return tokio::task::spawn_blocking(move || local_request(&cwd, operation))
                .await
                .map_err(|_| ReadError::LocalUnavailable)?
                .map_err(|error| ReadError::from_code(&error, ReadError::LocalUnavailable));
        }
        remote_code_request(self.state, &self.context.scope, operation)
            .await
            .map_err(|error| {
                ReadError::from_code(&error.to_string(), ReadError::RemoteUnavailable)
            })?
            // Never turn a lost/replaced remote route into a local read.
            .ok_or(ReadError::RemoteUnavailable)
    }

    pub async fn directory(&self, root: &str) -> Result<CodeTreePage, ReadError> {
        if !clean_path(root) {
            return Err(ReadError::InvalidPath);
        }
        let CodeAdapterResponse::Directory(mut page) = self
            .request(CodeOperation::Directory {
                path: root.to_owned(),
                limit: TREE_LIMIT,
            })
            .await?
        else {
            return Err(self.unavailable());
        };
        if page.truncated || page.entries.len() > TREE_LIMIT {
            return Err(ReadError::Incomplete);
        }
        page.entries.retain(|entry| {
            !entry.name.contains('/')
                && entry.path == format!("{root}/{}", entry.name)
                && clean_path(&entry.path)
        });
        Ok(page)
    }

    async fn file_page(
        &self,
        path: &str,
        cursor: Option<String>,
    ) -> Result<FileDocument, ReadError> {
        let CodeAdapterResponse::File(page) = self
            .request(CodeOperation::File {
                path: path.into(),
                cursor,
            })
            .await?
        else {
            return Err(self.unavailable());
        };
        if page.path != path
            || page.text.len() > FILE_PAGE_BYTES
            || page.text.len() as u64 > page.size
            || page.text.contains('\0')
        {
            return Err(self.unavailable());
        }
        Ok(page)
    }

    pub async fn text(&self, path: &str) -> Result<TextFile, ReadError> {
        if !clean_path(path) {
            return Err(ReadError::InvalidPath);
        }
        let mut page = self.file_page(path, None).await?;
        let mut file = TextFile {
            text: String::new(),
            revision: page.revision.clone(),
            size: page.size,
            truncated: false,
        };
        if page.size > MAX_FILE_BYTES as u64 || page.limited {
            file.text = page.text;
            file.truncated = true;
            return Ok(file);
        }
        for _ in 0..MAX_TEXT_PAGES {
            let Some(cursor) = file.push(page)? else {
                return Ok(file);
            };
            page = self
                .file_page(path, Some(cursor))
                .await
                .map_err(after_observation)?;
        }
        Err(ReadError::Incomplete)
    }

    /// A pinned snapshot keeps a UTF-8 prefix up to the durable cap, even
    /// when the physical adapter reports a larger file. Every page belongs
    /// to the same revision; do not turn a mid-read disappearance into an
    /// authoritative not-found observation.
    pub async fn pinned_text(&self, path: &str) -> Result<TextFile, ReadError> {
        if !clean_path(path) {
            return Err(ReadError::InvalidPath);
        }
        let mut page = self.file_page(path, None).await?;
        let mut file = TextFile {
            text: String::new(),
            revision: page.revision.clone(),
            size: page.size,
            truncated: page.size > MAX_FILE_BYTES as u64 || page.limited,
        };
        let limited = page.limited;
        for _ in 0..MAX_TEXT_PAGES {
            if page.revision != file.revision || page.size != file.size || page.limited != limited {
                return Err(ReadError::Changed);
            }
            let next = file.text.len().saturating_add(page.text.len());
            if next as u64 > file.size || (page.text.is_empty() && page.next_cursor.is_some()) {
                return Err(ReadError::Changed);
            }
            if let Some(cursor) = &page.next_cursor {
                if !page.truncated
                    || parse_file_cursor(cursor).ok() != Some((file.revision.as_str(), next))
                {
                    return Err(ReadError::Changed);
                }
            } else if (!file.truncated && (page.truncated || next as u64 != file.size))
                || (file.truncated && next < MAX_FILE_BYTES && (next as u64) < file.size)
            {
                return Err(ReadError::Changed);
            }
            file.text.push_str(&page.text);
            if file.text.len() >= MAX_FILE_BYTES {
                file.text
                    .truncate(file.text.floor_char_boundary(MAX_FILE_BYTES));
                return Ok(file);
            }
            let Some(cursor) = page.next_cursor else {
                return Ok(file);
            };
            page = self
                .file_page(path, Some(cursor))
                .await
                .map_err(after_observation)?;
        }
        Err(ReadError::Incomplete)
    }

    pub async fn verify_missing(&self, path: &str) -> Result<(), ReadError> {
        match self.file_page(path, None).await {
            Err(ReadError::NotFound) => Ok(()),
            Ok(_) => Err(ReadError::Changed),
            Err(error) => Err(error),
        }
    }

    pub async fn verify_text(&self, path: &str, file: &TextFile) -> Result<(), ReadError> {
        let page = self
            .file_page(path, None)
            .await
            .map_err(after_observation)?;
        if file.revision != page.revision
            || file.size != page.size
            || !file.text.starts_with(&page.text)
        {
            return Err(ReadError::Changed);
        }
        Ok(())
    }

    /// FileBlob and CommitDiff are already part of Protocol 70's read plane.
    /// FileBlob supplies the repository's object-format-specific worktree OID
    /// (also for an untracked draft), not an approval digest. Re-observe the
    /// File snapshot after the separate read, rejecting a changed file.
    pub async fn file_oid(&self, path: &str, file: &TextFile) -> Result<Option<String>, ReadError> {
        let blob = match self
            .request(CodeOperation::FileBlob { path: path.into() })
            .await
        {
            Ok(CodeAdapterResponse::FileBlob(blob)) => blob,
            Err(ReadError::NotRepository) => return Ok(None),
            Err(ReadError::NotFound) => return Err(ReadError::Changed),
            Err(error) => return Err(error),
            Ok(_) => return Err(self.unavailable()),
        };
        if blob.path != path || !full_oid(&blob.oid) {
            return Err(self.unavailable());
        }
        self.verify_text(path, file).await?;
        Ok(Some(blob.oid))
    }

    pub async fn blob(&self, oid: &str) -> Result<String, ReadError> {
        // Internal archive reads may use the unique abbreviation from a
        // deletion diff. HTTP callers must supply the full approved.blob.
        if !(7..=64).contains(&oid.len()) || !oid.bytes().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(ReadError::InvalidPath);
        }
        let CodeAdapterResponse::Blob(blob) = self
            .request(CodeOperation::Blob { oid: oid.into() })
            .await?
        else {
            return Err(self.unavailable());
        };
        if blob.oid != oid || blob.text.contains('\0') {
            return Err(self.unavailable());
        }
        if blob.text.len() > MAX_FILE_BYTES {
            return Err(ReadError::TooLarge);
        }
        Ok(blob.text)
    }

    pub async fn changes(&self, comparison: Option<String>) -> Result<ChangeList, ReadError> {
        let CodeAdapterResponse::Changes(changes) =
            self.request(CodeOperation::Changes { comparison }).await?
        else {
            return Err(self.unavailable());
        };
        Ok(changes)
    }

    pub async fn repository(
        &self,
        after: Option<String>,
    ) -> Result<GitRepositorySnapshot, ReadError> {
        let CodeAdapterResponse::Repository(repository) =
            self.request(CodeOperation::Repository { after }).await?
        else {
            return Err(self.unavailable());
        };
        Ok(repository)
    }

    pub async fn commit(&self, oid: &str) -> Result<GitCommitDetail, ReadError> {
        if !full_oid(oid) {
            return Err(ReadError::InvalidPath);
        }
        let CodeAdapterResponse::Commit(commit) = self
            .request(CodeOperation::Commit { oid: oid.into() })
            .await?
        else {
            return Err(self.unavailable());
        };
        if commit.oid != oid {
            return Err(self.unavailable());
        }
        Ok(commit)
    }

    pub async fn commit_diff(&self, oid: &str, path: &str) -> Result<DiffDocument, ReadError> {
        if !full_oid(oid) || !clean_path(path) {
            return Err(ReadError::InvalidPath);
        }
        let CodeAdapterResponse::CommitDiff(diff) = self
            .request(CodeOperation::CommitDiff {
                oid: oid.into(),
                path: path.into(),
            })
            .await?
        else {
            return Err(self.unavailable());
        };
        if diff.path != path {
            return Err(self.unavailable());
        }
        Ok(diff)
    }
}

fn after_observation(error: ReadError) -> ReadError {
    if error == ReadError::NotFound {
        ReadError::Changed
    } else {
        error
    }
}

fn local_request(cwd: &str, operation: CodeOperation) -> Result<CodeAdapterResponse, String> {
    let provider = LocalCodeProvider::new(cwd);
    Ok(match operation {
        CodeOperation::Directory { path, limit } => {
            CodeAdapterResponse::Directory(provider.directory(&path, limit)?)
        }
        CodeOperation::File { path, cursor } => {
            CodeAdapterResponse::File(provider.file_page(&path, cursor.as_deref())?)
        }
        CodeOperation::FileBlob { path } => {
            CodeAdapterResponse::FileBlob(provider.file_blob(&path)?)
        }
        CodeOperation::Blob { oid } => CodeAdapterResponse::Blob(provider.blob(&oid)?),
        CodeOperation::Changes { comparison } => {
            CodeAdapterResponse::Changes(provider.changes(comparison.as_deref())?)
        }
        CodeOperation::Repository { after } => {
            CodeAdapterResponse::Repository(provider.repository(after.as_deref())?)
        }
        CodeOperation::Commit { oid } => CodeAdapterResponse::Commit(provider.commit(&oid)?),
        CodeOperation::CommitDiff { oid, path } => {
            CodeAdapterResponse::CommitDiff(provider.commit_diff(&oid, &path)?)
        }
        _ => return Err("not a spec inspection operation".into()),
    })
}

pub(in crate::server) struct TextFile {
    pub text: String,
    revision: String,
    size: u64,
    pub truncated: bool,
}

impl TextFile {
    fn push(&mut self, page: FileDocument) -> Result<Option<String>, ReadError> {
        let offset = self.text.len().saturating_add(page.text.len());
        if page.revision != self.revision
            || page.size != self.size
            || page.limited
            || offset as u64 > self.size
        {
            return Err(ReadError::Changed);
        }
        match &page.next_cursor {
            Some(cursor)
                if page.truncated && !page.text.is_empty() && (offset as u64) < self.size =>
            {
                if parse_file_cursor(cursor).ok() != Some((self.revision.as_str(), offset)) {
                    return Err(ReadError::Changed);
                }
            }
            None if !page.truncated && offset as u64 == self.size => {}
            _ => return Err(ReadError::Changed),
        }
        self.text.push_str(&page.text);
        Ok(page.next_cursor)
    }
}

#[derive(Default)]
pub(in crate::server) struct ChangedPaths {
    pub head: Option<String>,
    pub paths: BTreeSet<String>,
    pub truncated: bool,
    pub no_repository: bool,
}

impl ChangedPaths {
    fn extend(&mut self, changes: ChangeList) {
        self.truncated |= changes.truncated;
        for change in changes.changes {
            if clean_path(&change.path) {
                self.paths.insert(change.path);
            }
            if let Some(old) = change.old_path.filter(|path| clean_path(path)) {
                self.paths.insert(old);
            }
        }
    }
}

fn comparison_reference(worktree: &ChangeList) -> Option<String> {
    worktree
        .default_comparison
        .clone()
        .or_else(|| select_session_base_comparison(&worktree.comparisons).map(str::to_owned))
}

pub(in crate::server) async fn changed_paths(
    reader: &Reader<'_>,
) -> Result<ChangedPaths, ReadError> {
    let worktree = match reader.changes(None).await {
        Ok(changes) => changes,
        Err(ReadError::NotRepository) => {
            return Ok(ChangedPaths {
                no_repository: true,
                ..Default::default()
            });
        }
        Err(error) => return Err(error),
    };
    let comparison = comparison_reference(&worktree);
    let committed = worktree.committed_comparisons;
    let mut result = ChangedPaths {
        head: worktree.head.clone(),
        ..Default::default()
    };
    result.extend(worktree);
    if let Some(reference) = comparison {
        let comparison = if committed {
            format!("committed:{reference}")
        } else {
            reference
        };
        let branch = reader.changes(Some(comparison)).await?;
        if branch.head != result.head {
            return Err(ReadError::Changed);
        }
        result.extend(branch);
    }
    Ok(result)
}

#[cfg(test)]
mod comparison_tests {
    use super::*;
    use cowboy::code_review::{
        CANONICAL_SESSION_BASE_REF_PREFIX, GitComparison, LEGACY_SESSION_BASE_REF_PREFIX,
    };

    fn change_list(default: Option<&str>, refs: &[String]) -> ChangeList {
        ChangeList {
            head: None,
            revision: String::new(),
            comparison: None,
            default_comparison: default.map(str::to_owned),
            committed_comparisons: false,
            fetched_at_ms: None,
            comparisons: refs
                .iter()
                .map(|reference| GitComparison {
                    reference: reference.clone(),
                    label: "session start".to_owned(),
                })
                .collect(),
            changes: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn comparison_reference_supports_canonical_legacy_and_precedence() {
        let canonical = format!("{CANONICAL_SESSION_BASE_REF_PREFIX}sess-1");
        let legacy = format!("{LEGACY_SESSION_BASE_REF_PREFIX}sess-1");
        assert_eq!(
            comparison_reference(&change_list(None, std::slice::from_ref(&canonical))),
            Some(canonical.clone())
        );
        assert_eq!(
            comparison_reference(&change_list(None, std::slice::from_ref(&legacy))),
            Some(legacy.clone())
        );
        assert_eq!(
            comparison_reference(&change_list(None, &[legacy, canonical.clone()])),
            Some(canonical)
        );
        assert_eq!(
            comparison_reference(&change_list(Some("refs/heads/main"), &[])),
            Some("refs/heads/main".to_owned())
        );
    }
}
