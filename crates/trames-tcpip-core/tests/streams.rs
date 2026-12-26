use std::{collections::VecDeque, net::SocketAddr, time::Duration};
use trames_tcpip_core::{
    device::{Device, PacketMeta},
    iface::{Config, Interface, IpCidr, SocketHandle, SocketSet},
    socket::tcp::{CongestionControl, Failure, Socket, State},
    time::Instant,
    wire::{
        ip::IpPacket,
        transport::{ACK, FIN, RST, SYN, Tcp},
    },
};
type Frame = (Vec<u8>, PacketMeta);
#[derive(Default)]
struct Link {
    rx: VecDeque<Frame>,
    tx: VecDeque<Frame>,
}
impl Device for Link {
    fn mtu(&self) -> usize {
        1500
    }
    fn receive(&mut self) -> Option<Frame> {
        self.rx.pop_front()
    }
    fn transmit(&mut self, p: Vec<u8>, m: PacketMeta) -> Result<(), Vec<u8>> {
        self.tx.push_back((p, m));
        Ok(())
    }
}
struct Side {
    iface: Interface,
    set: SocketSet<'static>,
    link: Link,
    h: SocketHandle,
}
impl Side {
    fn new(addr: SocketAddr, dest: Option<SocketAddr>, window: usize) -> Self {
        let mut iface = Interface::new(
            Config {
                receive_clock: || 77,
                ..Default::default()
            },
            Instant::ZERO,
        );
        iface.update_ip_addrs(|ips| {
            ips.push(IpCidr::new(addr.ip(), if addr.is_ipv4() { 24 } else { 64 }))
        });
        let mut t = Socket::new(window, 256 * 1024);
        t.enable_receive_timestamps(true);
        if let Some(peer) = dest {
            t.connect(iface.context(), peer, addr).unwrap();
        } else {
            t.listen_queued(addr, 10).unwrap();
        }
        let mut set = SocketSet::new(Vec::new());
        let h = set.add(t);
        set.get_mut::<Socket>(h).observe_io(Some(h));
        Self {
            iface,
            set,
            link: Link::default(),
            h,
        }
    }
    fn socket(&mut self) -> &mut Socket {
        self.set.get_mut::<Socket>(self.h)
    }
    fn poll(&mut self, ms: u64) {
        let p = self
            .iface
            .poll(Instant::from_millis(ms), &mut self.link, &mut self.set);
        assert!(!p.budget_exhausted, "protocol work did not quiesce");
    }
    fn deadline(&mut self, ms: u64) -> Option<u64> {
        self.iface
            .poll_at(Instant::from_millis(ms), &mut self.set)
            .map(Instant::total_millis)
    }
    fn send(&mut self, other: &mut Self, ms: u64) {
        self.poll(ms);
        other.link.rx.append(&mut self.link.tx);
    }
}
fn pair(v6: bool, window: usize) -> (Side, Side) {
    let (local, remote) = if v6 {
        ("[fd00::1]:3000", "[fd00::2]:4000")
    } else {
        ("10.0.0.1:3000", "10.0.0.2:4000")
    };
    let local = local.parse().unwrap();
    let remote = remote.parse().unwrap();
    (
        Side::new(local, Some(remote), window),
        Side::new(remote, None, window),
    )
}
fn segment(f: &Frame) -> Tcp<'_> {
    Tcp::parse(IpPacket::parse(&f.0).unwrap().payload).unwrap()
}
fn connected(v6: bool, capacity: usize) -> (Side, Side) {
    let (mut a, mut b) = pair(v6, capacity);
    a.send(&mut b, 0);
    assert_eq!(segment(&b.link.rx[0]).flags, SYN);
    b.send(&mut a, 1);
    assert_eq!(segment(&a.link.rx[0]).flags, SYN | ACK);
    a.send(&mut b, 2);
    assert_eq!(segment(&b.link.rx[0]).flags, ACK);
    b.send(&mut a, 3);
    a.send(&mut b, 4);
    b.poll(5);
    assert!(b.socket().accept_ready());
    b.socket().leave_accept_queue();
    assert_eq!(a.socket().state(), State::Established);
    assert_eq!(b.socket().state(), State::Established);
    assert_eq!(a.deadline(5), None);
    assert_eq!(b.deadline(5), None);
    (a, b)
}
#[test]
fn handshake_data_and_both_halves_close() {
    for v6 in [true, false] {
        let (mut a, mut b) = connected(v6, 256 * 1024);
        a.socket().send_slice(b"hello").unwrap();
        a.send(&mut b, 8);
        b.poll(9);
        assert_eq!(b.socket().receive_timestamp(5), Some(77));
        assert_eq!(b.deadline(9), Some(19));
        b.send(&mut a, 19);
        a.poll(20);
        assert_eq!(a.socket().send_queue(), 0);
        assert_eq!(b.socket().peek(5).unwrap(), b"hello");
        b.socket().discard_received(5).unwrap();
        a.socket().close();
        a.send(&mut b, 30);
        assert!(segment(&b.link.rx[0]).has(FIN));
        b.send(&mut a, 31);
        a.poll(32);
        assert_eq!(b.socket().state(), State::CloseWait);
        assert_eq!(a.socket().state(), State::FinWait2);
        b.socket().send_slice(b"tail").unwrap();
        b.socket().close();
        b.send(&mut a, 33);
        a.send(&mut b, 34);
        b.poll(35);
        assert_eq!(a.socket().peek(4).unwrap(), b"tail");
        assert_eq!(a.socket().state(), State::TimeWait);
        assert_eq!(b.socket().state(), State::Closed);
        a.poll(60034);
        assert_eq!(a.socket().state(), State::Closed);
    }
}
#[test]
fn lost_syn_and_refusal() {
    let (mut a, mut b) = pair(false, 65536);
    a.poll(0);
    let first = a.link.tx.pop_front().unwrap();
    assert_eq!(a.deadline(0), Some(1000));
    a.poll(999);
    assert!(a.link.tx.is_empty());
    a.send(&mut b, 1000);
    assert_eq!(segment(&b.link.rx[0]).seq, segment(&first).seq);
    assert_eq!(a.deadline(1000), Some(3000));
    b.set.remove(b.h);
    b.send(&mut a, 1001);
    assert_eq!(segment(&a.link.rx[0]).flags, RST | ACK);
    a.poll(1002);
    assert_eq!(a.socket().take_failure(), Some(Failure::Refused));
    assert_eq!(a.socket().take_failure(), None);
    assert_eq!(a.deadline(1002), None);
}
#[test]
fn transfer_with_reorder_drop_and_duplicates() {
    for mode in [CongestionControl::Reno, CongestionControl::Cubic] {
        let (mut a, mut b) = connected(true, 256 * 1024);
        a.socket().set_congestion_control(mode);
        let data: Vec<u8> = (0..90000).map(|i| (i % 251) as u8).collect();
        assert_eq!(a.socket().send_slice(&data), Ok(data.len()));
        a.poll(10);
        assert_eq!(a.link.tx.len(), 10);
        let mut packets = std::mem::take(&mut a.link.tx);
        packets.remove(2);
        packets.remove(4);
        b.link.rx.push_back(packets[0].clone());
        while let Some(p) = packets.pop_back() {
            b.link.rx.push_back(p);
        }
        for i in 1..200 {
            b.send(&mut a, 10 + 10 * i);
            a.send(&mut b, 11 + 10 * i);
            if a.socket().send_queue() == 0 {
                break;
            }
        }
        assert_eq!(a.socket().send_queue(), 0);
        assert_eq!(b.socket().peek(data.len()).unwrap(), data);
        assert!(a.iface.transport_counters().retrans_segs >= 2);
    }
}
#[test]
fn window_backpressure_and_data_survive_live_resize() {
    let (mut a, mut b) = connected(false, 2048);
    a.socket().send_slice(&[9; 7000]).unwrap();
    a.send(&mut b, 10);
    b.send(&mut a, 11);
    a.poll(12);
    assert_eq!(b.socket().recv_queue(), 2048);
    assert_eq!(a.socket().send_queue(), 7000 - 2048);
    a.socket().resize_owned_buffer(false, 2);
    assert_eq!(a.socket().send_slice(&[8]), Ok(0));
    b.socket().resize_owned_buffer(true, 64);
    assert_eq!(b.socket().recv_queue(), 2048);
    b.socket().discard_received(2048).unwrap();
    b.socket().resize_owned_buffer(true, 8192);
    b.send(&mut a, 13);
    a.send(&mut b, 14);
    b.send(&mut a, 15);
    // Nagle holds the short tail until the first flight is acknowledged.
    assert_eq!(b.socket().recv_queue(), 3 * 1460);
    a.send(&mut b, 16);
    b.send(&mut a, 17);
    b.send(&mut a, 27);
    a.poll(28);
    assert_eq!(b.socket().recv_queue(), 7000 - 2048);
    assert_eq!(a.socket().send_queue(), 0);
    assert!(a.socket().can_send());
}
#[test]
fn deadlines_cork_defer_and_user_timeout() {
    let (mut a, mut b) = pair(false, 65536);
    b.socket().set_defer_accept(1);
    a.send(&mut b, 0);
    b.send(&mut a, 1);
    a.send(&mut b, 2);
    b.send(&mut a, 3);
    a.poll(4);
    assert!(!b.socket().accept_ready());
    assert_eq!(b.deadline(4), Some(1003));
    b.poll(1003);
    assert!(b.socket().accept_ready());
    a.socket()
        .set_user_timeout(Some(Duration::from_millis(100)));
    assert_eq!(a.deadline(5000), None);
    a.socket().set_cork(true);
    a.socket().send_slice(b"x").unwrap();
    a.poll(5000);
    assert!(a.link.tx.is_empty());
    assert_eq!(a.deadline(5000), Some(5200));
    a.poll(5200);
    assert_eq!(a.link.tx.len(), 1);
    assert_eq!(a.deadline(5200), Some(5300));
    a.poll(5300);
    assert_eq!(a.socket().take_failure(), Some(Failure::TimedOut));
}
