//! Protocol-70 compatibility: use the existing Session Code reader without
//! adding a Machine operation, probing the Controller filesystem, or acquiring
//! an execution keeper.

use super::{
    CodeReadScope, CodeState, Content, Entry, File, Kind, ReadError, TREE_LIMIT, Tree, child_path,
};
use cowboy::code_adapter::{CodeAdapterResponse, CodeOperation};
use cowboy::code_review::{FILE_PAGE_BYTES, FileDocument, preview_media_type};
use matrix_server_code::server::remote_code_request;

// Text is transferred by the existing bounded Code pages. A page can end
// early at a newline, so allow two windows per full page of preview bytes.
const MAX_TEXT_PAGES: usize = 2 * (super::MAX_FILE_BYTES as usize / FILE_PAGE_BYTES) + 2;

fn require_physical_path(path: &str) -> Result<(), ReadError> {
    // LocalCodeProvider may fall back to a registered aggregate project when
    // a projects/<name>/... path isn't in the physical Session worktree. The
    // "projects" directory operation can also synthesize projected children.
    // Protocol 70 has no switch to turn off this projection, or a receipt
    // distinguishing a projected path from a real one. Refuse that namespace
    // rather than calling Code with an ambiguous path, even if a physical
    // projects directory may exist on the Machine.
    if path == "projects" || path.starts_with("projects/") {
        return Err(ReadError::RemoteProjection);
    }
    Ok(())
}

async fn request(
    state: &CodeState,
    scope: &CodeReadScope,
    operation: CodeOperation,
) -> Result<CodeAdapterResponse, String> {
    remote_code_request(state, scope, operation)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "remote Session Code route unavailable".to_owned())
}

fn read_error(error: &str) -> ReadError {
    match error {
        "file not found" | "directory not found" | "No such file or directory (os error 2)" => {
            ReadError::NotFound
        }
        "invalid path" | "invalid directory" => ReadError::InvalidPath,
        "file snapshot changed" => ReadError::Changed,
        // Transport interruptions, stale observations and unrecognized errors
        // must not appear as a deleted file or an empty directory.
        _ => ReadError::RemoteUnavailable,
    }
}

fn binary_error(error: &str) -> bool {
    matches!(error, "binary file" | "file is not UTF-8")
}

pub(super) async fn tree(
    state: &CodeState,
    scope: &CodeReadScope,
    root: String,
) -> Result<Tree, ReadError> {
    require_physical_path(&root)?;
    let page = request(
        state,
        scope,
        CodeOperation::Directory {
            path: root.clone(),
            limit: TREE_LIMIT,
        },
    )
    .await
    .map_err(|error| read_error(&error))?;
    let CodeAdapterResponse::Directory(page) = page else {
        return Err(ReadError::RemoteUnavailable);
    };
    let truncated = page.truncated || page.entries.len() > TREE_LIMIT;
    let mut entries = Vec::new();
    for item in page.entries.into_iter().take(TREE_LIMIT) {
        let Some(path) = child_path(&root, &item.name) else {
            continue;
        };
        if item.path != path || require_physical_path(&path).is_err() {
            continue;
        }
        // Directory supplies entry names and types (not resolved target
        // metadata). The Machine performs physical containment again if a
        // user opens a directory or file; we never stat remote paths here.
        let kind = if item.is_directory {
            Kind::Dir
        } else {
            Kind::File
        };
        entries.push(Entry::new(path, kind, None, None));
    }
    entries.sort_by_key(Entry::sort_key);
    Ok(Tree {
        root,
        entries,
        truncated,
        total_count: None,
    })
}

pub(super) async fn file(
    state: &CodeState,
    scope: &CodeReadScope,
    path: String,
    max_bytes: u64,
) -> Result<File, ReadError> {
    require_physical_path(&path)?;
    if preview_media_type(&path).is_some() {
        image(state, scope, path, max_bytes).await
    } else {
        text(state, scope, path, max_bytes).await
    }
}

