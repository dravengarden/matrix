//! The service of a test: a process of its own, or, in simulated time, a task
//! beside the test. Then its clients come through memory, and nothing waits.
use super::{BIN, Result};
use axum::serve::Listener;
use futures_util::FutureExt;
use service::host::Config;
use std::{
    path::Path,
    pin::Pin,
    process::ExitStatus,
    task::{Context, Poll, ready},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf},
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

/// Every other task of the program does so many steps. Time stands still
/// meanwhile, so a kill in the middle of some work is counted in these.
pub async fn steps(number: u32) {
    for _ in 0..number {
        tokio::task::yield_now().await;
    }
}

/// Makes the files of a new service, with the clock of the test.
pub fn init(binary: &Path, config: &Path) -> Result<()> {
    if simulated() {
        let config = Config::read(config)?;
        // The start that follows checks the Packs.
        let made = service_core::host::initialize_with(&config, std::future::ready(Ok(())));
        return made.now_or_never().expect("nothing to wait for");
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

impl Drop for Task {
    fn drop(&mut self) {
        self.group.abort();
    }
}

/// Where a client connects, also one that outlives a borrow of the service.
#[derive(Clone)]
pub enum Address {
    Socket(std::net::SocketAddr),
    Memory(mpsc::UnboundedSender<DuplexStream>),
}
impl Address {
    pub async fn connect(&self) -> Result<Wire> {
        Ok(match self {
            Self::Socket(addr) => Box::pin(TcpStream::connect(addr).await?),
            Self::Memory(door) => {
                let (client, server) = tokio::io::duplex(HELD);
                door.send(server)?;
                Box::pin(Client(client))
            }
        })
    }
}

/// Like a socket, it takes what the other side does not read any more.
#[derive(Debug)]
struct Client(DuplexStream);
impl AsyncRead for Client {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
impl AsyncWrite for Client {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match ready!(Pin::new(&mut self.0).poll_write(cx, buf)) {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Poll::Ready(Ok(buf.len())),
            done => Poll::Ready(done),
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl Program {
    pub fn address(&self, addr: std::net::SocketAddr) -> Address {
        match self {
            Self::Process(_) => Address::Socket(addr),
            Self::Task(task) => Address::Memory(task.door.clone()),
        }
    }
    /// It ends where it stands, also while others still talk to it.
    pub fn cut(&self) {
        match self {
            Self::Process(_) => panic!("a process ends by kill()"),
            Self::Task(task) => task.group.abort(),
        }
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
