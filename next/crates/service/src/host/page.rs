//! Immutable, pinned public assets. Only static files get
//! routes. Unknown paths still go through the application's sign-in guard.
use anyhow::{Result, ensure};
use axum::{
    Router,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Read, os::unix::fs::MetadataExt, path::Path};

const HTML: &str = "text/html; charset=utf-8";
/// The digests of all kept files. The page names only its own.
const BUNDLE_LIST: &str = "bundle-hashes.json";
/// Program files as they were packed at build time, with their digests. A page
/// without them is served plain.
const PACKED: &str = "packed";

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

// Only the installed worker fetches foreign bytes. Keep script, font and
// style URLs local even on pages with a second download origin.
fn bundle_source(origin: &str) -> Result<String> {
    let uri = origin.parse::<axum::http::Uri>()?;
    ensure!(
        uri.scheme_str() == Some("https")
            && uri.authority().is_some_and(|a| {
                a.as_str()
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
                    && origin == format!("https://{a}")
            }),
        "invalid bundle origin"
    );
    Ok(format!(" {origin}"))
}

fn worker_policy(bytes: &[u8]) -> Result<Option<HeaderValue>> {
    let Some(rest) = bytes.strip_prefix(b"// bundle ") else {
        return Ok(None);
    };
    let origin = std::str::from_utf8(rest)?.lines().next().unwrap_or("");
    let source = bundle_source(origin)?;
    Ok(Some(HeaderValue::try_from(format!(
        "connect-src 'self'{source}"
    ))?))
}

/// What a page may do. It is made from the very bytes of the answer, so a new
/// page needs no new service.
/// - Styles are inline because the editor, diagrams and components add them.
/// - Pictures have no foreign source: the text of a conversation can name one,
///   and loading it would already send something out.
/// - `ipc:` is how the native shells talk to the page.
fn policy(html: &[u8]) -> Result<HeaderValue> {
    let html = std::str::from_utf8(html)?;
    let scripts = inline_scripts(html);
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
        "native-release.json" | BUNDLE_LIST | ".well-known/apple-app-site-association"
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
    digest: Option<[u8; 32]>,
    packed: Option<[u8; 32]>,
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
        if let Some(expected) = self.digest {
            ensure!(
                <[u8; 32]>::from(Sha256::digest(&bytes)) == expected,
                "page digest mismatch"
            );
        }
        Ok(bytes)
    }

    /// The packed form of this file, or nothing unless it is exactly the one
    /// this release came with. The plain file is always there.
    fn read_packed(self, path: &Path) -> Option<Vec<u8>> {
        let expected = self.packed?;
        let name = path.file_name()?.to_str()?;
        let root = path.parent()?.parent()?;
        let bytes = fs::read(root.join(PACKED).join(format!("{name}.br"))).ok()?;
        (<[u8; 32]>::from(Sha256::digest(&bytes)) == expected).then_some(bytes)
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
                        digest: None,
                        packed: None,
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
    bind_digests(root, &mut files)?;
    bind_packed(root, &mut files)?;
    Ok(files)
}

fn bind_packed(root: &Path, files: &mut Files) -> Result<()> {
    let list = root.join(PACKED).join("hashes.json");
    if !list.is_file() {
        return Ok(());
    }
    let hashes: BTreeMap<String, String> = serde_json::from_slice(&fs::read(list)?)?;
    for (name, digest) in hashes {
        let file = name
            .strip_suffix(".br")
            .and_then(|name| files.get_mut(&format!("assets/{name}")))
            .ok_or_else(|| anyhow::anyhow!("unexpected packed file {name}"))?;
        file.packed = Some(
            STANDARD
                .decode(digest)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid packed digest for {name}"))?,
        );
    }
    Ok(())
}

// Before the worker has control, a transitive module can come straight
// from the service. Apply the same release hashes on that path as well.
fn bind_digests(root: &Path, files: &mut Files) -> Result<()> {
    let bytes = files["index.html"].read(&root.join("index.html"))?;
    let html = std::str::from_utf8(&bytes)?;
    if !html.contains(r#"<meta name="matrix-bundle" "#) {
        return Ok(());
    }
    let block = html
        .split_once(r#"<script type="application/json" id="bundle-hashes">"#)
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(json, _)| json)
        .ok_or_else(|| anyhow::anyhow!("missing bundle manifest"))?;
    let mut hashes: BTreeMap<String, String> = serde_json::from_str(block)?;
    // Pages before this list name every file themselves.
    if let Some(list) = files.get(BUNDLE_LIST) {
        let all: BTreeMap<String, String> =
            serde_json::from_slice(&list.read(&root.join(BUNDLE_LIST))?)?;
        ensure!(
            hashes
                .iter()
                .all(|(name, digest)| all.get(name) == Some(digest)),
            "the page and its bundle list differ"
        );
        hashes = all;
    }
    for (name, file) in files {
        if name.starts_with("assets/") {
            let expected = hashes
                .remove(&format!("/{name}"))
                .ok_or_else(|| anyhow::anyhow!("missing bundle digest for {name}"))?;
            file.digest = Some(
                STANDARD
                    .decode(expected)?
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("invalid bundle digest for {name}"))?,
            );
        }
    }
    ensure!(hashes.is_empty(), "unexpected bundle digest");
    Ok(())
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
        let asset = get(move |asked: HeaderMap| async move { answer(file, path, asked).await });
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

