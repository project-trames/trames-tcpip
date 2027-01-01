//! One interface owner per stack. Drive only handles touched by an application,
//! a readiness edge or an outstanding ACK wait.
use super::{
    Bus, ChannelDevice, Event, Request, Stack, TcpListener, TcpStream, UdpSocket, invalid, stopped,
    tcp::Flow, udp::Port,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    io::{self, ErrorKind},
    net::SocketAddr,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{Mutex, mpsc},
    time,
};
use trames_tcpip_core::{
    iface::{Config, Interface, IpCidr, SocketHandle as H, SocketSet},
    socket::{tcp, udp},
    storage::PacketQueue,
    time::Instant,
};

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut data = [0u8; N];
    getrandom::fill(&mut data).map_err(|_| io::Error::other("OS randomness unavailable"))?;
    Ok(data)
}
fn full() -> io::Error {
    io::Error::new(ErrorKind::WouldBlock, "socket limit reached")
}

pub(super) fn spawn(
    device: ChannelDevice,
    addresses: Vec<IpCidr>,
    limit: usize,
    backlog: usize,
    buffer: usize,
) -> io::Result<Stack> {
    let runtime =
        Handle::try_current().map_err(|_| io::Error::other("build inside a Tokio runtime"))?;
    let cfg = Config {
        random_seed: u64::from_ne_bytes(random()?),
        ..Default::default()
    };
    let mut iface = Interface::new_with_isn_key(cfg, Instant::ZERO, random()?);
    iface.update_ip_addrs(|a| *a = addresses);
    let mut sockets = SocketSet::new(Vec::new());
    sockets.set_socket_limit(Some(limit));
    let requests = Arc::new(tokio::sync::Semaphore::new(64));
    let (events, notifications) = mpsc::unbounded_channel();
    let bus = Arc::new(Bus { requests, events });
    let driver = Driver {
        device,
        iface,
        sockets,
        origin: time::Instant::now(),
        buffer,
        backlog,
        serial: 0,
        bus: Arc::downgrade(&bus),
        notifications,
        streams: HashMap::new(),
        passive: HashMap::new(),
        listeners: HashMap::new(),
        ports: HashMap::new(),
        tcp_ports: HashSet::new(),
        udp_ports: HashSet::new(),
        draining: HashSet::new(),
        udp_blocked: HashSet::new(),
        udp_closing: HashSet::new(),
        closing: BTreeSet::new(),
        refill: VecDeque::new(),
    };
    runtime.spawn(driver.run());
    Ok(Stack(bus))
}

struct Listener {
    local: SocketAddr,
    incoming: mpsc::Sender<TcpStream>,
    slots: HashSet<H>,
}
struct Driver {
    device: ChannelDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    origin: time::Instant,
    buffer: usize,
    backlog: usize,
    serial: u64,
    bus: Weak<Bus>,
    notifications: mpsc::UnboundedReceiver<Event>,
    streams: HashMap<H, Flow>,
    passive: HashMap<H, u64>,
    listeners: HashMap<u64, Listener>,
    ports: HashMap<u64, Port>,
    tcp_ports: HashSet<u16>,
    udp_ports: HashSet<u16>,
    draining: HashSet<H>,
    udp_blocked: HashSet<u64>,
    udp_closing: HashSet<u64>,
    closing: BTreeSet<(Instant, H)>,
    refill: VecDeque<u64>,
}

