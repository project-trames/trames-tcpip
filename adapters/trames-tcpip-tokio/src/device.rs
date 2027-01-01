use std::{collections::VecDeque, io};
use tokio::sync::mpsc;
use trames_tcpip_core::device::{Device, Packet, PacketMeta};

/// A layer-3 link. Both directions carry whole IPv4/IPv6 packets without
/// Ethernet headers or offload metadata. Dropping either remote end stops the stack.
pub struct ChannelDevice {
    pub(crate) rx: mpsc::Receiver<Vec<u8>>,
    pub(crate) tx: mpsc::Sender<Vec<u8>>,
    mtu: usize,
    pending: VecDeque<Vec<u8>>,
}
impl ChannelDevice {
    /// `rx` delivers input to the stack. `tx` carries stack output to the host.
    pub fn new(
        rx: mpsc::Receiver<Vec<u8>>,
        tx: mpsc::Sender<Vec<u8>>,
        mtu: usize,
    ) -> io::Result<Self> {
        if !(576..=65535).contains(&mtu) {
            return Err(crate::invalid("MTU must be in 576..=65535"));
        }
        Ok(Self {
            rx,
            tx,
            mtu,
            pending: VecDeque::new(),
        })
    }
    // The core must retry a retained TX before it accepts more input.
    // Continue taking packets on a full duplex link to break symmetric TX
    // stalls, bounding the spill queue like an ingress ring.
    pub(crate) fn push(&mut self, packet: Vec<u8>) {
        if self.pending.len() < self.rx.max_capacity() && packet.len() <= self.mtu {
            self.pending.push_back(packet);
        }
    }
}
impl Device for ChannelDevice {
    fn mtu(&self) -> usize {
        self.mtu
    }
    fn receive(&mut self) -> Option<Packet> {
        // Bound the work of discarding over-MTU input before yielding.
        for _ in 0..32 {
            let packet = self
                .pending
                .pop_front()
                .or_else(|| self.rx.try_recv().ok())?;
            if packet.len() <= self.mtu {
                return Some((packet, PacketMeta::default()));
            }
        }
        None
    }
    fn transmit(&mut self, bytes: Vec<u8>, _: PacketMeta) -> Result<(), Vec<u8>> {
        self.tx
            .try_send(bytes)
            .map_err(mpsc::error::TrySendError::into_inner)
    }
}

/// Cross-connected, bounded IP links for two independent protocol stacks.
pub struct MemoryDevice;
impl MemoryDevice {
    pub fn pair() -> (ChannelDevice, ChannelDevice) {
        Self::with_capacity(256, 1500).expect("valid default link")
    }
    pub fn with_capacity(packets: usize, mtu: usize) -> io::Result<(ChannelDevice, ChannelDevice)> {
        if packets == 0 || packets > tokio::sync::Semaphore::MAX_PERMITS {
            return Err(crate::invalid("invalid link capacity"));
        }
        let (a, b) = mpsc::channel(packets);
        let (c, d) = mpsc::channel(packets);
        Ok((
            ChannelDevice::new(b, c, mtu)?,
            ChannelDevice::new(d, a, mtu)?,
        ))
    }
}
