//! A second host of the service that answers reads from a copy.
//!
//! `SERVICE_BEHIND_NODE=1 TESTS_IN_REAL_TIME=1 cargo test -p service --test host`
//! runs every other test of a whole service against a node with the service
//! behind it, each as a program of its own.
use super::*;

pub(super) fn everywhere() -> bool {
    std::env::var_os("SERVICE_BEHIND_NODE").is_some()
}

fn edit(config: &Path, to: &Path, change: impl FnOnce(&mut Value)) -> Result<()> {
    let mut settings: Value = serde_json::from_slice(&fs::read(config)?)?;
    change(&mut settings);
    Ok(fs::write(to, settings.to_string())?)
}

/// The main answers nodes.
pub(super) fn allow(config: &Path) -> Result<()> {
    edit(config, config, |c| {
        c["role"] = json!({"main":{"nodes":true}})
    })
}

pub(super) struct Node {
    pub(super) addr: SocketAddr,
    pub(super) main: SocketAddr,
    child: Program,
}

impl Node {
    /// With a directory of its own beside the one of the main.
    pub(super) async fn start(config: &Path, main: SocketAddr, name: &str) -> Result<Self> {
        let node = Self::begin(config, main, name).await?;
        awaited(async {
            while node.health().await?["copy"] != true {
                clock::sleep(Duration::from_millis(20)).await;
            }
            anyhow::Ok(())
        })
        .await?;
        Ok(node)
    }

    pub(super) async fn begin(config: &Path, main: SocketAddr, name: &str) -> Result<Self> {
        let root = config.parent().context("directory")?.join(name);
        fs::create_dir_all(&root)?;
        let credential = root.join("credential");
        if !credential.exists() {
            fs::write(&credential, admin(config, "issue", "node", name).await?)?;
        }
        let own = root.join("settings.json");
        edit(config, &own, |c| {
            c["role"] = json!({"node":{"main":format!("http://{main}"),"credential":credential,
                "shadow":name == "shadow"}});
            c["listen"] = json!(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
            c["ledger"] = json!(root.join("ledger"));
            c["signin"]["state_dir"] = json!(root.join("auth"));
        })?;
        if stand::simulated() {
            // `net` leads what it asks the main to the test.
            let task = stand::Task::start(&own, Path::new(BIN)).await?;
            return Ok(Self {
                addr: (Ipv4Addr::LOCALHOST, 0).into(),
                main,
                child: Program::Task(task),
            });
        }
        let mut child = tokio::process::Command::new(BIN)
            .arg("--config")
            .arg(&own)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .spawn()?;
        let mut lines = BufReader::new(child.stdout.take().context("output")?).lines();
        let addr = awaited(lines.next_line()).await?.context("no listener")?;
        Ok(Self {
            addr: addr.parse()?,
            main,
            child: Program::Process(child),
        })
    }

    pub(super) fn address(&self) -> stand::Address {
        self.child.address(self.addr)
    }

    pub(super) async fn kill(mut self) -> Result<()> {
        self.child.kill().await
    }

    pub(super) async fn health(&self) -> Result<Value> {
        let mut stream = self.address().connect().await?;
        let ask = format!("GET /healthz HTTP/1.1\r\nHost: {NAME}\r\nConnection: close\r\n\r\n");
        stream.write_all(ask.as_bytes()).await?;
        let mut text = String::new();
        stream.read_to_string(&mut text).await?;
        let (_, body) = text.split_once("\r\n\r\n").context("HTTP")?;
        Ok(serde_json::from_str(body)?)
    }
}
