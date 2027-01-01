# trames-tcpip-tokio

Owned Tokio streams, listeners and datagrams over an IP packet link.
Two memory endpoints run real TCP/IP state machines in one process. No
host sockets, virtual network interfaces or privileges are required.

This directory is its own Cargo workspace with a separate lockfile. The
adapter uses the public API of `trames-tcpip-core` with default features
disabled. Core and wire keep their own dependency graph and release process.

## Try it

From the repository root run the echo example on a Tokio current-thread
runtime with timers enabled.

```sh
cd adapters/trames-tcpip-tokio
cargo run --locked --example echo
```

To use the development version from a sibling checkout, add the following
dependencies to the application.

```toml
[dependencies]
trames-tcpip-tokio = { path = "../trames-tcpip/adapters/trames-tcpip-tokio" }
tokio = { version = "1.54", features = ["rt", "time", "macros", "io-util"] }
```

The [complete echo example](examples/echo.rs) opens a listener, moves it
into a separate task and echoes through `tokio::io::copy`. Here is a
smaller exchange using the same two endpoints.

```rust
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use trames_tcpip_tokio::{MemoryDevice, Stack};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let (a, b) = MemoryDevice::pair();
    let server = Stack::new(a, "192.0.2.1/24")?;
    let client = Stack::new(b, "192.0.2.2/24")?;
    let listener = server.listen("192.0.2.1:8080").await?;

    let mut request = client.connect(listener.local_addr()).await?;
    let (mut response, peer) = listener.accept().await?;
    request.write_all(b"hello").await?;
    let mut data = [0; 5];
    response.read_exact(&mut data).await?;
    assert_eq!(&data, b"hello");
    println!("received five bytes from {peer}");
    Ok(())
}
```

## Sockets and tasks

- Clone `Stack` to open sockets from separate tasks. A `TcpStream` owns its
  handle and implements `AsyncRead` and `AsyncWrite`. Use `split` for borrowed
  halves or `into_split` to move each half to a separate task. Call
  `shutdown().await` on the writer to request FIN while retaining the reader.
  Dropping one Tokio split half alone leaves the shared stream alive.
- `flush` waits for staged bytes to enter the core TCP queue. `drain` waits
  for cumulative acknowledgement by the remote TCP stack. Neither implies
  the remote application read the bytes. Stream shutdown flushes and asks
  TCP to half-close. Read until EOF for the remote half-close.
- `tokio::time::timeout` can wrap individual operations. A pending single
  read, write, accept or datagram receive consumes nothing. Cancelling
  `write_all` can leave a prefix queued. A cancelled connect releases its
  pending slot. Packets already submitted to the device cannot be recalled.
- `stack.bind_udp(addr).await?` returns a `UdpSocket` with `send_to` and
  `recv_from`. Share it with `Arc`. A short receive buffer discards the
  suffix. A successful send accepts the complete datagram locally.
- Use numeric IPv4 or bracketed IPv6 addresses, `SocketAddr`, or an IP and
  port tuple. Each stack reserves a port across its addresses per protocol.
  Port zero on a bind selects a free port in 49152–65535. There is no host
  DNS fallback. All traffic goes through the supplied link.
- The driver runs until the last application handle is dropped, a channel
  disconnects, or `stack.shutdown().await` stops the entire interface.
  Keep a stack handle during graceful teardown. Explicit stack shutdown
  aborts outstanding work. `stack.closed().await` observes termination.

## Devices and limits

`MemoryDevice::pair()` creates cross-connected links with MTU 1500 and
256 packets per direction. Use `MemoryDevice::with_capacity(packets, mtu)`
to change them. For an existing packet source pass two bounded Tokio channels
to `ChannelDevice::new(inbound_rx, outbound_tx, mtu)`. Each item is one
`Vec<u8>` containing a complete IP packet, without an Ethernet header.
Provide a link MTU of at least 1280 for IPv6. Input larger than MTU is
discarded. The driver retries a retained transmission when the channel
becomes writable. While stalled, it can receive up to one extra channel
of input to allow full-duplex progress. Overflow drops incoming packets.

`Stack::builder().device(link).address("192.0.2.1/24")?` accepts repeated
addresses and the following options before `.build()?`.

| Option | Default | Meaning |
| --- | ---: | --- |
| `socket_limit` | 4096 | Total core slots including backlog, UDP and closing TCP sockets |
| `backlog` | 128 | Passive slots per listener, limited by available slots |
| `tcp_buffer` | 65536 | Bytes per direction in **each** of the adapter and TCP queues |

Each accepted stream leaves the listener pool. Consuming an accept rearms
one slot when capacity permits. A full table can return `WouldBlock` on a
new open. Abandoned TCP closes have a 60-second limit. TCP controls its own
TIME_WAIT timer. UDP uses 32 datagrams per direction in the adapter and a
separate 32-record, 64 KiB budget per direction in core.

One Tokio task owns the interface and socket table. It follows readiness
notifications and protocol deadlines, with separate wakers and bounded
staging buffers for each stream. There is no thread or task per packet.
Multiple application tasks run concurrently. A single driver processes
the protocol work for its stack. The adapter uses OS randomness through
`getrandom` for the interface key, seed and ephemeral port selection.

## Verify

```sh
cargo fmt -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --release --locked
cargo run --example echo --locked
```

The [integration tests](tests/network.rs) cover multiple Tokio workers,
concurrent accepts, rebinds, cancellation, retransmission under a paused
clock, a slow reader, one-frame links, FIN, IPv6, UDP and bidirectional
copy. Run these commands in this directory separately from core CI.

Licensed under Apache-2.0 OR MIT.
