# trames-tcpip

A caller-driven Rust TCP/IP stack for virtual networks and freestanding kernels.
The crates use `no_std` and `alloc`. The application supplies packets, monotonic
time, and optional receive timestamps. The library opens no host sockets and
does not start threads.

* `trames-tcpip-wire` supplies borrowed packet views, emitters, incremental and
  scatter/gather checksums, and reusable packet storage. Parsing and checksum
  policy are separate. A truncated ICMP quote is never a complete datagram.
* `trames-tcpip-core` owns transport state and the IP device interface. Device
  implementations exchange layer-three datagrams and report backpressure
  without taking a second copy.

The first integration target is Trames Runtime. A TUN adapter can use the
same IP interface. Platform adapters, Linux ABI objects, and application
egress policy belong to callers.

Run `cargo test --workspace --locked` and
`cargo clippy --workspace --all-targets -- -D warnings`.
Dual licensed under Apache-2.0 or MIT.