/// Whether the browser holds exactly these bytes. The edge marks its packed
/// form inside the quotes and takes the mark off again.
fn held(asked: &HeaderMap, tag: &str) -> bool {
    asked
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| {
            let v = v.trim();
            v.strip_prefix("W/").unwrap_or(v) == tag
        })
}

/// Whether the browser reads files packed with Brotli.
fn reads_packed(asked: &HeaderMap) -> bool {
    asked
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|part| {
            let mut part = part.split(';').map(str::trim);
            part.next().is_some_and(|n| n.eq_ignore_ascii_case("br"))
                && !part.any(|q| matches!(q, "q=0" | "q=0.0" | "q=0.00" | "q=0.000"))
        })
}

async fn answer(
    file: Asset,
    path: std::path::PathBuf,
    asked: HeaderMap,
) -> Result<axum::response::Response, StatusCode> {
    let wanted = file.packed.is_some() && reads_packed(&asked);
    let (bytes, packed, policy) = tokio::task::spawn_blocking(move || {
        if wanted && let Some(bytes) = file.read_packed(&path) {
            return Ok((bytes, true, None));
        }
        let bytes = file.read(&path).map_err(|_| StatusCode::NOT_FOUND)?;
        // Without its policy a page is not sent at all.
        let policy = if path.ends_with("sw.js") {
            worker_policy(&bytes)
        } else {
            (file.mime == HTML).then(|| policy(&bytes)).transpose()
        }
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_, StatusCode>((bytes, false, policy))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    // Asked for again at every start. The names of the others hold a digest.
    let tag = (file.cache == "no-cache").then(|| format!("\"{:x}\"", Sha256::digest(&bytes)));
    let same = tag.as_deref().is_some_and(|tag| held(&asked, tag));
    let mut response = (
        if same {
            StatusCode::NOT_MODIFIED
        } else {
            StatusCode::OK
        },
        [
            (header::CONTENT_TYPE, file.mime),
            (header::CACHE_CONTROL, file.cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        if same { Vec::new() } else { bytes },
    )
        .into_response();
    if file.packed.is_some() {
        let headers = response.headers_mut();
        headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        if packed {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("br"));
        }
    }
    if let Some(tag) = tag {
        let tag = HeaderValue::try_from(tag).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        response.headers_mut().insert(header::ETAG, tag);
    }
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
                        let mut response = answer(file, path, req.headers().clone())
                            .await
                            .into_response();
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

    #[test]
    fn only_connect_to_one_bundle_origin() -> Result<()> {
        let marker = br#"<meta name="matrix-bundle" content="https://files.test">"#;
        let old = policy(b"")?;
        // Only the worker needs the second origin, never the page itself.
        assert_eq!(policy(marker)?, old);
        assert!(worker_policy(b"// ordinary")?.is_none());
        assert_eq!(
            worker_policy(b"// bundle https://files.test\ncode")?.unwrap(),
            "connect-src 'self' https://files.test"
        );
        for invalid in [
            "http://a",
            "https://*.test",
            "https://a; img-src *",
            "https://a/b",
        ] {
            assert!(bundle_source(invalid).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn direct_asset_reads_require_the_release_digest() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("assets"))?;
        fs::write(root.join("app.css"), "a{}")?;
        let file = root.join("assets/part-12345678.js");
        fs::write(&file, "good")?;
        let marker = r#"<meta name="matrix-bundle" content="https://files.test">"#;
        let shell = root.join("index.html");
        fs::write(&shell, marker)?;
        assert!(index(root).is_err());
        let render = |json: &str| {
            format!(r#"{marker}<script type="application/json" id="bundle-hashes">{json}</script>"#)
        };
        fs::write(&shell, render("{}"))?;
        assert!(index(root).is_err());
        let digest = STANDARD.encode(Sha256::digest(b"good"));
        let manifest = serde_json::json!({"/assets/part-12345678.js": digest});
        fs::write(&shell, render(&manifest.to_string()))?;
        let router = mount_index(Router::new(), &index(root)?)?;
        for (bytes, expected) in [("good", StatusCode::OK), ("evil", StatusCode::NOT_FOUND)] {
            fs::write(&file, bytes)?;
            let request = Request::get("/assets/part-12345678.js").body(Body::empty())?;
            assert_eq!(router.clone().oneshot(request).await?.status(), expected);
        }
        // A page that names only its own files, with the list beside it.
        fs::write(&file, "good")?;
        fs::write(root.join("assets/kept-12345678.js"), "kept")?;
        assert!(index(root).is_err());
        let list = root.join(BUNDLE_LIST);
        let kept = STANDARD.encode(Sha256::digest(b"kept"));
        let mut all = manifest.clone();
        all["/assets/kept-12345678.js"] = kept.into();
        fs::write(&list, all.to_string())?;
        let router = mount_index(Router::new(), &index(root)?)?;
        for path in ["/assets/kept-12345678.js", "/bundle-hashes.json"] {
            let request = Request::get(path).body(Body::empty())?;
            assert_eq!(
                router.clone().oneshot(request).await?.status(),
                StatusCode::OK
            );
        }
        // The two never disagree, and the list names every file.
        for bad in [
            serde_json::json!({"/assets/part-12345678.js": "x", "/assets/kept-12345678.js": "x"}),
            manifest,
        ] {
            fs::write(&list, bad.to_string())?;
            assert!(index(root).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_program_file_goes_out_as_it_was_packed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("assets"))?;
        fs::create_dir(root.join(PACKED))?;
        for (name, text) in [
            ("index.html", "<script>go()</script>"),
            ("app.css", "a{}"),
            ("assets/part-12345678.js", "plain"),
            ("packed/part-12345678.js.br", "packed"),
        ] {
            fs::write(root.join(name), text)?;
        }
        let list = root.join("packed/hashes.json");
        let digest = STANDARD.encode(Sha256::digest(b"packed"));
        fs::write(
            &list,
            serde_json::json!({"part-12345678.js.br": digest}).to_string(),
        )?;
        let router = mount_index(Router::new(), &index(root)?)?;
        let ask = async |coding: &str| {
            let request = Request::get("/assets/part-12345678.js")
                .header(header::ACCEPT_ENCODING, coding)
                .body(Body::empty())?;
            let (parts, body) = router.clone().oneshot(request).await?.into_parts();
            assert_eq!(parts.headers[header::VARY], "Accept-Encoding");
            assert_eq!(parts.headers[header::CONTENT_TYPE], "text/javascript");
            let coding = parts.headers.get(header::CONTENT_ENCODING).cloned();
            anyhow::Ok((
                axum::body::to_bytes(body, usize::MAX).await?,
                coding.is_some(),
            ))
        };
        for (coding, expected) in [
            ("gzip, deflate, br", ("packed".into(), true)),
            ("br;q=0, gzip", ("plain".into(), false)),
            ("gzip", ("plain".into(), false)),
        ] {
            assert_eq!(ask(coding).await?, expected, "{coding}");
        }
        // A packed file that is not the one of this release is left alone.
        fs::write(root.join("packed/part-12345678.js.br"), "other")?;
        assert_eq!(ask("br").await?, ("plain".into(), false));
        // It is not a public address of its own, and names no other file.
        let own = Request::get("/packed/part-12345678.js.br").body(Body::empty())?;
        assert_eq!(router.oneshot(own).await?.status(), StatusCode::NOT_FOUND);
        fs::write(
            &list,
            serde_json::json!({"gone-12345678.js.br": digest}).to_string(),
        )?;
        assert!(index(root).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_page_the_browser_holds_costs_no_bytes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("assets"))?;
        for (name, text) in [
            ("index.html", "<script>go()</script>"),
            ("sw.js", "work()"),
            ("app.css", "a{}"),
            ("assets/part-12345678.js", "part()"),
        ] {
            fs::write(root.join(name), text)?;
        }
        let router = mount_index(Router::new(), &index(root)?)?;
        let ask = async |path: &str, held: &str| {
            let request = Request::get(path)
                .header(header::IF_NONE_MATCH, held)
                .body(Body::empty())?;
            let answer = router.clone().oneshot(request).await?;
            let (parts, body) = answer.into_parts();
            let bytes = axum::body::to_bytes(body, usize::MAX).await?;
            anyhow::Ok((parts, bytes.len()))
        };
        for path in ["/", "/sw.js"] {
            let (first, size) = ask(path, "\"other\"").await?;
            assert!(first.status == StatusCode::OK && size > 0);
            let tag = first.headers[header::ETAG].to_str()?;
            for held in [tag.to_owned(), format!("\"x\", W/{tag}")] {
                let (again, size) = ask(path, &held).await?;
                assert_eq!((again.status, size), (StatusCode::NOT_MODIFIED, 0));
                // The browser keeps the page with the headers of this answer.
                assert_eq!(
                    again.headers.get(header::CONTENT_SECURITY_POLICY),
                    first.headers.get(header::CONTENT_SECURITY_POLICY)
                );
                assert_eq!(again.headers[header::CACHE_CONTROL], "no-cache");
            }
            // Another release is sent whole.
            fs::write(
                root.join(if path == "/" { "index.html" } else { "sw.js" }),
                "new",
            )?;
            assert_eq!(ask(path, tag).await?.0.status, StatusCode::OK);
        }
        let (asset, _) = ask("/assets/part-12345678.js", "\"x\"").await?;
        assert!(!asset.headers.contains_key(header::ETAG));
        Ok(())
    }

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
