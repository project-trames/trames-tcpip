use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};
use trames_tcpip_tokio::{ChannelDevice, MemoryDevice, Stack, TcpListener, TcpStream, UdpSocket};

const SERVER: &str = "192.0.2.1:8080";
fn pair() -> (Stack, Stack) {
    let (a, b) = MemoryDevice::pair();
    (
        Stack::new(a, "192.0.2.1/24").unwrap(),
        Stack::new(b, "192.0.2.2/24").unwrap(),
    )
}

async fn bounded(test: impl Future<Output = io::Result<()>>) {
    timeout(Duration::from_secs(10), test)
        .await
        .expect("network stalled")
        .unwrap()
}
#[test]
fn owned_types_and_config_errors() {
    fn owned<T: Send + Sync + Unpin + 'static>() {}
    owned::<Stack>();
    owned::<TcpStream>();
    owned::<TcpListener>();
    owned::<UdpSocket>();
    assert!(Stack::builder().address("127.0.0.1/33").is_err());
    assert!(Stack::new(MemoryDevice::pair().0, "192.0.2.1/24").is_err());
    assert!(MemoryDevice::with_capacity(0, 1500).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn independent_streams_split_echo_half_close_and_rearm() {
    bounded(async {
        let (server, client) = pair();
        let l = Arc::new(server.listen("0.0.0.0:8080").await?);
        let mut jobs = tokio::task::JoinSet::new();
        for i in 0..48u8 {
            let l = l.clone();
            jobs.spawn(async move {
                let (s, peer) = l.accept().await?;
                assert_eq!(s.peer_addr(), peer);
                let (mut r, mut w) = s.into_split();
                tokio::io::copy(&mut r, &mut w).await?;
                w.shutdown().await
            });
            let client = client.clone();
            jobs.spawn(async move {
                let mut s = client.connect(SERVER).await?;
                let data = vec![i; 4096 + usize::from(i) * 13];
                s.write_all(&data).await?;
                s.flush().await?;
                s.drain().await?;
                s.shutdown().await?;
                assert_eq!(
                    s.write(b"no").await.unwrap_err().kind(),
                    ErrorKind::BrokenPipe
                );
                let mut reply = Vec::new();
                s.read_to_end(&mut reply).await?;
                assert_eq!(data, reply);
                Ok(())
            });
        }
        while let Some(r) = jobs.join_next().await {
            r.unwrap()?
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn udp_empty_truncated_cancelled_and_concurrent() {
    bounded(async {
        let (server, client) = pair();
        let a = server.bind_udp(SERVER).await?;
        let b = Arc::new(client.bind_udp("192.0.2.2:0").await?);
        let mut buf = [0; 3];
        assert!(
            timeout(Duration::from_millis(5), a.recv_from(&mut buf))
                .await
                .is_err()
        );
        for data in [&b""[..], b"hello", b"end"] {
            assert_eq!(b.send_to(data, SERVER).await?, data.len());
            let (n, addr) = a.recv_from(&mut buf).await?;
            assert_eq!(addr, b.local_addr());
            assert_eq!(&buf[..n], &data[..data.len().min(3)]);
        }
        let mut jobs = tokio::task::JoinSet::new();
        for i in 0..12u8 {
            let b = b.clone();
            jobs.spawn(async move { b.send_to(&[i], SERVER).await.unwrap() });
        }
        let mut seen = vec![];
        for _ in 0..12 {
            assert_eq!(a.recv_from(&mut buf).await?.0, 1);
            seen.push(buf[0]);
        }
        seen.sort();
        assert_eq!(seen, (0..12).collect::<Vec<_>>());
        assert!(b.send_to(&[0; 65508], SERVER).await.is_err());
        assert!(b.send_to(&[], "[::1]:42").await.is_err());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn blocked_writer_does_not_stop_another_stream_or_lose_data() {
    bounded(async {
        let (a, b) = MemoryDevice::with_capacity(2, 1500)?;
        let make = |d, ip| {
            Stack::builder()
                .device(d)
                .address(ip)?
                .tcp_buffer(4096)
                .build()
        };
        let server = make(a, "192.0.2.1/24")?;
        let client = make(b, "192.0.2.2/24")?;
        let l = server.listen(SERVER).await?;
        let mut c = client.connect(SERVER).await?;
        let (mut s, _) = l.accept().await?;
        let data = vec![11; 256 * 1024];
        let mut written = 0;
        let blocked = timeout(Duration::from_millis(35), async {
            while written < data.len() {
                written += c.write(&data[written..]).await.unwrap();
            }
        })
        .await;
        assert!(blocked.is_err() && written > 0);
        let mut other = client.connect(SERVER).await?;
        let (mut recv, _) = l.accept().await?;
        other.write_all(b"x").await?;
        assert_eq!(recv.read_u8().await?, b'x');
        let reader = tokio::spawn(async move {
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            out
        });
        c.write_all(&data[written..]).await?;
        c.shutdown().await?;
        assert_eq!(reader.await.unwrap(), data);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn channel_device_exchanges_real_ip_and_detects_link_loss() {
    bounded(async {
        let (in_tx, rx) = mpsc::channel(2);
        let (tx, mut out_rx) = mpsc::channel(1);
        let stack = Stack::new(ChannelDevice::new(rx, tx, 1500)?, "192.0.2.1/24")?;
        let u = stack.bind_udp(SERVER).await?;
        for i in 0..8u8 {
            u.send_to(&[i], SERVER).await?;
        }
        for i in 0..8u8 {
            let packet = out_rx.recv().await.unwrap();
            assert_eq!(packet[0] >> 4, 4);
            assert_eq!(packet[9], 17);
            assert_eq!(packet.last(), Some(&i));
            in_tx.send(packet).await.unwrap();
            let mut buf = [0];
            assert_eq!(u.recv_from(&mut buf).await?.0, 1);
            assert_eq!(buf, [i]);
        }
        drop(in_tx);
        stack.closed().await;
        assert!(u.recv_from(&mut [0]).await.is_err());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn cancellation_errors_and_driver_shutdown() {
    bounded(async {
        let (s, c) = pair();
        assert!(matches!(c.connect(SERVER).await,Err(e) if e.kind()==ErrorKind::ConnectionRefused));
        let l = s.listen(SERVER).await?;
        assert!(matches!(s.listen(SERVER).await,Err(e) if e.kind()==ErrorKind::AddrInUse));
        assert!(timeout(Duration::from_millis(5), l.accept()).await.is_err());
        let mut client = c.connect(SERVER).await?;
        let (mut server, _) = l.accept().await?;
        assert!(
            timeout(Duration::from_millis(5), server.read_u8())
                .await
                .is_err()
        );
        client.write_u8(42).await?;
        assert_eq!(server.read_u8().await?, 42);
        let udp = s.bind_udp(SERVER).await?;
        let (read, accept, datagram, ()) = tokio::join!(
            server.read_u8(),
            l.accept(),
            async { udp.recv_from(&mut [0]).await },
            s.shutdown()
        );
        assert!(read.is_err() && accept.is_err() && datagram.is_err());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn ipv6_numeric_endpoints() {
    bounded(async {
        let (a, b) = MemoryDevice::pair();
        let server = Stack::new(a, "2001:db8::1/64")?;
        let client = Stack::new(b, "2001:db8::2/64")?;
        let l = server.listen("[2001:db8::1]:0").await?;
        let addr: SocketAddr = l.local_addr();
        let mut s = client.connect(addr).await?;
        let (mut p, _) = l.accept().await?;
        s.write_all(b"hi").await?;
        let mut buf = [0; 2];
        p.read_exact(&mut buf).await?;
        assert_eq!(&buf, b"hi");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn one_slot_connect_cancellation_purges_the_handshake() {
    bounded(async {
        let (_in_tx, rx) = mpsc::channel(1);
        let (tx, mut outbound) = mpsc::channel(1);
        let stack = Stack::builder()
            .device(ChannelDevice::new(rx, tx, 1500)?)
            .address("192.0.2.2/24")?
            .socket_limit(1)
            .build()?;
        for _ in 0..32 {
            tokio::select! {
                result=stack.connect(SERVER)=>panic!("unexpected result {:?}",result.err()),
                packet=outbound.recv()=>assert_eq!(packet.unwrap()[9],6),
            }
        }
        let _udp = stack.bind_udp("0.0.0.0:0").await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn one_listener_slot_handles_repeated_clients() {
    bounded(async {
        let (a, b) = MemoryDevice::pair();
        let s = Stack::builder()
            .device(a)
            .address("192.0.2.1/24")?
            .backlog(1)
            .build()?;
        let c = Stack::new(b, "192.0.2.2/24")?;
        let listener = s.listen(SERVER).await?;
        for i in 0..20u8 {
            let mut client = c.connect(SERVER).await?;
            let (mut stream, _) = listener.accept().await?;
            stream.write_u8(i).await?;
            assert_eq!(client.read_u8().await?, i);
        }
        drop(listener);
        let _new = s.listen(SERVER).await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn full_duplex_over_a_single_frame_link() {
    bounded(async {
        let (a, b) = MemoryDevice::with_capacity(1, 1500)?;
        let s = Stack::new(a, "192.0.2.1/24")?;
        let c = Stack::new(b, "192.0.2.2/24")?;
        let listener = s.listen(SERVER).await?;
        let client = c.connect(SERVER).await?;
        let (server, _) = listener.accept().await?;
        async fn exchange(stream: TcpStream, byte: u8) -> io::Result<()> {
            let (mut r, mut w) = stream.into_split();
            let mut out = Vec::new();
            let data = vec![byte; 128 * 1024];
            let tx = async {
                w.write_all(&data).await?;
                w.shutdown().await
            };
            let rx = async {
                r.read_to_end(&mut out).await?;
                Ok(())
            };
            tokio::try_join!(tx, rx)?;
            assert_eq!(out, vec![3 - byte; data.len()]);
            Ok(())
        }
        tokio::try_join!(exchange(server, 1), exchange(client, 2))?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn send_then_drop_udp_keeps_admitted_packets() {
    bounded(async {
        let (server, client) = pair();
        let recv = server.bind_udp(SERVER).await?;
        let send = client.bind_udp("192.0.2.2:0").await?;
        send.send_to(b"final", SERVER).await?;
        drop(send);
        let mut buf = [0; 5];
        timeout(Duration::from_millis(300), recv.recv_from(&mut buf))
            .await
            .unwrap()?;
        assert_eq!(&buf, b"final");
        Ok(())
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn retransmit_timer_and_no_retries_after_cancel() {
    let (_input, rx) = mpsc::channel(4);
    let (tx, mut packets) = mpsc::channel(4);
    let s = Stack::new(ChannelDevice::new(rx, tx, 1500).unwrap(), "192.0.2.1/24").unwrap();
    {
        let open = s.connect("192.0.2.2:80");
        tokio::pin!(open);
        for _ in 0..2 {
            tokio::select! {
                _=&mut open=>panic!("no peer"),
                p=packets.recv()=>assert_eq!(p.unwrap()[33]&2,2),
                _=tokio::time::sleep(Duration::from_secs(2))=>panic!("missing SYN"),
            }
        }
    }
    let _barrier = s.bind_udp("192.0.2.1:0").await.unwrap();
    tokio::time::advance(Duration::from_secs(10)).await;
    tokio::task::yield_now().await;
    assert!(packets.is_empty());
}

#[tokio::test]
async fn bidirectional_copy_and_reply_after_fin() {
    bounded(async {
        let (server, client) = pair();
        let l = server.listen(SERVER).await?;
        let mut client = client.connect(SERVER).await?;
        let (mut stream, _) = l.accept().await?;
        let (mut adapter, mut service) = tokio::io::duplex(32);
        let copy =
            tokio::spawn(
                async move { tokio::io::copy_bidirectional(&mut stream, &mut adapter).await },
            );
        client.write_all(b"request").await?;
        client.shutdown().await?;
        let mut data = Vec::new();
        service.read_to_end(&mut data).await?;
        assert_eq!(data, b"request");
        service.write_all(b"response").await?;
        service.shutdown().await?;
        let mut response = Vec::new();
        client.read_to_end(&mut response).await?;
        assert_eq!(response, b"response");
        assert_eq!(copy.await.unwrap()?, (7, 8));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn rebind_single_udp_slot_and_send_zero_length_before_drop() {
    bounded(async {
        let (a, b) = MemoryDevice::pair();
        let s = Stack::builder()
            .device(a)
            .address("192.0.2.1/24")?
            .socket_limit(1)
            .build()?;
        let c = Stack::new(b, "192.0.2.2/24")?;
        let socket = c.bind_udp("192.0.2.2:3123").await?;
        for _ in 0..8 {
            let sender = s.bind_udp(SERVER).await?;
            sender.send_to(&[], socket.local_addr()).await?;
            drop(sender);
        }
        for _ in 0..8 {
            let (n, addr) = socket.recv_from(&mut [0; 1]).await?;
            assert_eq!((n, addr), (0, SERVER.parse().unwrap()));
        }
        Ok(())
    })
    .await
}
