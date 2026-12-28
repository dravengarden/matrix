//! Immutable, pinned public assets. Only static files get
//! routes. Unknown paths still go through the application's sign-in guard.
use anyhow::{Result, ensure};
use axum::{
    Router,
    http::{HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Read, os::unix::fs::MetadataExt, path::Path};

const HTML: &str = "text/html; charset=utf-8";

/// Hashes of the inline scripts, in the form a policy names them. Data blocks
/// count too: the page starts one of them as the script of a frame which
/// inherits this policy. Comments are skipped, as a browser does.
fn inline_scripts(html: &str) -> String {
    // Lower case for ASCII only, so every position is the same in both texts.
    let lower = html.to_ascii_lowercase();
    let mut hashes = String::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find('<') {
        at += found;
        if lower[at..].starts_with("<!--") {
            let Some(end) = lower[at..].find("-->") else {
                break;
            };
            at += end + 3;
        } else if lower[at..].starts_with("<script") {
            let Some(open) = lower[at..].find('>') else {
                break;
            };
            let body = at + open + 1;
            let Some(length) = lower[body..].find("</script") else {
                break;
            };
            let external = lower[at..body]
                .split_ascii_whitespace()
                .any(|part| part.starts_with("src="));
            if !external {
                let digest = Sha256::digest(&html.as_bytes()[body..body + length]);
                hashes += &format!(" 'sha256-{}'", STANDARD.encode(digest));
            }
            at = body + length;
        } else {
            at += 1;
        }
    }
    hashes
}

/// What a page may do. It is made from the very bytes of the answer, so a new
/// page needs no new service.
/// - Styles are inline because the editor, diagrams and components add them.
/// - Pictures have no foreign source: the text of a conversation can name one,
///   and loading it would already send something out.
/// - `ipc:` is how the native shells talk to the page.
fn policy(html: &[u8]) -> Result<HeaderValue> {
    let scripts = inline_scripts(std::str::from_utf8(html)?);
    Ok(HeaderValue::try_from(format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'{scripts}; \
         style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
         font-src 'self' data:; media-src 'self' data: blob:; \
         connect-src 'self' ipc: http://ipc.localhost; worker-src 'self' blob:; \
         object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    ))?)
}