async fn image(
    state: &CodeState,
    scope: &CodeReadScope,
    path: String,
    max_bytes: u64,
) -> Result<File, ReadError> {
    // The legacy FileRaw RPC has its own fixed read limit. The HTTP preview
    // limit is enforced here; the caller's cap cannot be sent to Protocol 70.
    let result = request(state, scope, CodeOperation::FileRaw { path: path.clone() }).await;
    let document = match result {
        Ok(CodeAdapterResponse::FileRaw(document)) => document,
        Err(error) if error == "file too large" => {
            return Ok(File::binary(Entry::new(path, Kind::File, None, None), true));
        }
        Err(error) => return Err(read_error(&error)),
        Ok(_) => return Err(ReadError::RemoteUnavailable),
    };
    if document.path != path
        || document.size != document.bytes.len() as u64
        || preview_media_type(&path) != Some(document.media_type.as_str())
    {
        return Err(ReadError::RemoteUnavailable);
    }
    let entry = Entry::new(path, Kind::File, Some(document.size), None);
    if document.size > max_bytes {
        return Ok(File::binary(entry, true));
    }
    Ok(File::bytes(entry, document.bytes))
}

/// A missing page is a known binary/invalid UTF-8 file, not a missing file.
/// FileRaw cannot read arbitrary non-image binary files on Protocol 70.
async fn text_page(
    state: &CodeState,
    scope: &CodeReadScope,
    path: &str,
    cursor: Option<String>,
) -> Result<Option<FileDocument>, ReadError> {
    match request(
        state,
        scope,
        CodeOperation::File {
            path: path.to_owned(),
            cursor,
        },
    )
    .await
    {
        Ok(CodeAdapterResponse::File(page)) => Ok(Some(page)),
        Err(error) if binary_error(&error) => Ok(None),
        Err(error) => Err(read_error(&error)),
        Ok(_) => Err(ReadError::RemoteUnavailable),
    }
}

async fn text(
    state: &CodeState,
    scope: &CodeReadScope,
    path: String,
    max_bytes: u64,
) -> Result<File, ReadError> {
    let Some(mut page) = text_page(state, scope, &path, None).await? else {
        return Ok(File::binary(
            Entry::new(path, Kind::File, None, None),
            false,
        ));
    };
    if page.path != path {
        return Err(ReadError::RemoteUnavailable);
    }
    let entry = Entry::new(path, Kind::File, Some(page.size), None);
    if page.size > max_bytes {
        return Ok(File::binary(entry, true));
    }
    let mut snapshot = TextSnapshot {
        revision: page.revision.clone(),
        size: page.size,
        text: String::with_capacity(page.size as usize),
    };
    for _ in 0..MAX_TEXT_PAGES {
        let Some(cursor) = snapshot.push(&entry.path, page)? else {
            return Ok(File {
                entry,
                truncated: false,
                content: Content::Utf8 {
                    text: snapshot.text,
                },
            });
        };
        let Some(next) = text_page(state, scope, &entry.path, Some(cursor)).await? else {
            return Ok(File::binary(entry, false));
        };
        page = next;
    }
    Err(ReadError::RemoteUnavailable)
}

struct TextSnapshot {
    revision: String,
    size: u64,
    text: String,
}

impl TextSnapshot {
    fn push(&mut self, path: &str, page: FileDocument) -> Result<Option<String>, ReadError> {
        if page.path != path || page.limited || page.text.contains('\0') {
            return Err(ReadError::RemoteUnavailable);
        }
        if page.revision != self.revision || page.size != self.size {
            return Err(ReadError::Changed);
        }
        let offset = self.text.len().saturating_add(page.text.len());
        // Never buffer more than the first observed file size (already
        // checked against max_bytes), or accept a looping/foreign cursor.
        if offset as u64 > self.size {
            return Err(ReadError::Changed);
        }
        match &page.next_cursor {
            Some(cursor)
                if page.truncated && !page.text.is_empty() && (offset as u64) < self.size =>
            {
                let (revision, next_offset) = cowboy::code_review::parse_file_cursor(cursor)
                    .map_err(|_| ReadError::RemoteUnavailable)?;
                if revision != self.revision || next_offset != offset {
                    return Err(ReadError::Changed);
                }
            }
            None if !page.truncated && offset as u64 == self.size => {}
            _ => return Err(ReadError::RemoteUnavailable),
        }
        self.text.push_str(&page.text);
        Ok(page.next_cursor)
    }
}
