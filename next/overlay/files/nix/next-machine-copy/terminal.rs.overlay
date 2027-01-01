
impl DurableStateView {
    pub(crate) async fn retire_checkout(&self, id: &str, root: &Path, source:&Path, proof:&str) -> Result<(String,bool)> {
        let broker = self.0.lock().as_ref().and_then(std::sync::Weak::upgrade).context("broker unavailable")?;
        let gate=broker.session_lifecycle_gate(id);
        let _guard=gate.lock().await;
        if broker.require_cleanup_writer(id,true).is_err() {
            return Ok(("Machine has no admitted deletion writer or durable session end.".into(),false));
        }
        let path=root.join(id);
        let busy=broker.sessions.lock().iter().any(|(key,session)| {
            key==id || Path::new(&session.cwd).starts_with(&path)
                || Path::new(&session.cwd).canonicalize().is_ok_and(|cwd|cwd.starts_with(&path))
        });
        if busy || broker.launching.lock().contains(id) || broker.workers.lock().contains_key(id) {
            return Ok(("A session or worker still uses this checkout.".into(),false))
        }
        // Check only. Do not stop a process to make the directory removable.
        if broker.args.spawn_mode!=SpawnMode::SystemdUser {return Ok(("Worker exit is unconfirmed.".into(),false))}
        let unit=worker_unit_name(&broker.args.socket,id);
        let out=Command::new("systemctl").args(["--user","show",&unit,"--property=LoadState"]).output().await?;
        let fields=String::from_utf8_lossy(&out.stdout);
        if !transient_unit_collected(&systemd_show_value(&fields,"LoadState").unwrap_or_default()) {
            return Ok(("Worker exit is unconfirmed.".into(),false))
        }
        broker.require_cleanup_writer(id,true)?;
        crate::session_workspace::reclaim::retire_checkout(root,id,source,proof).await
    }
}
