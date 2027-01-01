use super::{Bus, Endpoint, Event, invalid, stopped};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{io, net::SocketAddr, sync::Arc};
use tokio::sync::{Mutex, mpsc};
use trames_tcpip_core::{
    iface::SocketHandle,
    socket::udp::{SendError, Socket},
};

type Datagram = (Vec<u8>, SocketAddr);
const DEPTH: usize = 32;

/// An owned UDP binding. Share with `Arc` for concurrent sends and receives.
pub struct UdpSocket {
    local: SocketAddr,
    id: u64,
    scheduled: Arc<AtomicBool>,
    bus: Arc<Bus>,
    rx: Mutex<mpsc::Receiver<Datagram>>,
    tx: mpsc::Sender<Datagram>,
}
impl UdpSocket {
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
    fn signal(&self) -> io::Result<()> {
        if !self.scheduled.swap(true, Ordering::AcqRel) {
            self.bus
                .events
                .send(Event::Udp(self.id))
                .map_err(|_| stopped())?;
        }
        Ok(())
    }
    /// Wait for a free adapter slot. Completion means local admission.
    pub async fn send_to(&self, buf: &[u8], peer: impl Endpoint) -> io::Result<usize> {
        let peer = peer.socket_addr()?;
        if peer.is_ipv4() != self.local.is_ipv4() || peer.port() == 0 || peer.ip().is_unspecified()
        {
            return Err(invalid("invalid UDP destination"));
        }
        if buf.len() > if peer.is_ipv4() { 65507 } else { 65527 } {
            return Err(invalid("UDP payload too large"));
        }
        let permit = self.tx.reserve().await.map_err(|_| stopped())?;
        permit.send((buf.to_vec(), peer));
        self.signal()?;
        Ok(buf.len())
    }
    /// Short buffers discard the datagram suffix. Cancellation consumes nothing.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let (data, peer) = self.rx.lock().await.recv().await.ok_or_else(stopped)?;
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        let _ = self.signal();
        Ok((n, peer))
    }
}
impl Drop for UdpSocket {
    fn drop(&mut self) {
        let _ = self.bus.events.send(Event::DropUdp(self.id));
    }
}

pub(crate) struct Port {
    pub handle: SocketHandle,
    pub local: SocketAddr,
    rx: mpsc::Sender<Datagram>,
    tx: mpsc::Receiver<Datagram>,
    pending: Option<Datagram>,
    scheduled: Arc<AtomicBool>,
}
impl Port {
    pub fn new(
        id: u64,
        local: SocketAddr,
        handle: SocketHandle,
        bus: Arc<Bus>,
    ) -> (Self, UdpSocket) {
        let scheduled = Arc::new(AtomicBool::new(false));
        let (rx, incoming) = mpsc::channel(DEPTH);
        let (outgoing, tx) = mpsc::channel(DEPTH);
        (
            Self {
                handle,
                local,
                rx,
                tx,
                pending: None,
                scheduled: scheduled.clone(),
            },
            UdpSocket {
                local,
                id,
                scheduled,
                bus,
                rx: Mutex::new(incoming),
                tx: outgoing,
            },
        )
    }
    pub fn service(&mut self, s: &mut Socket, event: bool) -> bool {
        if event {
            self.scheduled.swap(false, Ordering::AcqRel);
        }
        while s.can_recv() {
            let Ok(slot) = self.rx.try_reserve() else {
                break;
            };
            let (data, meta) = s.recv().expect("readable datagram");
            slot.send((data, meta.endpoint));
        }
        while let Some((data, peer)) = self.pending.take().or_else(|| self.tx.try_recv().ok()) {
            if let Err(SendError::BufferFull) = s.send_slice(&data, peer) {
                self.pending = Some((data, peer));
                return true;
            }
        }
        false
    }
}
