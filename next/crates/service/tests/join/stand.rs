//! The service of a test: a process of its own, or, in simulated time, a task
//! beside the test. Then its clients come through memory, and nothing waits.
use super::{BIN, Result};
use axum::serve::Listener;
use service::host::Config;
use std::{path::Path, pin::Pin, process::ExitStatus};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream},
    net::TcpStream,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

pub trait Bytes: AsyncRead + AsyncWrite + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Send + std::fmt::Debug> Bytes for T {}
/// One connection of a client.
pub type Wire = Pin<Box<dyn Bytes>>;

/// As much as the kernel holds for a socket at first.
const HELD: usize = 128 * 1024;

pub enum Program {
    Process(tokio::process::Child),
    Task(Task),
}
pub struct Task {
    door: mpsc::UnboundedSender<DuplexStream>,
    end: Option<oneshot::Sender<()>>,
    group: tasks::Group,
    done: JoinHandle<Result<()>>,
}

struct Door(mpsc::UnboundedReceiver<DuplexStream>);
impl Listener for Door {
    type Io = DuplexStream;
    type Addr = &'static str;
    async fn accept(&mut self) -> (DuplexStream, &'static str) {
        match self.0.recv().await {
            Some(client) => (client, "memory"),
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> std::io::Result<&'static str> {
        Ok("memory")
    }
}

pub fn simulated() -> bool {
    clock::Clock::current().is_simulated()
}

/// Makes the files of a new service, with the clock of the test.
pub fn init(binary: &Path, config: &Path) -> Result<()> {
    if simulated() {
        let config = Config::read(config)?;
        // The test waits for it like for a process.
        let made = tasks::thread(move || {
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            let runtime = runtime.enable_io().build()?;
            runtime.block_on(service::host::initialize(&config))
        });
        return made.join().expect("the first start");
    }
    let made = std::process::Command::new(binary)
        .arg("--init")
        .arg(config)
        .status()?;
    anyhow::ensure!(made.success());
    Ok(())
}

impl Task {
    pub async fn start(config: &Path, binary: &Path) -> Result<Self> {
        assert_eq!(binary, Path::new(BIN), "another build is a process");
        let config = Config::read(config)?;
        let (door, clients) = mpsc::unbounded_channel();
        let (end, ends) = oneshot::channel();
        let (open, opened) = oneshot::channel();
        let group = tasks::Group::default();
        let enter = service_mcp::host::mcp::handle;
        let work = service_core::host::serve_at(config, enter, || async {
            let _ = open.send(());
            let end = async {
                let _ = ends.await;
            };
            Ok((Door(clients), end))
        });
        let mut done = group.spawn(work);
        if opened.await.is_err() {
            (&mut done).await??;
            anyhow::bail!("no listener");
        }
        Ok(Self {
            door,
            end: Some(end),
            group,
            done,
        })
    }
}

impl Program {
    pub async fn connect(&self, addr: std::net::SocketAddr) -> Result<Wire> {
        Ok(match self {
            Self::Process(_) => Box::pin(TcpStream::connect(addr).await?),
            Self::Task(task) => {
                let (client, server) = tokio::io::duplex(HELD);
                task.door.send(server)?;
                Box::pin(client)
            }
        })
    }
    /// Ends at once. What it wrote until then is there.
    pub async fn kill(&mut self) -> Result<()> {
        match self {
            Self::Process(child) => child.kill().await?,
            Self::Task(task) => task.group.kill().await,
        }
        Ok(())
    }
    /// The order of the system to stop.
    pub fn term(&mut self) -> Result<()> {
        match self {
            Self::Process(child) => {
                let pid = child.id().expect("it runs").to_string();
                let told = std::process::Command::new("kill")
                    .args(["-TERM", &pid])
                    .status()?;
                anyhow::ensure!(told.success());
            }
            Self::Task(task) => drop(task.end.take()),
        }
        Ok(())
    }
    pub async fn wait(&mut self) -> Result<ExitStatus> {
        Ok(match self {
            Self::Process(child) => child.wait().await?,
            Self::Task(task) => {
                (&mut task.done).await??;
                // The process ends with what still runs.
                task.group.kill().await;
                ExitStatus::default()
            }
        })
    }
    pub fn id(&self) -> Option<u32> {
        match self {
            Self::Process(child) => child.id(),
            Self::Task(_) => panic!("it is no process"),
        }
    }
}
