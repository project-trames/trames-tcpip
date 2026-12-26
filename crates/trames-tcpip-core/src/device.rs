//! Layer-three packet I/O. No blocking or implicit worker threads.
use alloc::{collections::VecDeque, vec::Vec};

/// Ingress identity is independent of the socket's packet mark.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct PacketMeta {
    pub ingress_index: u32,
    pub mark: u32,
    pub hop_limit: Option<u8>,
    pub traffic_class: u8,
    pub dont_fragment: bool,
    pub route_admits_jumbo: bool,
    pub omit_udp_checksum: bool,
}

/// A device transfers ownership of datagrams. A failed transmit must return
/// the original packet without consuming it. Retry after writable readiness.
pub trait Device {
    fn mtu(&self) -> usize;
    fn receive(&mut self) -> Option<(Vec<u8>, PacketMeta)>;
    fn transmit(&mut self, bytes: Vec<u8>, meta: PacketMeta) -> Result<(), Vec<u8>>;
}

/// An in-memory FIFO, useful for local endpoints and deterministic tests.
pub struct Loopback {
    mtu: usize,
    queue: VecDeque<(Vec<u8>, PacketMeta)>,
}
impl Loopback {
    pub fn new(mtu: usize) -> Self {
        Self {
            mtu,
            queue: VecDeque::new(),
        }
    }
}
impl Device for Loopback {
    fn mtu(&self) -> usize {
        self.mtu
    }
    fn receive(&mut self) -> Option<(Vec<u8>, PacketMeta)> {
        self.queue.pop_front()
    }
    fn transmit(&mut self, bytes: Vec<u8>, meta: PacketMeta) -> Result<(), Vec<u8>> {
        self.queue.push_back((bytes, meta));
        Ok(())
    }
}
