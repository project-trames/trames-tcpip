# IPv6 host configuration checks

See the [integration guide](../../docs/ipv6.md) for the optional services and
the caller's responsibilities. The measurements below are from local
AArch64 macOS and Linux runs. Each row describes a separate check.

| Check | Observed result |
| --- | --- |
| Default and all-feature tests | 160 and 203 passed respectively on each host |
| Extended release tests | All 11 passed on macOS. Four recovery sweeps ran 65,536 cases each |
| Native IPv6 source choice | All 11 [Linux selections](linux-sources.tsv) matched the Rust policy |
| SLAAC and DHCPv4 | Dual-stack TCP, UDP, ICMP, UDP segmentation and recovery after loss passed |
| Information-only DHCPv6 | Dual stack with loss and IPv6-only with ECN and path MTU changes passed |
| Managed DHCPv6 | IPv6-only and dual stack passed. The client held an IA_NA /128 and a SLAAC /64 simultaneously |
| Renewals during traffic | DHCPv4 and DHCPv6 both renewed with the persistent IPv4 and IPv6 connections open |

## Reproduce the portable checks

Run in the workspace root. The default test suite marks the 11 long tests
as ignored. The final command runs those explicitly.

```sh
cargo test --workspace --locked
cargo test --workspace --all-features --locked
cargo +1.88.0 check --workspace --locked --all-features --all-targets
TRAMES_TCP_SWEEP=65536 cargo test --locked --release --all-features \
  --test streams -- --ignored --test-threads=1 --nocapture
```

The [autoconfiguration tests](../../crates/trames-tcpip-core/tests/autoconf)
use a caller-controlled clock and complete Ethernet frames. They cover
independent prefix, route and resolver expiry, overlapping prefixes, a bound
source on multiple uplinks, neighbor failure and recovery, router withdrawal,
temporary address rotation and collisions, and IA_NA renewal, rebind and
decline. One-frame queues check that duplicate detection starts on driver
acceptance and that expired or superseded packets do not leave the device.
Link restart discards unresolved and blocked output before reacquisition.
The [datagram tests](../../crates/trames-tcpip-core/tests/datagrams.rs)
exercise an IPv6 MTU drop with an already blocked fragment.

The 32-bit WASI comparison in [check-width.sh](../check-width.sh) passed.
Freestanding library builds passed for AArch64, x86-64, Thumb v6-M, Thumb
v7E-M, RISC-V 32, big-endian ARMv7-R and wasm32v1. These are compile checks.

## Compare against Linux

The [input matrix](../../crates/trames-tcpip-core/tests/ipv6-sources.tsv)
is shared by the Rust test and the Linux socket probe. Each case creates a
dummy link in a fresh network namespace, installs the listed addresses,
connects a UDP socket and checks `getsockname` without sending data.
A leading `!` gives an address a preferred lifetime of zero. No external
network or DNS service is used.

```sh
sources=$(mktemp)
sudo unshare -n python3 -I tests/linux-sources.py > "$sources"
diff -u validation/0.10/linux-sources.tsv "$sources"
```

The Ethernet checks used Linux TAP, iproute2, Python 3 and dnsmasq 2.91
with IPv6 and DHCPv6 enabled. Each invocation runs its own namespace.
The example starts without addresses, waits for duplicate detection, and
checks the acquired addresses, gateways, DNS and search suffix before
opening application connections. The TAP fixture uses fixed identities
for testing. Supply fresh entropy to the client when embedding it.

```sh
cargo build --locked --release --features autoconf --example ip_echo
peer=target/release/examples/ip_echo
check_link() {
    sudo unshare -n sh tests/linux-autoconf.sh "$peer" "$@"
}
check_link --offload --loss
check_link --dhcpv6=stateless --offload --loss
check_link --dhcpv6=stateful --ipv6-only --offload --loss
check_link --dhcpv6=stateful --offload --loss --concurrent
for mode in stateful stateless
do
    check_link "--dhcpv6=$mode" --ipv6-only --offload --concurrent --ecn --pmtu
done
check_link --dhcpv6=stateful --offload --concurrent --soak-seconds 185
```

Both IPv6-only modes handled eight waves of 24 simultaneous streams and
recovered after a 1500 to 1280 byte path MTU change. The managed run used
`2001:db8:1::a` and also retained `2001:db8:1::2`. Information-only mode
used the latter address without a DHCPv6 address lease. Both modes checked
`2001:db8:1::53` and `dev.example` as resolver data.

The 185-second run completed 32,644 rounds, with 4,279,269,316 TCP payload
bytes in each direction per family and 1,022 short connections. The server
logged DHCPREQUEST/DHCPACK and DHCPRENEW/DHCPREPLY during the run. Each
round checked tagged payloads over both persistent connections. The volume
depends on the machine. The multi-router, link replacement and temporary
address lifetime cases use simulated time. Only the source vectors and
the TAP cases above use a Linux kernel peer.
