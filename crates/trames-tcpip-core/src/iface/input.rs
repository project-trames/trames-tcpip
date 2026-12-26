use super::{table::Key, *};
use crate::socket::{affinity, udp};
use crate::wire::{icmp, transport};

impl Interface {
    pub(super) fn raw_input(
        &mut self,
        sockets: &mut SocketSet<'_>,
        bytes: &[u8],
        h: IpHeader,
        meta: PacketMeta,
    ) -> bool {
        let mut handled = false;
        sockets.deliver(Key::Raw(h.source.is_ipv6(), h.protocol), |socket| {
            if let Socket::Raw(s) = socket {
                handled |= s.enqueue_ip_packet(
                    bytes,
                    meta.ingress_index,
                    (self.cx.config.receive_clock)(),
                );
            }
        });
        handled
    }
    // First rank matching binds. Select a specific reuse group by the
    // winning bind, then use the same rendezvous hash for data and ICMP.
    fn udp_owner(
        &self,
        sockets: &SocketSet<'_>,
        local: SocketAddr,
        peer: SocketAddr,
        interface: u32,
    ) -> Option<SocketHandle> {
        let matches = || {
            sockets
                .candidates(Key::Datagram(local.port()))
                .filter_map(|h| {
                    let (rank, order, group) =
                        sockets.get::<udp::Socket>(h).rank(local, peer, interface)?;
                    Some((rank, order, group, h))
                })
        };
        let (best, _, group, first) = matches().max_by_key(|m| (m.0, m.1))?;
        if group.is_none() {
            return Some(first);
        }
        matches()
            .filter(|m| m.0 == best && m.2 == group)
            .max_by_key(|m| affinity(peer, local, m.1))
            .map(|m| m.3)
    }
    pub(super) fn udp_input(
        &mut self,
        sockets: &mut SocketSet<'_>,
        p: IpPacket<'_>,
        meta: PacketMeta,
        raw: bool,
    ) -> Option<Output> {
        let h = p.header;
        let v4 = h.source.is_ipv4();
        if !transport::valid_checksum(h.source, h.destination, ip::UDP, p.payload) {
            if v4 {
                self.cx.counters.udp_invalid += 1;
            }
            return None;
        }
        let message = transport::Udp::parse(p.payload).ok()?;
        if message.dst_port == 0 {
            return None;
        }
        let peer = SocketAddr::new(h.source, message.src_port);
        let local = SocketAddr::new(h.destination, message.dst_port);
        if let Some(handle) = self.udp_owner(sockets, local, peer, meta.ingress_index) {
            let socket = sockets.get_mut::<udp::Socket>(handle);
            let empty = !socket.can_recv();
            match socket.deliver(
                peer,
                local,
                meta,
                p.payload,
                (self.cx.config.receive_clock)(),
            ) {
                Ok(true) if empty => {
                    if let Some(token) = socket.reader {
                        self.cx.udp_ready.push(token);
                    }
                }
                Err(_) if v4 => self.cx.counters.udp_rcvbuf_errors += 1,
                _ => {}
            }
            return None;
        }
        if h.destination.is_multicast() || matches!(h.destination,IpAddr::V4(a) if a.is_broadcast())
        {
            return None;
        }
        if v4 {
            self.cx.counters.udp_no_ports += 1;
        }
        if raw {
            return None;
        }
        let n = if v4 { 548 } else { 1232 };
        let mut body = Vec::with_capacity(n.min(p.prefix.len() + p.payload.len()));
        body.extend_from_slice(&p.prefix[..n.min(p.prefix.len())]);
        body.extend_from_slice(&p.payload[..(n - body.len()).min(p.payload.len())]);
        self.icmp_reply(
            h,
            icmp::Message {
                kind: if v4 { 3 } else { 1 },
                code: if v4 { 3 } else { 4 },
                parameter: [0; 4],
                data: &body,
            },
        )
    }
    fn icmp_reply(&self, h: IpHeader, m: icmp::Message<'_>) -> Option<Output> {
        if h.source.is_unspecified() || h.source.is_multicast() || h.destination.is_multicast() {
            return None;
        }
        let mut reply = IpHeader::new(
            h.destination,
            h.source,
            if h.source.is_ipv4() {
                ip::ICMP
            } else {
                ip::ICMPV6
            },
        );
        reply.traffic_class = h.traffic_class;
        let n = reply.size();
        let mut bytes = vec![0; n + 8 + m.data.len()];
        reply.emit(&mut bytes, 8 + m.data.len()).ok()?;
        m.emit(reply.source, reply.destination, &mut bytes[n..])
            .ok()?;
        Some((bytes, PacketMeta::default()))
    }
    pub(super) fn icmp_input(
        &mut self,
        sockets: &mut SocketSet<'_>,
        p: IpPacket<'_>,
        meta: PacketMeta,
    ) -> Option<Output> {
        let h = p.header;
        if !icmp::valid_checksum(h.source, h.destination, p.payload) {
            return None;
        }
        let msg = icmp::Message::parse(p.payload).ok()?;
        let v4 = h.source.is_ipv4();
        match (v4, msg.kind) {
            (true, 8) | (false, 128) if msg.code == 0 => {
                return self.icmp_reply(
                    h,
                    icmp::Message {
                        kind: if v4 { 0 } else { 129 },
                        ..msg
                    },
                );
            }
            (true, 0) | (false, 129) => {
                sockets.deliver(Key::Echo(msg.identifier()), |socket| {
                    if let Socket::Icmp(s) = socket {
                        s.deliver(h, meta, p.payload, (self.cx.config.receive_clock)());
                    }
                });
            }
            (true, 3) | (false, 1) => {
                let quote = msg.quote().ok()?;
                let q = quote.header;
                let data = quote.payload;
                if q.source != h.destination
                    || data.len() < 8
                    || quote.fragment.is_some_and(|f| f.offset != 0)
                {
                    return None;
                }
                let report = |socket: &Socket| {
                    let observer = match socket {
                        Socket::Raw(s) => s.errors.as_ref(),
                        Socket::Icmp(s) => s.errors.as_ref(),
                        _ => None,
                    };
                    if let Some(observer) = observer {
                        observer.unreachable(&h, &q, msg.code, data, meta.ingress_index);
                    }
                };
                sockets.deliver(Key::Raw(q.source.is_ipv6(), q.protocol), |s| report(s));
                if matches!(q.protocol, ip::ICMP | ip::ICMPV6) {
                    sockets.deliver(Key::Echo(u16::from_be_bytes([data[4], data[5]])), |s| {
                        report(s)
                    });
                }
                if q.protocol == ip::UDP {
                    let local = SocketAddr::new(q.source, u16::from_be_bytes([data[0], data[1]]));
                    let peer =
                        SocketAddr::new(q.destination, u16::from_be_bytes([data[2], data[3]]));
                    let n = usize::from(u16::from_be_bytes([data[4], data[5]]));
                    if n >= 8
                        && let Some(handle) =
                            self.udp_owner(sockets, local, peer, meta.ingress_index)
                    {
                        sockets.get::<udp::Socket>(handle).report(
                            h.source,
                            peer,
                            msg.code,
                            &data[8..n.min(data.len())],
                        );
                    }
                }
            }
            _ => {}
        }
        None
    }
}
