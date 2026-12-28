//! The gate owns immutable directories and the boot selection. No path or
//! policy is accepted from a caller. Only the local superuser can publish.
use super::{Config, config::Plugin, page};
use anyhow::{Context, Result, ensure};
use axum::Router;
use pack_host::Catalog;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::watch,
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    page: Option<String>,
    pack: Option<String>,
    digest: Option<String>,
    operation: Option<String>,
}

pub(super) struct Updates {
    root: PathBuf,
    base: String,
    original: PathBuf,
    plugin: Plugin,
    catalog: Arc<Catalog>,
    pages: page::Pages,
    current: Option<Selection>,
}

impl Updates {
    async fn apply(&mut self, next: Selection) -> Result<()> {
        for id in [&next.page, &next.pack, &next.digest, &next.operation]
            .into_iter()
            .flatten()
        {
            ensure!(
                id.len() == 64
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')),
                "invalid update"
            );
        }
        ensure!(
            next.digest.is_some() == next.pack.is_some(),
            "missing digest"
        );
        let directory = |id: &String| self.root.join(id).join("payload");
        let path = next.pack.as_ref().map(directory);
        let pack = path.as_deref().zip(next.digest.as_deref());
        let page_changed = self
            .current
            .as_ref()
            .is_none_or(|old| old.page != next.page);
        if let Some(old) = &self.current {
            ensure!(
                !page_changed || (old.pack == next.pack && old.digest == next.digest),
                "only one component may change"
            );
        }
        self.plugin.switch(&self.catalog, pack).await?;
        if page_changed {
            let path = next
                .page
                .as_ref()
                .map(directory)
                .unwrap_or_else(|| self.original.clone());
            self.pages.publish(path, self.root.join("chunks")).await?;
        }
        self.current = Some(next);
        Ok(())
    }

    async fn request(&mut self, peer: &mut UnixStream) -> Result<()> {
        ensure!(peer.peer_cred()?.uid() == 0, "not gate");
        let mut data = Vec::new();
        peer.take(1025).read_to_end(&mut data).await?;
        ensure!(data.len() <= 1024, "too large");
        let (base, next): (String, Selection) = serde_json::from_slice(&data)?;
        ensure!(base == self.base, "different release");
        self.apply(next).await
    }
}

pub(super) async fn prepare(cfg: &Config, catalog: Arc<Catalog>) -> Result<Option<Updates>> {
    let Some(root) = cfg.component_updates.clone() else {
        return Ok(None);
    };
    ensure!(root.is_absolute(), "absolute component directory required");
    let base = format!(
        "{:x}",
        Sha256::digest(cfg.page.as_os_str().as_encoded_bytes())
    );
    let saved = root.join(format!("{base}.json"));
    let selection = if saved.try_exists()? {
        serde_json::from_slice(&fs::read(saved)?)?
    } else {
        Selection::default()
    };
    let pages = page::Pages::new();
    let mut updates = Updates {
        root,
        base,
        original: cfg.page.clone(),
        plugin: cfg.session_plugin(catalog.pin("session")?.digest())?,
        catalog,
        pages,
        current: None,
    };
    updates.apply(selection).await?;
    Ok(Some(updates))
}

pub(super) fn mount(
    router: Router,
    cfg: &Config,
    selection: Option<Updates>,
    mut stop: watch::Receiver<bool>,
) -> Result<Router> {
    let Some(mut updates) = selection else {
        return page::mount(router, cfg);
    };
    let router = updates.pages.mount(router);
    let socket = cfg
        .ledger
        .parent()
        .context("missing state directory")?
        .join("component.sock");
    if let Ok(meta) = socket.symlink_metadata() {
        ensure!(
            meta.file_type().is_socket()
                && matches!(std::os::unix::net::UnixStream::connect(&socket),Err(e) if e.kind()==std::io::ErrorKind::ConnectionRefused),
            "component socket occupied"
        );
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _=stop.changed()=>return,
                accepted=listener.accept()=>{
                    let Ok((mut peer,_))=accepted else {return};
                    let ok=matches!(tokio::time::timeout(Duration::from_secs(30),updates.request(&mut peer)).await,Ok(Ok(())));
                    let _=peer.write_all(if ok {b"ok"}else{b"no"}).await;
                }
            }
        }
    });
    Ok(router)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replacing_page_preserves_chunks_and_failed_candidate_leaves_old_routes() -> Result<()>
    {
        use axum::{
            body::{Body, to_bytes},
            http::Request,
        };
        use tower::ServiceExt;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let pages = page::Pages::new();
        let router = pages.mount(Router::new().fallback(|| async { "private" }));
        let read = async |path: &str| {
            let response = router
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            to_bytes(response.into_body(), 1024).await.unwrap()
        };
        let archive = root.join("chunks");
        for label in ["one", "two"] {
            let dir = root.join(label);
            fs::create_dir_all(dir.join("assets"))?;
            fs::write(dir.join("index.html"), label)?;
            fs::write(dir.join("app.css"), "css")?;
            fs::write(dir.join(format!("assets/{label}.js")), label)?;
            pages.publish(dir, archive.clone()).await?;
            assert_eq!(read("/").await, label);
            fs::create_dir_all(archive.join("assets"))?;
            fs::write(archive.join(format!("assets/{label}.js")), label)?;
        }
        assert!(pages.publish(root.to_owned(), archive).await.is_err());
        assert_eq!(read("/").await, "two");
        assert_eq!(read("/assets/one.js").await, "one");
        assert_eq!(read("/assets/two.js").await, "two");
        assert_eq!(read("/missing").await, "private");
        for path in ["/", "/assets/one.js", "/assets/two.js", "/assets/gone.js"] {
            let response = router
                .clone()
                .oneshot(Request::get(path).body(Body::empty())?)
                .await?;
            if path == "/assets/gone.js" {
                assert_eq!(response.status(), 404);
            } else {
                let cache = &response.headers()["cache-control"];
                if path == "/" {
                    assert_eq!(cache, "no-cache");
                } else {
                    assert!(cache.to_str()?.contains("immutable"), "{path}");
                }
            }
        }
        Ok(())
    }
}
