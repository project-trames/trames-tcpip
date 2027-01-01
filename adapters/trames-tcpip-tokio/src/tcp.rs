use super::{Bus, Event, stopped};
use std::{
    collections::VecDeque,
    future::poll_fn,
    io::{self, ErrorKind},
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{Mutex as AsyncMutex, mpsc},
};
use trames_tcpip_core::{
    iface::SocketHandle,
    socket::tcp::{Failure, Socket, State},
};

/// Concurrent accepts share one bounded backlog. A cancelled accept leaves
/// the next connection available to another waiter.
pub struct TcpListener {
    pub(crate) local: SocketAddr,
    pub(crate) id: u64,
    pub(crate) bus: Arc<Bus>,
    pub(crate) incoming: AsyncMutex<mpsc::Receiver<TcpStream>>,
}
impl TcpListener {
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let stream = self
            .incoming
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(stopped)?;
        self.bus
            .events
            .send(Event::Refill(self.id))
            .map_err(|_| stopped())?;
        let peer = stream.peer;
        Ok((stream, peer))
    }
}
impl Drop for TcpListener {
    fn drop(&mut self) {
        let _ = self.bus.events.send(Event::DropListener(self.id));
    }
}

fn failure(e: Failure) -> ErrorKind {
    match e {
        Failure::Refused => ErrorKind::ConnectionRefused,
        Failure::TimedOut => ErrorKind::TimedOut,
        Failure::PermissionDenied => ErrorKind::PermissionDenied,
        Failure::HostUnreachable => ErrorKind::HostUnreachable,
        Failure::NetworkUnreachable => ErrorKind::NetworkUnreachable,
        Failure::Reset | Failure::PeerAlreadyClosed => ErrorKind::ConnectionReset,
        _ => ErrorKind::Other,
    }
}

// One lock per flow, held only while moving bytes or replacing a waker.
// The core socket remains exclusively owned by the reactor.
#[derive(Default)]
pub(crate) struct Pipe {
    rx: VecDeque<u8>,
    tx: VecDeque<u8>,
    reader: Option<Waker>,
    writer: Option<Waker>,
    error: Option<ErrorKind>,
    ready: bool,
    eof: bool,
    shutdown: bool,
    fin: bool,
    drained: bool,
    draining: bool,
    scheduled: bool,
    gone: bool,
}
impl Pipe {
    fn signal(&mut self, stream: &TcpStream) {
        if !self.scheduled {
            self.scheduled = stream.bus.events.send(Event::Tcp(stream.handle)).is_ok();
        }
    }
    fn check(&self) -> io::Result<()> {
        if let Some(e) = self.error {
            return Err(e.into());
        }
        Ok(())
    }
    fn wait_write(&mut self, cx: &Context<'_>) -> Poll<io::Result<()>> {
        self.writer = Some(cx.waker().clone());
        Poll::Pending
    }
}

pub(crate) struct Flow {
    pipe: Arc<Mutex<Pipe>>,
    pub closing: Option<trames_tcpip_core::time::Instant>,
    pub ephemeral: Option<u16>,
}
pub(crate) struct Status {
    pub draining: bool,
    pub gone: bool,
}
impl Flow {
    pub fn new(bus: Arc<Bus>, handle: SocketHandle, s: &Socket, limit: usize) -> (Self, TcpStream) {
        let pipe = Arc::new(Mutex::new(Pipe {
            drained: true,
            ..Default::default()
        }));
        let stream = TcpStream {
            bus,
            handle,
            pipe: pipe.clone(),
            limit,
            local: s.local_endpoint().unwrap(),
            peer: s.remote_endpoint().unwrap(),
        };
        (
            Self {
                pipe,
                closing: None,
                ephemeral: None,
            },
            stream,
        )
    }
    pub fn service(&self, s: &mut Socket, limit: usize, event: bool) -> Status {
        let mut p = self.pipe.lock().unwrap();
        if event {
            p.scheduled = false;
        }
        let opening = matches!(s.state(), State::SynSent | State::SynReceived);
        if let Some(e) = s.failure() {
            p.error = Some(failure(e));
        }
        if !opening {
            if !p.ready && !s.may_send() {
                p.error.get_or_insert(ErrorKind::ConnectionAborted);
            }
            p.ready = true;
            if !p.gone {
                let (a, b) = s.peek_slices(limit - p.rx.len());
                let n = a.len() + b.len();
                if n != 0 {
                    p.rx.extend(a);
                    p.rx.extend(b);
                    s.discard_received(n).expect("available prefix");
                }
            }
            p.eof = !s.may_recv();
            while !p.tx.is_empty() && s.can_send() {
                let n = s.send_slice(p.tx.as_slices().0).expect("writable socket");
                if n == 0 {
                    break;
                }
                p.tx.drain(..n);
            }
            if p.tx.is_empty() && (p.shutdown || p.gone) && !p.fin {
                if p.gone {
                    s.close_final()
                } else {
                    s.close()
                }
                p.fin = true;
            }
            p.drained = p.tx.is_empty() && s.send_queue() == 0;
        }
        let read = if p.error.is_some() || p.eof || !p.rx.is_empty() {
            p.reader.take()
        } else {
            None
        };
        let write = if p.error.is_some() || p.ready {
            p.writer.take()
        } else {
            None
        };
        let status = Status {
            draining: p.draining && !p.drained && p.error.is_none(),
            gone: p.gone,
        };
        drop(p);
        for w in read.into_iter().chain(write) {
            w.wake()
        }
        status
    }
}
impl Drop for Flow {
    fn drop(&mut self) {
        let mut p = self.pipe.lock().unwrap();
        p.error.get_or_insert(ErrorKind::BrokenPipe);
        let wakers = [p.reader.take(), p.writer.take()];
        drop(p);
        for w in wakers.into_iter().flatten() {
            w.wake()
        }
    }
}

