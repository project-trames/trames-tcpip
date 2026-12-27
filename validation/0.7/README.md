# TCP timing, recovery and shared links in 0.7

The reference is [v0.6.0](https://github.com/project-trames/trames-tcpip/tree/1158577a550fa870b5d5b09c31d35c4541a7527c).
CUBIC remains the default. BBR is experimental. The tables separate
simulated time from real Linux transfers.

## Two paced senders

[flows.csv](flows.csv) records every short run of the
[shared FIFO test](../../crates/trames-tcpip-core/tests/streams/bottleneck.rs).
The two IPv4 links compete for one byte-limited FIFO. Full IP packets cost
serialization time. Only the data direction queues and drops. The
application refills both senders every millisecond. With the fine clock the
driver also runs on intervening packet arrivals and protocol deadlines.
At the end the harness verifies both payloads and empty send queues.

The first sender starts at 0.5 s. Goodput counts payload delivered from
3 to 15 s, while drop counts include startup and drain. The reference
stagger is 500 ms. For each path we run CUBIC/CUBIC, BBR/BBR and both
mixed orders. Jain's index is (a + b)² / (2 × (a² + b²)) for the two
goodputs. Equal shares score 1. Utilization divides combined goodput by
link rate. Summary statistics use the reported three-decimal rows.

| Version and clock | Cases | Minimum Jain | Median Jain | Minimum utilization | Drops |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0.6, 1 ms | 12 | 0.665 | 0.949 | 93.4% | 13,934 |
| 0.7, 1 ms | 12 | 0.933 | 0.989 | 96.0% | 7,400 |
| 0.7, 1 µs | 16 | 0.564 | 0.968 | 95.0% | 10,250 |

The first two rows share a 12 Mbit/s, 20 ms path with one bandwidth-delay
product (BDP) of queue and a 48 Mbit/s, 80 ms path with one and two BDPs.
The last row adds 96 Mbit/s at 5 ms and one BDP. Only 0.7 has the
microsecond clock. On the 12 Mbit/s path the 1 ms CUBIC/BBR split moved
from 1.693/9.950 to 5.675/5.958 Mbit/s. Starting BBR first gave
8.757/2.792 and 5.988/5.633 respectively. With the fine clock in 0.7
the two orders gave 4.951/6.699 and 5.772/5.810.

### Sensitivity to startup order

At 48 Mbit/s and 80 ms we also varied the start offset from zero to
1.8 s. Across the 88 fine-clock cases including the reference offset,
median Jain was 0.780. The worst split came with two BDPs of queue and
BBR joining CUBIC 480 ms later. The flows got 44.799 and 1.095 Mbit/s
(Jain 0.524), despite using over 95% of the link. Two CUBIC senders can
also divide bandwidth unevenly on this path.

[sustained.csv](sustained.csv) follows 32 of those cases out to 123 s.
The start offsets are 0, 480, 500 and 1,800 ms. Each group contains ten
12-second windows and a 3–123 s aggregate computed from delivered bytes.
The median index went from 0.852 in the first window to 0.973 in the
last. The lowest two-minute index was 0.702 for two BBR flows. In the
480 ms CUBIC/BBR example above the last window was still 38.955/7.248
Mbit/s. Longer transfers do not guarantee convergence. The short high-RTT
tests require at least 1% of capacity for either sender, and the two-minute
runs require 10% each on average plus progress in every interval. These
bounds catch starvation and leave room for further fairness work.

ARM64 macOS and Linux agreed on the 140 run summaries and all 320 interval
lines. The 28 reference runs also matched on 32-bit WASI.

## Bidirectional loss and reordering

[recovery.csv](recovery.csv) covers seeds 0–999,999 for each clock.
Each seed transfers 128 KiB + 17 bytes in one direction and one third
of that size in the other. Seeds select IP family, SACK, timestamps,
Nagle, pacing, offload, MTU discovery and congestion control. After the
handshake, the [event queue](../../crates/trames-tcpip-core/tests/streams/impairment.rs)
drops 5% of packets including ACKs. For surviving packets the one-way
delay is in [3, 6) ms, or [3, 28) ms for 10% of draws. It duplicates
4% after another 2 ms. Each delay is quantized to the selected tick.

Elapsed virtual time runs from enqueue until the last event or timer,
including late duplicates. Every run checks both byte streams and the
final send queues. Percentiles use nearest ranks over 500,000 cases per
row. Retransmissions count both directions. Identical seeds reproduce
the draws, but different packet trains can encounter different faults.

| Version and clock | SACK | P50 ms | P95 ms | P99 ms | Max ms | Retransmitted segments |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 0.6, 1 ms | off | 554 | 1,672 | 2,418 | 25,983 | 9,915,552 |
| 0.7, 1 ms | off | 546 | 1,499 | 2,165 | 26,800 | 10,117,323 |
| 0.7, 1 µs | off | 567.162 | 1,549.803 | 2,227.382 | 25,719.380 | 10,270,801 |
| 0.6, 1 ms | on | 162 | 576 | 937 | 6,779 | 15,705,872 |
| 0.7, 1 ms | on | 173 | 551 | 875 | 6,788 | 14,971,813 |
| 0.7, 1 µs | on | 187.027 | 587.675 | 907.001 | 6,707.664 | 16,311,265 |

At 1 ms both P99s improved and total retransmissions fell 2.08%.
Without SACK retransmissions rose 2.03% and the maximum grew by 817 ms.
With SACK the median grew by 11 ms. The fine-clock tests change the
arrival distribution as well as the wakeup resolution. They had more
retransmissions than either millisecond run.

## Echo traffic with Linux

A Linux ARM64 VM ran one IPv4 and one IPv6 stream concurrently on a
full-duplex TUN link. Each Linux stream sent 3 MiB + 17 bytes and verified
every byte echoed back by Rust. Both streams shared a serializer in each
direction. The [driver](../delayed-echo.py) measures combined echo goodput
in Mbit/s from the first peer's start until both received EOF. Each row
shows the median of five fresh namespaces per build and policy. The
controller column selects the Rust sender. Linux supplies the other end.

Each named fault direction drops one out of 151 data packets, holds one
out of 67 for 8 ms and duplicates one out of 191 after 1 ms. Only payloads
of at least 512 bytes count. A dropped packet still consumes serialization
time. `to-linux` affects the echo, `to-rust` affects the original writes.

| Link Mbit/s | RTT ms | Faults | CUBIC 0.6 | CUBIC 0.7 | BBR 0.6 | BBR 0.7 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 12 | 20 | none | 10.386 | 10.389 | 9.437 | 9.470 |
| 12 | 20 | both | 8.318 | 8.501 | 9.163 | 9.161 |
| 12 | 80 | none | 10.550 | 10.548 | 8.651 | 8.248 |
| 12 | 80 | both | 3.924 | 3.936 | 4.814 | 4.304 |
| 48 | 80 | none | 33.815 | 33.831 | 32.609 | 32.590 |
| 48 | 80 | both | 3.692 | 3.650 | 3.673 | 3.397 |
| 48 | 80 | to-linux | 4.099 | 4.579 | 16.286 | 16.272 |
| 48 | 80 | to-rust | 3.332 | 3.589 | 3.516 | 3.440 |

All 160 transfers passed, including both FINs per direction. Five runs
and a software link on a shared host give limited precision. Other builds
and tests ran during this series. See the individual trials for
[0.6](delay06.jsonl) and [0.7](delay07.jsonl).

At 80 ms and 12 Mbit/s, BBR lost 10.6% of its median goodput with
impairments in both directions. At 48 Mbit/s with impairments confined
to the echo, BBR was close to its reference while CUBIC gained 11.7%.
These five-sample medians do not establish a general speedup.

## Reproduction

Run these from the workspace root. The patch only adds time and counter
reporting to the 0.6 impairment test. It applies to the extracted reference
tree below. Both builds use the same delay driver. The comparison script
generates 80 JSON lines per version, rotating the first controller per
repetition and the first executable per pair.

```sh
work=$(mktemp -d)
git archive v0.6.0 | tar -x -C "$work"
patch -d "$work" -p1 < validation/0.7/report-06.patch
export TRAMES_TCP_SWEEP=1000000 TRAMES_TCP_SEED=0
(
  cd "$work"
  cargo test --release --locked --all-features --test streams extended_recovery_sweep -- --ignored --nocapture
  cargo test --release --locked --all-features --test streams competing_congestion_controllers -- --ignored --nocapture
)
cargo test --release --locked --all-features --test streams recovery_sweep -- --ignored --nocapture
cargo test --release --locked --all-features --test streams bottleneck:: -- --ignored --nocapture --test-threads=1
bash validation/check-width.sh
```

On Linux with TUN, iproute2 and user namespaces, build separate executables
and run the two versions in fresh network namespaces. On the test VM we
used privileged network namespaces inside the VM. Keep Python assertions
enabled. The summary tool can also check the recorded data without TUN.

```sh
cargo build --release --locked --example ip_echo --features autoconf --manifest-path "$work/Cargo.toml" --target-dir "$work/old"
cargo build --release --locked --example ip_echo --features autoconf --target-dir "$work/new"
python3 -IB validation/0.7/compare-delays.py "$work/old/release/examples/ip_echo" "$work/new/release/examples/ip_echo" "$work/results"
python3 -IB validation/summarize-delays.py validation/0.7/delay06.jsonl
python3 -IB validation/summarize-delays.py validation/0.7/delay07.jsonl
```

## Moving a caller to 0.7

Use one monotonic origin and pass `Instant::from_duration(elapsed)`.
An existing millisecond driver can keep using `from_millis`. When it
needs an absolute deadline, use `at.total_micros().div_ceil(1000)`.
`total_millis()` truncates and can make such a driver keep waking too
early. Instants saturate at `u64::MAX` microseconds. On-wire TCP timestamps
are still in milliseconds.

`BbrInfo` gains `minimum_rtt_us: Option<u64>`. Update exhaustive patterns
or struct literals accordingly. The existing `minimum_rtt_ms` now rounds
the same estimate up. `TcpQueue::poll_with_credit` still counts physical
packets. The queue can now prepare several at once. Keep partially
written output in order and give the queue only the remaining credit.
