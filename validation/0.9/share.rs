// Real Linux TCP and trames-tcpip streams in a private TUN namespace.
// All connections open from Rust to Linux. For the Linux competitor,
// the accepted kernel socket sends and Rust only receives.
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    thread,
    time::{Duration, Instant as Clock},
};
use trames_tcpip_core::{
    device::{Device, PacketMeta},
    iface::{Config, Interface, IpCidr, SocketSet},
    socket::tcp::{CongestionControl, Socket, State},
    time::Instant,
};

const LIMIT: usize = 2 * 1024 * 1024;
const HALF_RTT: u64 = 40_000;
mod service;
use service::{Profile, Service};

// One FIFO serves both data directions, regardless of which side opened
// the connection. ACKs travel on an independent return path.
struct Pipe<const N: usize> {
    link: Service<N>,
    forward: VecDeque<(u64, bool, Vec<u8>)>,
    reverse: VecDeque<(u64, bool, Vec<u8>)>,
}

impl<const N: usize> Pipe<N> {
    fn enqueue(&mut self, packet: Vec<u8>, to_linux: bool, native: [bool; N], now: u64) {
        assert!(packet[0] >> 4 == 4 && packet[9] == 6);
        let pos = usize::from(packet[0] & 15) * 4 + if to_linux { 0 } else { 2 };
        let i = usize::from(u16::from_be_bytes([packet[pos], packet[pos + 1]]) - 4000);
        if to_linux == native[i] {
            self.reverse.push_back((now + HALF_RTT, to_linux, packet));
            return;
        }
        if let Some(end) = self.link.admit(now, i, packet.len()) {
            self.forward.push_back((end + HALF_RTT, to_linux, packet));
        }
    }
}

fn verify(pattern: &[u8], total: &mut usize, mut part: &[u8]) {
    while !part.is_empty() {
        let expected = &pattern[*total % pattern.len()..];
        let n = part.len().min(expected.len());
        assert_eq!(&part[..n], &expected[..n], "at offset {total}");
        part = &part[n..];
        *total += n;
    }
}

#[derive(Default)]
struct Link {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}
impl Device for Link {
    fn mtu(&self) -> usize {
        1500
    }
    fn receive(&mut self) -> Option<(Vec<u8>, PacketMeta)> {
        self.rx.pop_front().map(|p| (p, PacketMeta::default()))
    }
    fn transmit(&mut self, p: Vec<u8>, meta: PacketMeta) -> Result<(), Vec<u8>> {
        assert_eq!(meta.tcp_segment_size, 0);
        assert!(p.len() <= self.mtu());
        self.tx.push_back(p);
        Ok(())
    }
}