/// An owned TCP connection. Writes enter a bounded per-connection queue.
/// Flush hands staged bytes to TCP. Use [Self::drain] for acknowledgement.
pub struct TcpStream {
    local: SocketAddr,
    peer: SocketAddr,
    handle: SocketHandle,
    pipe: Arc<Mutex<Pipe>>,
    bus: Arc<Bus>,
    limit: usize,
}
impl TcpStream {
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
    pub fn split(
        &mut self,
    ) -> (
        tokio::io::ReadHalf<&mut Self>,
        tokio::io::WriteHalf<&mut Self>,
    ) {
        tokio::io::split(self)
    }
    pub fn into_split(self) -> (tokio::io::ReadHalf<Self>, tokio::io::WriteHalf<Self>) {
        tokio::io::split(self)
    }
    pub(crate) async fn connected(&mut self) -> io::Result<()> {
        poll_fn(|cx| {
            let mut p = self.pipe.lock().unwrap();
            p.check()?;
            if p.ready {
                Poll::Ready(Ok(()))
            } else {
                p.wait_write(cx)
            }
        })
        .await
    }
    /// Wait for all previously written bytes to be cumulatively acknowledged.
    pub async fn drain(&mut self) -> io::Result<()> {
        // A cancelled drain must not keep this stream in the driver's ACK
        // watch list or let a later write inherit an old drain registration.
        struct Wait<'a>(&'a TcpStream);
        impl Drop for Wait<'_> {
            fn drop(&mut self) {
                let mut p = self.0.pipe.lock().unwrap();
                if p.draining {
                    p.draining = false;
                    p.writer = None;
                    p.signal(self.0);
                }
            }
        }
        let _wait = Wait(self);
        poll_fn(|cx| {
            let mut p = self.pipe.lock().unwrap();
            p.check()?;
            if p.drained {
                p.draining = false;
                return Poll::Ready(Ok(()));
            }
            if !p.draining {
                p.draining = true;
                p.signal(self);
            }
            p.wait_write(cx)
        })
        .await
    }
}
impl AsyncRead for TcpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let mut p = self.pipe.lock().unwrap();
        if !p.rx.is_empty() {
            let n = buf.remaining().min(p.rx.len());
            let (a, b) = p.rx.as_slices();
            let first = n.min(a.len());
            buf.put_slice(&a[..first]);
            buf.put_slice(&b[..n - first]);
            p.rx.drain(..n);
            p.signal(&self);
            return Poll::Ready(Ok(()));
        }
        p.check()?;
        if p.eof {
            return Poll::Ready(Ok(()));
        }
        p.reader = Some(cx.waker().clone());
        Poll::Pending
    }
}
impl AsyncWrite for TcpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut p = self.pipe.lock().unwrap();
        p.check()?;
        if p.shutdown {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        let n = buf.len().min(self.limit - p.tx.len());
        if n == 0 && !buf.is_empty() {
            p.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if n > 0 {
            p.tx.extend(&buf[..n]);
            p.drained = false;
            p.signal(&self);
        }
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut p = self.pipe.lock().unwrap();
        p.check()?;
        if p.tx.is_empty() {
            Poll::Ready(Ok(()))
        } else {
            p.wait_write(cx)
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut p = self.pipe.lock().unwrap();
        p.check()?;
        if p.fin {
            return Poll::Ready(Ok(()));
        }
        if !p.shutdown {
            p.shutdown = true;
            p.signal(&self);
        }
        p.wait_write(cx)
    }
}
impl Drop for TcpStream {
    fn drop(&mut self) {
        let mut p = self.pipe.lock().unwrap();
        p.gone = true;
        p.signal(self);
    }
}