fn mime(name: &str) -> Option<&'static str> {
    if matches!(
        name,
        "native-release.json" | ".well-known/apple-app-site-association"
    ) {
        return Some("application/json");
    }
    Some(match name.rsplit_once('.')?.1 {
        "html" => HTML,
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
    cache: &'static str,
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

fn collect(root: &Path, dir: &str, files: &mut Files, archived: bool) -> Result<()> {
    for entry in fs::read_dir(root.join(dir))? {
        let result = (|| -> Result<()> {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Ok(());
            };
            if name != ".well-known"
                && (name.starts_with('.')
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c)))
            {
                return Ok(());
            }
            let relative = format!("{dir}{name}");
            let kind = entry.file_type()?;
            ensure!(!kind.is_symlink(), "unexpected link in page directory");
            if kind.is_dir()
                && (matches!(relative.as_str(), "assets" | "app-icons" | ".well-known")
                    || dir.starts_with("assets/")
                    || dir.starts_with("app-icons/"))
            {
                collect(root, &format!("{relative}/"), files, archived)?;
            } else if kind.is_file()
                && let Some(content_type) = mime(&relative)
            {
                let meta = fs::File::open(entry.path())?.metadata()?;
                ensure!(meta.len() > 0, "empty page file {relative}");
                files.insert(
                    relative,
                    Asset {
                        mime: content_type,
                        cache: if dir.starts_with("assets/") {
                            "public, max-age=31536000, immutable"
                        } else {
                            "no-cache"
                        },
                        device: meta.dev(),
                        inode: meta.ino(),
                    },
                );
            }
            Ok(())
        })();
        if archived && let Err(error) = &result {
            eprintln!("skipping archived chunk in {dir}: {error}");
        } else {
            result?;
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
    collect(root, "", &mut files, false)?;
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

pub(super) fn mount(router: Router, cfg: &super::Config) -> Result<Router> {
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
    mount_index(router, index)
}

fn mount_index(mut router: Router, index: &Index) -> Result<Router> {
    for (name, &file) in &index.files {
        // The directory can include many icons and chunks. Load only the
        // requested file, using the registered path, never the request URI.
        let path = index.root.join(name);
        let asset = get(move || async move { answer(file, path).await });
        if name == "index.html" {
            router = router.route("/", asset.clone());
        }
        router = router.route(&format!("/{name}"), asset);
    }
    Ok(with_missing_assets(router))
}

fn with_missing_assets(router: Router) -> Router {
    // A part of an earlier release is gone, whoever asks. It is not a sign-in matter.
    router.route("/assets/{*gone}", get(|| async { StatusCode::NOT_FOUND }))
}

async fn answer(
    file: Asset,
    path: std::path::PathBuf,
) -> Result<axum::response::Response, StatusCode> {
    let (bytes, policy) = tokio::task::spawn_blocking(move || {
        let bytes = file.read(&path).map_err(|_| StatusCode::NOT_FOUND)?;
        // Without its policy a page is not sent at all.
        let policy = (file.mime == HTML)
            .then(|| policy(&bytes))
            .transpose()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_, StatusCode>((bytes, policy))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    let mut response = (
        [
            (header::CONTENT_TYPE, file.mime),
            (header::CACHE_CONTROL, file.cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response();
    if let Some(policy) = policy {
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    Ok::<_, StatusCode>(response)
}

type Routes = BTreeMap<String, (std::path::PathBuf, Asset)>;
#[derive(Clone)]
pub(super) struct Pages(tokio::sync::watch::Sender<std::sync::Arc<Routes>>);

impl Pages {
    pub(super) fn new() -> Self {
        Self(tokio::sync::watch::channel(Default::default()).0)
    }

    pub(super) fn mount(&self, router: Router) -> Router {
        let current = self.clone();
        with_missing_assets(router).layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let name = match req.uri().path() {
                    "/" => "index.html",
                    s => s.strip_prefix('/').unwrap_or(""),
                };
                let found = current.0.borrow().get(name).cloned();
                async move {
                    if let Some((path, file)) = found {
                        if !matches!(
                            *req.method(),
                            axum::http::Method::GET | axum::http::Method::HEAD
                        ) {
                            return StatusCode::METHOD_NOT_ALLOWED.into_response();
                        }
                        let mut response = answer(file, path).await.into_response();
                        if req.method() == axum::http::Method::HEAD {
                            *response.body_mut() = axum::body::Body::empty();
                        }
                        return response;
                    }
                    next.run(req).await
                }
            },
        ))
    }

    pub(super) async fn publish(
        &self,
        path: std::path::PathBuf,
        archive: std::path::PathBuf,
    ) -> Result<()> {
        let files = tokio::task::spawn_blocking(move || -> Result<_> {
            let index = index(&path)?;
            policy(&index.files["index.html"].read(&index.root.join("index.html"))?)?;
            let mut next = BTreeMap::new();
            {
                let mut chunks = Files::new();
                if let Err(error) = collect(&archive, "assets/", &mut chunks, true) {
                    eprintln!("skipping archived chunks: {error}");
                }
                for (name, file) in chunks {
                    next.insert(name.clone(), (archive.join(name), file));
                }
            }
            for (name, file) in index.files {
                next.insert(name.clone(), (index.root.join(name), file));
            }
            Ok(next)
        })
        .await??;
        self.0.send_replace(std::sync::Arc::new(files));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn every_html_answer_carries_the_policy_of_its_own_scripts() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("app-icons"))?;
        for (name, text) in [
            (
                "index.html",
                "<!doctype html><!-- <script>no()</script> --><script>if (a<b) go(\"<script>\")</script>\
                 <script\n src=\"/app.js\"></script><script type=\"text/plain\" id=\"x\">É()</script>",
            ),
            ("app-icons/install.html", "<SCRIPT>other()</SCRIPT>"),
            ("app.js", "go()"),
            ("app.css", "a{}"),
        ] {
            fs::write(root.join(name), text)?;
        }
        let router = mount_index(Router::new(), &index(root)?)?;
        let ask = async |path: &str| {
            let request = Request::get(path).body(Body::empty())?;
            anyhow::Ok(router.clone().oneshot(request).await?.headers().clone())
        };
        let hash = |text: &str| format!(" 'sha256-{}'", STANDARD.encode(Sha256::digest(text)));
        let first = hash("if (a<b) go(\"<script>\")") + &hash("É()");
        for (path, scripts) in [
            ("/", first.clone()),
            ("/index.html", first),
            ("/app-icons/install.html", hash("other()")),
        ] {
            let headers = ask(path).await?;
            assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY", "{path}");
            let policy = headers[header::CONTENT_SECURITY_POLICY].to_str()?;
            for part in [
                &*format!("script-src 'self' 'wasm-unsafe-eval'{scripts};"),
                "img-src 'self' data: blob:;",
                "connect-src 'self' ipc:",
                "frame-ancestors 'none'",
            ] {
                assert!(policy.contains(part), "{path}: {part} in {policy}");
            }
        }
        assert!(
            !ask("/app.js")
                .await?
                .contains_key(header::CONTENT_SECURITY_POLICY)
        );
        fs::create_dir(root.join("assets"))?;
        fs::write(root.join("assets/part-1a2b3c4d.js"), "go()")?;
        let router = mount_index(
            Router::new().fallback(|| async { StatusCode::UNAUTHORIZED }),
            &index(root)?,
        )?;
        for (path, status) in [
            ("/assets/part-1a2b3c4d.js", StatusCode::OK),
            ("/assets/part-gone.js", StatusCode::NOT_FOUND),
            ("/elsewhere", StatusCode::UNAUTHORIZED),
        ] {
            let answer = router
                .clone()
                .oneshot(Request::get(path).body(Body::empty())?)
                .await?;
            assert_eq!(answer.status(), status, "{path}");
            if status == StatusCode::OK {
                assert!(
                    answer.headers()[header::CACHE_CONTROL]
                        .to_str()?
                        .contains("immutable")
                );
            }
        }
        Ok(())
    }
}
