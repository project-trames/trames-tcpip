# 0.5 validation

The wire comparisons, Linux measurements and original test counts below
use [22c906f](https://github.com/project-trames/trames-tcpip/tree/22c906f9205b452e37d7e3128ae3027df1970474),
vendored in [Trames Runtime bc501b0](https://github.com/project-trames/trames-runtime/tree/bc501b009e396516cd6125ece72e3ee782d60981/vendor/trames-tcpip).
The [portability checks](#portability) cover the two subsequent revisions.
See the [migration guide](migration.md) for source changes, timer behavior
and results from an unmodified 0.1.1 client on Linux.
The scripts and records under `validation/` are separate from the two crates.
The reference systems were ARM64 Linux and Apple Silicon macOS. The Linux
network tests used an isolated VM. Reproduction commands below start in
the workspace root. Use a fresh Linux network namespace per run and keep
Python assertions enabled.

## What passed

| Test | Result | Scope |
|---|---|---|
| [CI](https://github.com/project-trames/trames-tcpip/actions/runs/52084617659) and local crate tests | 118 regular tests and two documentation tests with all features on each host | Rust 1.88, default and optional builds, plus separate freestanding checks |
| [Loss and reordering](../../crates/trames-tcpip-core/tests/streams/impairment.rs) | 1,000,000 seeds, starting at 0 | Bidirectional simulated links with ACK loss, duplicates, jitter and segmentation |
| [Sequence wrap](../../crates/trames-tcpip-core/tests/streams/endurance.rs) | 4 GiB + 196,636 bytes in each direction per connection | IPv4 CUBIC and IPv6 BBR, byte checks, FIN, cleanup and idle timers |
| [Competing flows](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227/flows.csv) | 12 deterministic cases on each host | Lowest Jain index 0.665 when BBR joined CUBIC at 12 Mbit/s, 20 ms and one BDP of queue |
| [Guest images and networking](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227.md) | Two instruction audits, 22 macOS and 372 Linux KVM operations including expected rejections | ARM64 integration runs, x86-64 image build and static checks |

The [normal Rust tests](../../README.md#validation) also advance a virtual clock
across the TCP timestamp wrap. This covers approximately 49.7 days of protocol
time. The three extended tests run separately in release mode.

```sh
TRAMES_TCP_SWEEP=1000000 cargo test --locked --release --test streams extended_recovery_sweep -- --ignored
cargo test --locked --release --test streams sequence_space_wrap_and_orderly_teardown -- --ignored
cargo test --locked --release --test streams competing_congestion_controllers -- --ignored --nocapture
```

## Portability

### TCP window calculations

The 32-bit WASI build passed the original stream assertions but differed
from both ARM64 hosts in one of the 12 simulated bottlenecks. At 48 Mbit/s,
80 ms and one BDP of queue, CUBIC followed by BBR delivered 20.045 and
26.530 Mbit/s with 1,717 and 432 drops. The native results were 17.995 and
28.599 Mbit/s with 1,753 and 832 drops.

[b038264](https://github.com/project-trames/trames-tcpip/commit/b03826466eaa1bedd04c119f633817bbc2423639)
widens intermediate arithmetic for cumulative ACKs and the CUBIC loss
threshold. On WASI, the three new regressions first reproduced the following
differences in bytes. The original loss calculation overflowed in a debug
build. After the change, the printed rates, Jain indices and drop counts
matched across WASI, ARM64 macOS and ARM64 Linux in all 12 trials.

| Case | Before (wasm32) | After (both widths) |
|---|---:|---:|
| CUBIC window after a 200,000-byte ACK | 1,004,294 | 1,005,120 |
| Reno window after a 3,700,000-byte ACK | 4,001,073 | 4,001,350 |
| CUBIC threshold for 1,000,000,009 bytes in flight | overflow | 700,000,006 |

Both ARM64 hosts passed 121 regular tests and two documentation tests.
The million-seed sweep passed again on macOS. Linux TUN repeated both
the 1,500 to 1,280 MTU reduction with ICMP and the silent reduction to
1,320 with ECN, dropped segments, UDP segmentation and concurrent flows.
WASI passed 119 regular tests, two documentation tests and three extended
tests, including the default 1,024-seed sweep and sequence wrap.

### Bare-metal callbacks

[489f919](https://github.com/project-trames/trames-tcpip/commit/489f919d65ee7c9fb0802f32f0d4d42d83fb61bc)
adds support for targets without pointer-width atomic operations.
`socket::Shared` uses `Rc` on those targets. Keep sockets and their observers
in a single execution context. Targets with pointer atomics retain `Arc`.
An external no_std library installed the same filter and error observer
on TCP, UDP, ICMP and raw IP sockets. It compiled on all five targets
below with the optional features enabled. A second build required
`Socket` and `SocketSet` to implement both `Send` and `Sync`.

| Target | Pointer | Cross-context bound |
|---|---|---|
| thumbv6m-none-eabi | Rc | Rejected as expected |
| thumbv7em-none-eabihf | Arc | Accepted |
| armebv7r-none-eabi (big endian) | Arc | Accepted |
| riscv32imac-unknown-none-elf | Arc | Accepted |
| wasm32v1-none | Arc | Accepted |

These are library builds. No firmware was run on a board. Both native
hosts passed 122 regular tests and two documentation tests. WASI passed
120 regular tests, two documentation tests and all three extended tests.
[CI](https://github.com/project-trames/trames-tcpip/actions/runs/52089986448)
checks both Thumb targets. The [Runtime report](https://github.com/project-trames/trames-runtime/blob/45cc460715551d21530bc7c959b51991a2df3a63/docs/validation/trames-tcpip-roadmap-20261227.md)
records the corresponding product library checks.

### Reproduction

Use Node.js 20 or later. The [WASI runner](../wasi-run.cjs) uses a single
thread and a panic aborts the process. The [comparison](../check-width.sh)
therefore skips one thread-spawning test and one panic-unwind test on WASI.
The native suite runs both.

```sh
rustup target add wasm32-wasip1 thumbv6m-none-eabi thumbv7em-none-eabihf
cargo test --workspace --locked --all-features
bash validation/check-width.sh
for target in thumbv6m-none-eabi thumbv7em-none-eabihf; do
  cargo check --workspace --locked --lib --all-features --target "$target"
done
export CARGO_TARGET_WASM32_WASIP1_RUNNER="node --no-warnings $PWD/validation/wasi-run.cjs"
cargo test --workspace --locked --all-features --target wasm32-wasip1 --doc -- --test-threads=1
cargo test --release --locked --all-features --target wasm32-wasip1 --test streams -- --test-threads=1 --ignored
```

## Wire and socket behavior

The [packetdrill matrix](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227/packetdrill.csv)
used one ARM64 packetdrill build with software TUN on four platforms.
Each of native Linux, Linux KVM, macOS Hosted and macOS HVF Guest passed
120 TCP and 37 UDP cases per IP family. All four detected the intentional
UDP length mismatch. The [comparison](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/tests/network/compare-packetdrill.py)
checked packet direction order against Linux and rebuilt each capture from
its own raw IP log. The [evidence summary](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227/packetdrill.json)
records the tool, driver and capture digests. The initial Guest run missed
one inbound ACK timing by 64.791 ms. A full second run passed at the same
50 ms tolerance. The [driver guide](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/tests/network/README.md)
describes the observed packet quotes used in eight ICMP cases.

The [gVisor regression set](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227/gvisor.csv)
used 37 ARM64 binaries. The initial counts were 3,526 passes, 86 skips and
two timeouts. Both IPv6 UDP reuse-port timeouts passed on separate and
grouped reruns with the same 25 s timeout. The cause of the initial
timeouts remains unresolved. See [exceptions and retests](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/docs/validation/trames-tcpip-roadmap-20261227/gvisor-exceptions.csv).
These counts exclude the previous device-only suite.

### One write versus two

In the common packetdrill matrix the sender writes two full segments, then
17 bytes before any ACK. The [additional comparison](single-write.csv)
uses a **single** write of the same total length with TCP_NODELAY. It spans
active and passive open, both IP families and MSS values 256, 536, 1200
and 1440. For each case the native script expects PSH on the second and
third data segments. The three Trames backends expect PSH on the third
only. That one flag is the only script difference. The CSV records both
script digests. A means ACK and PA means PSH plus ACK.

For all 16 cases, the four captures agreed on the three payloads byte for
byte, the sequence offsets and the lengths. The differing PSH position is
observable. These 16 cases are reported separately from the 314 common
positive cases. [RFC 9293 §3.9.1.2](https://www.rfc-editor.org/rfc/rfc9293.html#section-3.9.1.2)
describes the push indication and how a sender may combine successive
pushes. Applications must frame their own messages on a TCP byte stream.

To reproduce this comparison, set `RUNTIME` to a trusted checkout of
[bc501b0](https://github.com/project-trames/trames-runtime/tree/bc501b009e396516cd6125ece72e3ee782d60981).
The [helper](../single-write.py) uses its generator and creates two
isolated copies of the test driver. It checks every generated script against
the SHA-256 values in the CSV before saving it.

```sh
python3 -I -B validation/single-write.py "$RUNTIME" prepare ./single-write
```

Follow the [Runtime packetdrill instructions](https://github.com/project-trames/trames-runtime/blob/bc501b009e396516cd6125ece72e3ee782d60981/tests/network/README.md)
with `single-write/native/tests/network/run-packetdrill.py` on native Linux
and `single-write/trames/tests/network/run-packetdrill.py` on the other
three backends. Use software TUN at 50,000 µs tolerance. Omit `--extended`
to run just these 16 scripts. Bring the four output directories together.
The verifier reconstructs each PCAP from the packet log, checks the fixture
hashes and flags, and compares payloads and relative sequence numbers.

```sh
python3 -I -B validation/single-write.py "$RUNTIME" verify \
  "$NATIVE_OUT" "$KVM_OUT" "$HOSTED_OUT" "$GUEST_OUT"
```

## Sustained Linux traffic

The Linux TUN fixture ran the Rust BBR echo process with a persistent TCP
stream and a connected UDP socket per address family. Each round carried
131,089 verified bytes per family per direction, including the family and
offset at both ends. Round zero and every 16th round checked UDP. Round
zero and every 64th round added one short TCP connection per family.
After shutdown the fixture checked for trailing bytes and EOF.

The fixture also exercises UDP segmentation, eight waves of 24 concurrent
streams, ECN feedback, an explicit path MTU decrease from 1,500 to 1,280
and four dropped TCP segments. These are initial interoperability checks.
The sustained phase has no continuous loss or artificial delay.

```sh
cargo build --release --locked --all-features --example ip_echo
TRAMES_TCP_BBR=1 unshare -Urn python3 -I tests/linux-interop.py \
  target/release/examples/ip_echo --loss --concurrent --ecn --pmtu --offload \
  --soak-seconds 3600 > soak.log
python3 -I -B validation/summarize-soak.py soak.log > sustained.csv
```

The [converter](../summarize-soak.py) checks for a completed run, the
requested duration and consistent cumulative counters before emitting CSV.
The byte counters cover only the two persistent TCP streams.

The [one-hour run](sustained.csv) completed 942,651 rounds in 3,600 s.
Each persistent stream carried 123,571,176,939 bytes in each direction.
Together they exchanged 494,284,707,756 verified payload bytes. Both
streams closed cleanly. The same process served 29,458 short TCP
connections and 117,832 UDP echo checks across both families.

All 120 samples of the Rust process reported 4,252 KiB resident and a
5,772 KiB high-water mark. These are process-level Linux measurements
at roughly 30 s intervals. They include the allocator and the example
program, and cannot detect every change between samples.

## Delayed Linux links

The [fixture](../delayed-echo.py) connects a real Linux TCP stack to
[the Rust example](../../crates/trames-tcpip-core/examples/ip_echo.rs)
over a private TUN device. Linux accepts two concurrent connections from
the example, one per IP family. It sends 3 MiB + 17 different, repeatable
bytes per stream while reading the echo. The test verifies every byte,
half-closes both streams, checks EOF and records FINs in each direction.
The Rust example uses 256 KiB buffers, timestamps and TCP_NODELAY.
Linux uses CUBIC throughout. Only the Rust congestion policy changes.

A serializer in each direction charges the packet's IP length at the
configured rate, then adds half the nominal RTT. Both flows share the
serializer. The queue has no artificial drop threshold. With impairments
enabled, the fixture counts data packets carrying at least 512 payload
bytes separately per direction. Starting at one, it performs these actions
after serialization, in order.

1. Drop packet 21 and every 151st such packet thereafter.
2. Add 8 ms of delay to packet 23 and every 67th thereafter.
3. Deliver an extra copy of packet 33 and every 191st thereafter, 1 ms later.

The last two actions apply only to packets that survived the first step.
A duplicate consumes no further serialization time. The additional delay
may cause reordering. The same rules can affect different bytes across runs
as real endpoints change their packetization and timing.

### Reproduction

The recorded runs used six virtual CPUs, ARM64 Linux 7.0.0-44-generic,
Python 3.12.3 and rustc 1.101.0-nightly (4ebd25825). The release example's
SHA-256 was `e3e10dbd7003f23037e0a0d544be690fdfddf2bc4d03700a7d1e200392f68ee8`.
Other toolchains can produce different binaries. Use a Linux host with a
working TUN device, iproute2 and permission to create network namespaces.

```sh
cargo build --release --locked --all-features --example ip_echo
unshare -Urn python3 -I -B validation/delayed-echo.py target/release/examples/ip_echo cubic --rtt 80 --rate 48 --faults to-linux
sh validation/run-delays.sh > delays.jsonl
python3 -I -B validation/summarize-delays.py delays.jsonl
```

The [matrix](../run-delays.sh) uses a new namespace and process for each trial.
The [summary](../summarize-delays.py) rejects missing trials or inconsistent
byte counts, timing, directions or FIN evidence. In the raw records, rust
and linux identify the **sender**. The values to-linux and to-rust identify
the **destination** of the impaired packets.

### Results

[All 80 trials](delays.jsonl) completed with correct byte streams, including
2,397 deliberately dropped packets, 5,201 extra delays and 1,863 duplicate
deliveries. Each cell is the median of five trials. The two Rust policies
alternate starting order. Both streams use the same policy in any one trial.
The measurement is combined echo goodput in the Rust-to-Linux direction,
from the first accepted stream beginning I/O to the last EOF. It includes
startup and teardown and counts each echoed byte once.

| Mbit/s per direction | Nominal RTT (ms) | Impairments | CUBIC (Mbit/s) | BBR (Mbit/s) |
|---:|---:|---|---:|---:|
| 12 | 20 | none | 10.388 | 9.445 |
| 12 | 20 | both | 8.519 | 8.674 |
| 12 | 80 | none | 10.552 | 8.461 |
| 12 | 80 | both | 3.764 | 4.812 |
| 48 | 80 | none | 34.557 | 32.824 |
| 48 | 80 | both | 3.654 | 3.636 |
| 48 | 80 | to-linux | 4.491 | 16.011 |
| 48 | 80 | to-rust | 3.277 | 3.506 |

At 48 Mbit/s and 80 ms, impairing only the Rust sender's path yielded
14.524–16.181 Mbit/s for BBR and 4.304–4.547 Mbit/s for CUBIC. When both
directions were impaired, the medians were within 0.02 Mbit/s. Linux had
to deliver the original bytes before Rust could echo them. The direction
of loss therefore matters when interpreting the echo rates.

These numbers include Python scheduling and a concurrent low-priority TUN
transfer in a separate namespace. They describe this controlled workload.
Public paths, hardware queues and NIC offloads remain unmeasured here.
The separate shared-FIFO experiment found a strong BBR bias on a shallow
queue. CUBIC remains the default, and BBR remains experimental.

## Fast Open

The [Linux-only reference](fast-open.md) compares ordinary and warm
connections, a cold TFO request and a reused connection under netem.
With 80 ms nominal RTT, a warm reconnect and a reused socket both returned
a short echo in about 80 ms. A cold TFO request took about 161 ms.
Fast Open is a candidate for explicit application opt-in. It is not
implemented in these Rust crates.
