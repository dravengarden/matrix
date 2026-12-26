//! Real isolated workers, one synthetic visibility scope. No route is registered
//! on a Controller. All test requests use the package 1 stateless /view format.
use super::*;
use matrix_codeact_runtime::bluegreen_pool::{
    PoolGenerationSpec, PoolSupervisor, SystemMultithreadProbe, SystemWorkerdSpawner,
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Handle, Runtime},
    time::timeout,
};

struct Workers {
    runtime: Handle,
    spawner: Arc<SystemWorkerdSpawner>,
}

struct View {
    runtime: Handle,
    spawner: Arc<SystemWorkerdSpawner>,
    pool: Arc<PoolSupervisor<Arc<SystemWorkerdSpawner>>>,
}

impl Drop for View {
    fn drop(&mut self) {
        // The last Arc goes away only after every reader has finished.
        self.runtime.block_on(self.pool.shutdown()).unwrap();
    }
}

impl View {
    fn request(&self, facts: &str) -> Result<String> {
        self.runtime.block_on(timeout_request(self, facts))
    }
}

async fn timeout_request(view: &View, facts: &str) -> Result<String> {
    timeout(Duration::from_secs(10), async {
        let lease = view.pool.acquire()?;
        let mut stream = view.spawner.connect_instance(lease.instance()).await?;
        let body = format!(r#"{{"nowMs":0,"facts":{facts}}}"#);
        let request = format!(
            "POST /view HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
        stream.write_all(request.as_bytes()).await?;
        let mut response = String::new();
        stream.take(4096).read_to_string(&mut response).await?;
        let (header, text) = response.split_once("\r\n\r\n").ok_or_else(||anyhow::anyhow!("missing response"))?;
        ensure!(header.starts_with("HTTP/1.1 200 "), "view failed");
        Ok(text.to_owned())
    }).await?
}

impl Prepare for Workers {
    type View = View;
    fn prepare(&self, pack: &ActorPackArtifact) -> Result<View> {
        let spawner = self.spawner.clone();
        let pool = PoolSupervisor::new(spawner.clone(), pack.memory_mb);
        let spec = PoolGenerationSpec {
            generation_id: pack.generation_id.clone(),
            bundle_cas_digest: hex_sha256(pack.module_source.as_bytes()),
            skills_manifest_cas_digest: hex_sha256(pack.skills_manifest.as_bytes()),
            mcp_bindings_cas_digest: hex_sha256(pack.mcp_bindings.as_bytes()),
            memory_mb: pack.memory_mb,
            drain_timeout: Duration::from_secs(5),
            preflight_timeout: Duration::from_secs(10),
            extra_args: vec![],
        };
        self.runtime.block_on(spawner.register_worker(
            spec.bundle_cas_digest.clone(),
            pack.module_source.clone(),
            pack.memory_mb,
        ))?;
        let launch = self.runtime.block_on(pool.swap_to_candidate(spec));
        spawner.unregister_worker(&pack.generation_id, pack.memory_mb);
        launch?;
        let view = View {
            runtime: self.runtime.clone(),
            spawner,
            pool,
        };
        ensure!(
            view.request("[]")? == r#"{"labels":[]}"#,
            "fixed view sample failed"
        );
        Ok(view)
    }
}

fn check(view: &View, number: u64) -> Result<()> {
    let answer = view.request(r#"[{"label":"test"}]"#)?;
    ensure!(
        answer == format!(r#"{{"labels":["test-{number}"]}}"#),
        "wrong view response"
    );
    Ok(())
}

#[test]
fn twenty_switches_and_five_rollbacks_under_load() -> Result<()> {
    let runtime = Runtime::new()?;
    let binary = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("workerd"))
        .find(|p| p.is_file())
        .expect("pinned workerd");
    let probe = runtime.block_on(SystemMultithreadProbe::new(binary))?;
    let spawner = Arc::new(SystemWorkerdSpawner::new(probe, Default::default()));
    let workers = || Workers {
        runtime: runtime.handle().clone(),
        spawner: spawner.clone(),
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("view");
    let signer = key();
    let mut home = Home::create(&path, policy(&signer), workers(), release(&signer, 1))?;
    let mut bad = artifact(2);
    let source = "export default {fetch(){return new Response('ok')}}";
    bad["module_source"] = json!(source);
    bad["generation_id"] = json!(hex_sha256(source.as_bytes()));
    let failed = home.switch(Change::Forward(signed(&signer, 2, bad, CONTRACT)), |_| {});
    assert_eq!(failed.unwrap_err().to_string(), "fixed view sample failed");
    assert_eq!(home.journal.record()?.generation, 1);
    let running = AtomicBool::new(true);
    thread::scope(|scope| -> Result<()> {
        let route = home.active.clone();
        let flag = &running;
        let reader = scope.spawn(move || -> Result<usize> {
            let mut count = 0;
            while flag.load(Ordering::Acquire) {
                let lease = route.read().clone();
                check(&lease.view, lease.number)?;
                count += 1;
                thread::sleep(Duration::from_millis(1));
            }
            Ok(count)
        });
        let result = (|| -> Result<()> {
            for n in 2..=21 {
                let old = home.active.read().clone();
                home.switch(Change::Forward(release(&signer, n)), |_| {})?;
                check(&old.view, old.number)?;
                check(&home.active.read().view, n)?;
                if (n - 1) % 4 == 0 {
                    home.switch(Change::Previous, |_| {})?;
                    check(&home.active.read().view, old.number)?;
                }
            }
            Ok(())
        })();
        running.store(false, Ordering::Release);
        let served = reader.join().unwrap()?;
        result?;
        assert!(served >= 25, "only {served} concurrent views");
        Ok(())
    })?;
    assert_eq!(home.active.read().generation, 26);
    drop(home);
    let restored = Home::open(&path, policy(&signer), workers())?;
    assert_eq!(restored.active.read().generation, 26);
    check(&restored.active.read().view, 20)?;
    drop(restored);
    let old = journal::Journal::open(&path)?;
    check(&old.previous_host(&policy(&signer), &workers())?, 1)?;
    Ok(())
}