fn run<const N: usize>() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let depth: u64 = args[3].parse().unwrap();
    let lag: u64 = args[4].parse().unwrap();
    let seconds: u64 = args[5].parse().unwrap();
    let stop = 3_000_000 + seconds * 1_000_000;
    let native: [bool; N] = std::array::from_fn(|i| args[1 + i % 2] == "Linux");
    assert!(seconds >= 3 && seconds.is_multiple_of(3));
    if native.contains(&true) {
        assert_eq!(
            std::fs::read_to_string("/proc/sys/net/ipv4/tcp_congestion_control")?.trim(),
            "cubic"
        );
    }
    let profile = match args[6].as_str() {
        "constant" => Profile::Constant,
        "step" => Profile::Step,
        "loss" => Profile::Loss,
        _ => panic!("bad profile"),
    };
    let mut pipe = Pipe::<N> {
        link: Service::new(48, 80, depth, profile, 3_000_000, stop),
        forward: VecDeque::new(),
        reverse: VecDeque::new(),
    };
    let app: [u64; N] = std::array::from_fn(|i| 500_000 + (i as u64 % 2) * 1000 * lag);
    let mut tun = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut link = Link::default();
    let local: IpAddr = "192.0.2.2".parse().unwrap();
    let mut iface = Interface::new(Config::default(), Instant::ZERO);
    iface.update_ip_addrs(|ips| ips.push(IpCidr::new(local, 24)));
    let mut set = SocketSet::new(Vec::new());
    let mut senders = Vec::new();
    let mut listeners = Vec::new();
    let mut pattern = Vec::new();
    let mut peers: [Option<TcpStream>; N] = std::array::from_fn(|_| None);
    for i in 0..N {
        let dest: SocketAddr = format!("192.0.2.1:{}", 4100 + i).parse().unwrap();
        let listener = TcpListener::bind(dest)?;
        listener.set_nonblocking(true)?;
        listeners.push(listener);
        let mut s = Socket::new(LIMIT, 256 * 1024);
        s.set_owned_buffer_budget(false, LIMIT);
        s.set_congestion_control(match args[1 + i % 2].as_str() {
            "Cubic" | "Linux" => CongestionControl::Cubic,
            "Bbr" => CongestionControl::Bbr,
            _ => panic!("bad policy"),
        });
        s.connect(
            iface.context(),
            dest,
            SocketAddr::new(local, 4000 + i as u16),
        )
        .unwrap();
        senders.push(set.add(s));
        pattern.push(
            (0..65521)
                .map(|n| ((n + i * 113) % 251) as u8)
                .collect::<Vec<_>>(),
        );
    }
    let mut sent = [0usize; N];
    let mut received = [0usize; N];
    let mut first = [0u64; N];
    let mut done = [false; N];
    let mut before = [0usize; N];
    let mut after = [0usize; N];
    let mut bins = Vec::new();
    let mut next_sample = 3_000_000;
    let mut closed = false;
    let mut next_fill = 0;
    let mut scratch = vec![0u8; 65536];
    let mut worst_sample_lag = 0;
    let start = Clock::now();
    let elapsed = || start.elapsed().as_micros() as u64;
    loop {
        let now = elapsed();
        assert!(now < stop + 40_000_000, "timeout {sent:?} {received:?}");
        // Snapshot application delivery at one-second boundaries, before the next read.
        if now >= next_sample && next_sample <= stop {
            worst_sample_lag = worst_sample_lag.max(now - next_sample);
            bins.push(received);
            if next_sample == 3_000_000 {
                before = received;
            }
            if next_sample == stop {
                after = received;
            }
            next_sample += 1_000_000;
        }
        for path in [&mut pipe.forward, &mut pipe.reverse] {
            while path.front().is_some_and(|(at, _, _)| *at <= now) {
                let (_, to_linux, packet) = path.pop_front().unwrap();
                if to_linux {
                    assert_eq!(tun.write(&packet)?, packet.len());
                } else {
                    link.rx.push_back(packet);
                }
            }
        }
        for i in 0..N {
            if peers[i].is_none() {
                match listeners[i].accept() {
                    Ok((c, addr)) => {
                        assert_eq!(addr, SocketAddr::new(local, 4000 + i as u16));
                        c.set_nonblocking(true)?;
                        peers[i] = Some(c);
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e),
                }
            }
            if let Some(c) = peers[i].as_mut() {
                while !done[i] {
                    match c.read(&mut scratch) {
                        Ok(0) => {
                            assert!(closed);
                            assert_eq!(sent[i], received[i]);
                            if !native[i] {
                                c.shutdown(Shutdown::Write)?;
                            }
                            done[i] = true;
                        }
                        Ok(n) => {
                            assert!(!native[i]);
                            verify(&pattern[i], &mut received[i], &scratch[..n]);
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        loop {
            match tun.read(&mut scratch) {
                Ok(n) => {
                    assert!(n > 0);
                    if scratch[0] >> 4 == 4 && scratch[9] == 6 {
                        pipe.enqueue(scratch[..n].to_vec(), false, native, elapsed());
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        if now >= stop && !closed {
            for i in 0..N {
                if native[i] {
                    peers[i].as_ref().unwrap().shutdown(Shutdown::Write)?;
                } else {
                    set.get_mut::<Socket>(senders[i]).close();
                }
            }
            closed = true;
        } else if now < stop && now >= next_fill {
            for i in 0..N {
                if now >= app[i] {
                    let s = set.get_mut::<Socket>(senders[i]);
                    assert_eq!(s.state(), State::Established);
                    let buf = &pattern[i];
                    let part = &buf[sent[i] % buf.len()..];
                    let n = if native[i] {
                        match peers[i].as_mut().unwrap().write(part) {
                            Ok(n) => n,
                            Err(e) if e.kind() == ErrorKind::WouldBlock => 0,
                            Err(e) => return Err(e),
                        }
                    } else if s.can_send() {
                        s.send_slice(part).unwrap()
                    } else {
                        0
                    };
                    if n > 0 && sent[i] == 0 {
                        first[i] = now;
                    }
                    sent[i] += n;
                }
            }
            next_fill = (now / 1000 + 1) * 1000;
        }
        let t = Instant::from_micros(elapsed());
        let status = iface.poll(t, &mut link, &mut set);
        iface.drain_tcp_ready().for_each(drop);
        for i in 0..N {
            let s = set.get_mut::<Socket>(senders[i]);
            assert_eq!(s.failure(), None);
            if native[i] {
                while s.recv_queue() != 0 {
                    let n = s.recv_slice(&mut scratch).unwrap();
                    assert!(n > 0);
                    verify(&pattern[i], &mut received[i], &scratch[..n]);
                }
                if s.state() == State::CloseWait {
                    assert!(closed);
                    assert_eq!(sent[i], received[i]);
                    s.close();
                }
            }
        }
        while let Some(p) = link.tx.pop_front() {
            pipe.enqueue(p, true, native, elapsed());
        }
        if status.budget_exhausted {
            continue;
        }
        if done == [true; N]
            && pipe.forward.is_empty()
            && pipe.reverse.is_empty()
            && senders.iter().all(|h| {
                let s = set.get_mut::<Socket>(*h);
                s.send_queue() == 0 && matches!(s.state(), State::TimeWait | State::Closed)
            })
        {
            break;
        }
        let mut due = if closed {
            elapsed() + 1000
        } else {
            next_fill.min(next_sample)
        };
        for list in [&pipe.reverse, &pipe.forward] {
            if let Some((at, _, _)) = list.front() {
                due = due.min(*at);
            }
        }
        if let Some(at) = iface.poll_at(t, &mut set) {
            due = due.min(at.total_micros());
        }
        if let Some(us) = due.checked_sub(elapsed()) {
            if us > 0 {
                thread::sleep(Duration::from_micros(us));
            }
        }
    }
    assert_eq!(sent, received);
    assert_eq!(bins.len(), seconds as usize + 1);
    assert!((0..N).all(|i| after[i] > before[i]));
    let Service {
        drops,
        packets,
        injected,
        ..
    } = pipe.link;
    println!(
        r#"{{"sent":{sent:?},"received":{received:?},"drops":{drops:?},"packets":{packets:?},"injected":{injected:?},"samples":{bins:?},"start_us":{first:?},"max_sample_lag_us":{worst_sample_lag},"end_us":{}}}"#,
        elapsed()
    );
    Ok(())
}
fn main() {
    match std::env::args().nth(7).as_deref() {
        Some("2") => run::<2>(),
        Some("4") => run::<4>(),
        Some("8") => run::<8>(),
        _ => panic!("unsupported stream count"),
    }
    .unwrap();
}