impl Driver {
    fn now(&self) -> Instant {
        Instant::from_duration(self.origin.elapsed())
    }
    fn bus(&self) -> io::Result<Arc<Bus>> {
        self.bus.upgrade().ok_or_else(stopped)
    }
    fn available(&self) -> io::Result<()> {
        if !self.sockets.has_room() {
            return Err(full());
        }
        Ok(())
    }
    fn bind_addr(&self, mut addr: SocketAddr, used: &HashSet<u16>) -> io::Result<SocketAddr> {
        let ip = addr.ip();
        if !self.iface.ip_addrs().iter().any(|c| {
            c.address() == ip || ip.is_unspecified() && c.address().is_ipv4() == ip.is_ipv4()
        }) {
            return Err(ErrorKind::AddrNotAvailable.into());
        }
        if addr.port() == 0 {
            let start = u16::from_ne_bytes(random()?) & 0x3fff;
            let port = (0..16384)
                .map(|i| 49152 + ((start + i) & 0x3fff))
                .find(|p| !used.contains(p))
                .ok_or(ErrorKind::AddrNotAvailable)?;
            addr.set_port(port);
        } else if used.contains(&addr.port()) {
            return Err(ErrorKind::AddrInUse.into());
        }
        Ok(addr)
    }
    fn add_tcp(&mut self, s: tcp::Socket) -> H {
        let h = self.sockets.add(s);
        self.sockets.get_mut::<tcp::Socket>(h).observe_io(Some(h));
        h
    }
    fn connect(&mut self, peer: SocketAddr) -> io::Result<TcpStream> {
        let bus = self.bus()?;
        if peer.port() == 0 || peer.ip().is_unspecified() || peer.ip().is_multicast() {
            return Err(invalid("invalid TCP peer"));
        }
        self.available()?;
        let ip = self
            .iface
            .context()
            .source_for(peer.ip())
            .ok_or(ErrorKind::AddrNotAvailable)?;
        let local = self.bind_addr(SocketAddr::new(ip, 0), &self.tcp_ports)?;
        let mut s = tcp::Socket::new(self.buffer, self.buffer);
        s.try_connect(self.iface.context(), peer, local)
            .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        let h = self.add_tcp(s);
        self.tcp_ports.insert(local.port());
        let (mut flow, stream) = Flow::new(bus, h, self.sockets.get(h), self.buffer);
        flow.ephemeral = Some(local.port());
        self.streams.insert(h, flow);
        Ok(stream)
    }
    fn listen(&mut self, addr: SocketAddr) -> io::Result<TcpListener> {
        let bus = self.bus()?;
        let local = self.bind_addr(addr, &self.tcp_ports)?;
        self.available()?;
        self.serial += 1;
        let id = self.serial;
        let (incoming, rx) = mpsc::channel(self.backlog);
        self.listeners.insert(
            id,
            Listener {
                local,
                incoming,
                slots: HashSet::new(),
            },
        );
        self.tcp_ports.insert(local.port());
        // Reserve at most the available slots, never evict live connections.
        for _ in 0..self.backlog {
            if !self.sockets.has_room() {
                break;
            }
            self.arm(id);
        }
        Ok(TcpListener {
            bus,
            local,
            id,
            incoming: Mutex::new(rx),
        })
    }
    fn arm(&mut self, id: u64) {
        let Some(listener) = self.listeners.get(&id) else {
            return;
        };
        if !self.sockets.has_room() {
            self.refill.push_back(id);
            return;
        }
        let mut s = tcp::Socket::new(self.buffer, self.buffer);
        s.set_bind_priority(0, id, !listener.local.ip().is_unspecified());
        s.listen_queued(listener.local, 1)
            .expect("validated listener");
        let h = self.add_tcp(s);
        self.passive.insert(h, id);
        self.listeners.get_mut(&id).unwrap().slots.insert(h);
    }
    fn bind_udp(&mut self, addr: SocketAddr) -> io::Result<UdpSocket> {
        let bus = self.bus()?;
        let local = self.bind_addr(addr, &self.udp_ports)?;
        self.available()?;
        self.serial += 1;
        let id = self.serial;
        let mut s = udp::Socket::new(PacketQueue::new(32, 65536), PacketQueue::new(32, 65536));
        s.bind(local).map_err(|_| invalid("invalid UDP binding"))?;
        s.observe_readable(id);
        let h = self.sockets.add(s);
        self.udp_ports.insert(local.port());
        let (port, socket) = Port::new(id, local, h, bus);
        self.ports.insert(id, port);
        Ok(socket)
    }
    fn request(&mut self, cmd: Request) {
        match cmd {
            Request::Connect(addr, reply) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.connect(addr));
                }
            }
            Request::Listen(addr, reply) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.listen(addr));
                }
            }
            Request::Bind(addr, reply) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.bind_udp(addr));
                }
            }
        }
    }
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Open(req, _permit) => self.request(req),
            Event::Stop => return false,
            Event::Tcp(h) => self.tcp(h, true),
            Event::Refill(id) => self.arm(id),
            Event::DropListener(id) => {
                if let Some(l) = self.listeners.remove(&id) {
                    self.tcp_ports.remove(&l.local.port());
                    self.refill.retain(|v| *v != id);
                    for h in l.slots {
                        self.passive.remove(&h);
                        self.sockets.remove(h);
                    }
                }
            }
            Event::Udp(id) => self.udp(id, true),
            Event::DropUdp(id) => {
                // The last send may still be in the same batch as Drop.
                // Give TCP/IP a turn to emit even a zero-length datagram.
                self.udp(id, false);
                self.udp_closing.insert(id);
            }
        }
        true
    }
    fn finish_udp(&mut self) {
        self.udp_closing.retain(|id| {
            if self.udp_blocked.contains(id) {
                return true;
            }
            if let Some(p) = self.ports.remove(id) {
                self.udp_ports.remove(&p.local.port());
                self.sockets.remove(p.handle);
            }
            false
        })
    }
    fn udp(&mut self, id: u64, event: bool) {
        if let Some(p) = self.ports.get_mut(&id) {
            if p.service(self.sockets.get_mut(p.handle), event) {
                self.udp_blocked.insert(id);
            } else {
                self.udp_blocked.remove(&id);
            }
        }
    }
    fn tcp(&mut self, h: H, event: bool) {
        if let Some(&id) = self.passive.get(&h) {
            let Some(bus) = self.bus.upgrade() else {
                return;
            };
            let s = self.sockets.get_mut::<tcp::Socket>(h);
            if !s.accept_ready() {
                return;
            }
            s.leave_accept_queue();
            let l = self.listeners.get_mut(&id).unwrap();
            l.slots.remove(&h);
            self.passive.remove(&h);
            let (flow, stream) = Flow::new(bus, h, s, self.buffer);
            self.streams.insert(h, flow);
            // A replacement slot is armed only when accept consumes this item.
            let _ = l.incoming.try_send(stream);
        }
        let now = self.now();
        let Some(flow) = self.streams.get_mut(&h) else {
            return;
        };
        let s = self.sockets.get_mut::<tcp::Socket>(h);
        let status = flow.service(s, self.buffer, event);
        if status.draining {
            self.draining.insert(h);
        } else {
            self.draining.remove(&h);
        }
        if status.gone {
            match s.state() {
                tcp::State::Closed | tcp::State::SynSent | tcp::State::SynReceived => {
                    self.retire(h)
                }
                tcp::State::TimeWait => {}
                _ if flow.closing.is_none() => {
                    let at = now + Duration::from_secs(60);
                    flow.closing = Some(at);
                    self.closing.insert((at, h));
                }
                _ => {}
            }
        }
    }
    fn retire(&mut self, h: H) {
        if let Some(flow) = self.streams.remove(&h) {
            if let Some(port) = flow.ephemeral {
                self.tcp_ports.remove(&port);
            }
            if let Some(at) = flow.closing {
                self.closing.remove(&(at, h));
            }
            self.draining.remove(&h);
            self.sockets.remove(h);
        }
    }
    fn maintain(&mut self, now: Instant) {
        while let Some(&(at, h)) = self.closing.first() {
            if at > now {
                break;
            }
            self.closing.pop_first();
            if self.sockets.get::<tcp::Socket>(h).state() != tcp::State::TimeWait {
                self.retire(h)
            }
        }
        while self.sockets.has_room() {
            let Some(id) = self.refill.pop_front() else {
                break;
            };
            self.arm(id);
        }
    }
    async fn run(mut self) {
        let mut ready = Vec::new();
        let mut datagrams = Vec::new();
        let mut next_event = None;
        loop {
            // Bound work before handing the executor back to other tasks.
            // Process UDP teardown before a later bind of that port.
            for _ in 0..128 {
                let Some(e) = next_event
                    .take()
                    .or_else(|| self.notifications.try_recv().ok())
                else {
                    break;
                };
                let closing = matches!(e, Event::DropUdp(_));
                if !self.event(e) {
                    return;
                }
                if closing {
                    break;
                }
            }
            if self.notifications.is_closed() || self.device.tx.is_closed() {
                return;
            }
            let now = self.now();
            self.maintain(now);
            let progress = self.iface.poll(now, &mut self.device, &mut self.sockets);
            if !progress.blocked && !progress.budget_exhausted {
                self.finish_udp();
            }
            ready.extend(self.iface.drain_tcp_ready());
            // A cumulative ACK can empty an already-writable queue without
            // changing its readiness edge. Only revisit explicit drain waiters.
            if progress.received != 0 {
                ready.extend(
                    self.draining
                        .iter()
                        .copied()
                        .filter(|&h| self.sockets.get::<tcp::Socket>(h).send_queue() == 0),
                )
            }
            for h in ready.drain(..) {
                self.tcp(h, false)
            }
            datagrams.extend(self.iface.drain_udp_readable());
            if progress.transmitted != 0 {
                datagrams.extend(self.udp_blocked.iter().copied())
            }
            for id in datagrams.drain(..) {
                self.udp(id, false)
            }
            let timer = if progress.blocked {
                None
            } else {
                self.iface.poll_at(now, &mut self.sockets)
            };
            let deadline = timer
                .into_iter()
                .chain(self.closing.first().map(|v| v.0))
                .min();
            let due = !progress.blocked
                && (progress.budget_exhausted || deadline.is_some_and(|t| t <= now));
            let sleep = async {
                if due {
                    tokio::task::yield_now().await
                } else if let Some(at) = deadline {
                    time::sleep_until(self.origin + Duration::from_micros(at.total_micros())).await
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                event = self.notifications.recv() => match event {
                    Some(e) => next_event=Some(e),
                    None => return,
                },
                packet = self.device.rx.recv() => match packet {
                    Some(p) => self.device.push(p),
                    None => return,
                },
                credit = async { self.device.tx.reserve().await.is_ok() }, if progress.blocked => {
                    if !credit { return }
                },
                _ = self.device.tx.closed() => return,
                _ = sleep => {}
            }
        }
    }
}
