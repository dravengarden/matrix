//! One immutable public directory per service start. Only static files get
//! routes. Unknown paths still go through the application's sign-in guard.
use anyhow::{Result, ensure};
use axum::{
    Router,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use std::{collections::BTreeMap, fs, io::Read, os::unix::fs::MetadataExt, path::Path};

fn mime(name: &str) -> Option<&'static str> {
    if matches!(
        name,
        "native-release.json" | ".well-known/apple-app-site-association"
    ) {
        return Some("application/json");
    }
    Some(match name.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
struct Asset {
    mime: &'static str,
    device: u64,
    inode: u64,
}

impl Asset {
    fn read(self, path: &Path) -> Result<Vec<u8>> {
        let mut file = fs::File::open(path)?;
        let meta = file.metadata()?;
        ensure!(
            (meta.dev(), meta.ino()) == (self.device, self.inode),
            "page file replaced"
        );
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

type Files = BTreeMap<String, Asset>;

fn collect(root: &Path, dir: &str, files: &mut Files) -> Result<()> {
    for entry in fs::read_dir(root.join(dir))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name != ".well-known"
            && (name.starts_with('.')
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c)))
        {
            continue;
        }
        let relative = format!("{dir}{name}");
        let kind = entry.file_type()?;
        ensure!(!kind.is_symlink(), "unexpected link in page directory");
        if kind.is_dir()
            && (matches!(relative.as_str(), "assets" | "app-icons" | ".well-known")
                || dir.starts_with("assets/")
                || dir.starts_with("app-icons/"))
        {
            collect(root, &format!("{relative}/"), files)?;
        } else if kind.is_file()
            && let Some(content_type) = mime(&relative)
        {
            let meta = fs::File::open(entry.path())?.metadata()?;
            ensure!(meta.len() > 0, "empty page file {relative}");
            files.insert(
                relative,
                Asset {
                    mime: content_type,
                    device: meta.dev(),
                    inode: meta.ino(),
                },
            );
        }
    }
    Ok(())
}

pub(super) struct Index {
    root: std::path::PathBuf,
    files: Files,
}

pub(super) fn index(root: &Path) -> Result<Index> {
    let root = root.canonicalize()?;
    Ok(Index {
        files: files(&root)?,
        root,
    })
}

fn files(root: &Path) -> Result<Files> {
    let mut files = Files::new();
    collect(root, "", &mut files)?;
    ensure!(
        files.contains_key("index.html"),
        "missing page file index.html"
    );
    for (name, kind) in [("app.js", "text/javascript"), ("app.css", "text/css")] {
        ensure!(
            files.contains_key(name)
                || files
                    .iter()
                    .any(|(path, asset)| path.starts_with("assets/") && asset.mime == kind),
            "missing page file {name} or bundled equivalent"
        );
    }
    Ok(files)
}

pub(super) fn mount(mut router: Router, cfg: &super::Config) -> Result<Router> {
    // Mount exactly the files validated at startup. Each read still verifies
    // the open file against its registered device and inode.
    let fresh;
    let index = match &cfg.assets {
        Some(saved) if saved.root == cfg.page.canonicalize()? => saved,
        _ => {
            fresh = index(&cfg.page)?;
            &fresh
        }
    };
    for (name, &file) in &index.files {
        // The directory can include many icons and chunks. Load only the
        // requested file, using the registered path, never the request URI.
        let path = index.root.join(name);
        let asset = get(move || async move {
            let bytes = tokio::task::spawn_blocking(move || file.read(&path))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .map_err(|_| StatusCode::NOT_FOUND)?;
            Ok::<_, StatusCode>(
                (
                    [
                        (header::CONTENT_TYPE, file.mime),
                        (header::CACHE_CONTROL, "no-cache"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    bytes,
                )
                    .into_response(),
            )
        });
        if name == "index.html" {
            router = router.route("/", asset.clone());
        }
        router = router.route(&format!("/{name}"), asset);
    }
    Ok(router)
}
