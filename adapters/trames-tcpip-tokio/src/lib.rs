//! Independent, Tokio-owned sockets for a caller-supplied layer-3 link.
//! One task drives each [Stack]. Handles can move between tasks without
//! borrowing the stack or holding a protocol lock across an await.
#![forbid(unsafe_code)]

mod device;
mod driver;
mod tcp;
mod udp;
pub use device::{ChannelDevice, MemoryDevice};
pub use tcp::{TcpListener, TcpStream};
pub use udp::UdpSocket;

use std::{io, net::SocketAddr, sync::Arc};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use trames_tcpip_core::{
    device::Device,
    iface::{IpCidr, SocketHandle},
};

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "network stack stopped")
}
/// Numeric endpoint. Passing a SocketAddr avoids formatting and parsing.
pub trait Endpoint {
    fn socket_addr(self) -> io::Result<SocketAddr>;
}
impl Endpoint for SocketAddr {
    fn socket_addr(self) -> io::Result<SocketAddr> {
        Ok(self)
    }
}
impl Endpoint for &SocketAddr {
    fn socket_addr(self) -> io::Result<SocketAddr> {
        Ok(*self)
    }
}
impl<T: Into<std::net::IpAddr>> Endpoint for (T, u16) {
    fn socket_addr(self) -> io::Result<SocketAddr> {
        Ok(self.into())
    }
}
impl Endpoint for &str {
    fn socket_addr(self) -> io::Result<SocketAddr> {
        self.parse()
            .map_err(|_| invalid("expected numeric IP:port or [IPv6]:port"))
    }
}
impl Endpoint for String {
    fn socket_addr(self) -> io::Result<SocketAddr> {
        self.as_str().socket_addr()
    }
}

type Reply<T> = oneshot::Sender<io::Result<T>>;
enum Request {
    Connect(SocketAddr, Reply<TcpStream>),
    Listen(SocketAddr, Reply<TcpListener>),
    Bind(SocketAddr, Reply<UdpSocket>),
}
// Keep teardown and opens in FIFO order, even when Drop cannot await a
// channel permit. Each open consumes a permit until the driver handles it.
// Each active socket can enqueue only one outstanding readiness notification.
enum Event {
    Open(Request, OwnedSemaphorePermit),
    Stop,
    Tcp(SocketHandle),
    Refill(u64),
    DropListener(u64),
    Udp(u64),
    DropUdp(u64),
}
struct Bus {
    requests: Arc<Semaphore>,
    events: mpsc::UnboundedSender<Event>,
}

/// A cloneable handle to a single IP interface. Requires a Tokio runtime
/// with time enabled. Address arguments are numeric, with no host DNS lookup.
#[derive(Clone)]
pub struct Stack(Arc<Bus>);
impl Stack {
    pub fn builder() -> Builder {
        Builder::default()
    }
    pub fn new(device: ChannelDevice, cidr: &str) -> io::Result<Self> {
        Self::builder().device(device).address(cidr)?.build()
    }
    async fn request<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> io::Result<T> {
        let (tx, rx) = oneshot::channel();
        let permit = self
            .0
            .requests
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| stopped())?;
        self.0
            .events
            .send(Event::Open(make(tx), permit))
            .map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())?
    }
    /// Connect from an ephemeral local port. Dropping this future cancels
    /// the pending open. Use `tokio::time::timeout` for an application deadline.
    pub async fn connect(&self, peer: impl Endpoint) -> io::Result<TcpStream> {
        let peer = peer.socket_addr()?;
        let mut stream = self.request(|tx| Request::Connect(peer, tx)).await?;
        stream.connected().await?;
        Ok(stream)
    }
    /// Bind a local address. Port zero selects an unused ephemeral port.
    pub async fn listen(&self, addr: impl Endpoint) -> io::Result<TcpListener> {
        let addr = addr.socket_addr()?;
        self.request(|tx| Request::Listen(addr, tx)).await
    }
    pub async fn bind_udp(&self, addr: impl Endpoint) -> io::Result<UdpSocket> {
        let addr = addr.socket_addr()?;
        self.request(|tx| Request::Bind(addr, tx)).await
    }
    /// Stop the whole interface, waking pending operations on all clones.
    /// Finish application transfers before calling this.
    pub async fn shutdown(&self) {
        let _ = self.0.events.send(Event::Stop);
        self.0.events.closed().await;
    }
    pub async fn closed(&self) {
        self.0.events.closed().await
    }
}

/// Per-stack limits. The listener backlog reserves real core socket slots.
#[must_use]
pub struct Builder {
    device: Option<ChannelDevice>,
    addresses: Vec<IpCidr>,
    limit: usize,
    backlog: usize,
    buffer: usize,
}
impl Default for Builder {
    fn default() -> Self {
        Self {
            device: None,
            addresses: Vec::new(),
            limit: 4096,
            backlog: 128,
            buffer: 65536,
        }
    }
}
impl Builder {
    pub fn device(mut self, device: ChannelDevice) -> Self {
        self.device = Some(device);
        self
    }
    /// Add one IPv4 or IPv6 address with a prefix length.
    pub fn address(mut self, cidr: &str) -> io::Result<Self> {
        let (a, n) = cidr
            .split_once('/')
            .ok_or_else(|| invalid("expected IP/prefix"))?;
        let ip: std::net::IpAddr = a.parse().map_err(|_| invalid("invalid IP"))?;
        if ip.is_unspecified() || ip.is_multicast() {
            return Err(invalid("expected a unicast address"));
        }
        let prefix = n.parse().map_err(|_| invalid("invalid prefix"))?;
        self.addresses
            .push(IpCidr::try_new(ip, prefix).ok_or_else(|| invalid("invalid prefix"))?);
        Ok(self)
    }
    pub fn socket_limit(mut self, n: usize) -> Self {
        self.limit = n;
        self
    }
    pub fn backlog(mut self, n: usize) -> Self {
        self.backlog = n;
        self
    }
    /// TCP bytes per direction in each of the adapter and protocol queues.
    pub fn tcp_buffer(mut self, n: usize) -> Self {
        self.buffer = n;
        self
    }
    pub fn build(self) -> io::Result<Stack> {
        let device = self.device.ok_or_else(|| invalid("missing IP device"))?;
        if self.addresses.is_empty() {
            return Err(invalid("missing local address"));
        }
        if device.mtu() < 1280 && self.addresses.iter().any(|a| a.address().is_ipv6()) {
            return Err(invalid("IPv6 requires MTU >= 1280"));
        }
        if self.limit == 0
            || self.backlog == 0
            || self.backlog > tokio::sync::Semaphore::MAX_PERMITS
            || self.buffer == 0
            || self.buffer > isize::MAX as usize
        {
            return Err(invalid("invalid socket limits"));
        }
        driver::spawn(
            device,
            self.addresses,
            self.limit,
            self.backlog.min(self.limit),
            self.buffer,
        )
    }
}
