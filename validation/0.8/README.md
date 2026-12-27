# TCP under contention and loss in 0.8

In the 108 shared FIFO runs from [0.7](../0.7/README.md), the lowest
fairness index went from **0.524 to 0.910**. Two senders running 0.8
shared the link more evenly even when one started well ahead of the other.
A competing 0.7 sender can still dominate. The FIFO results use simulated
time. The Linux echo measurements use a real kernel, TUN and a software link.

The reference is [v0.7.0](https://github.com/project-trames/trames-tcpip/tree/06c8cf681c2392a3ed40c2074b8458fab628ae2c).
CUBIC remains the default. BBR remains experimental. Comparing the
all-feature rustdoc output of both crates found one new public method,
`tcp::Socket::pacing_window()`. The comparison checked public paths, named
members and function signatures. It does not check binary compatibility.

## What limits a paced flow

Reno and CUBIC with adaptive pacing, and BBR with mandatory pacing, can
apply a second bound to outstanding payload. A fixed pacing rate by itself
keeps its previous behavior. The sender takes RTT samples from newly
acknowledged original transmissions while it has at least one MSS waiting
to send. No periodic timer, additional heap allocation or receiver change
is needed.

The [flight estimator](../../crates/trames-tcpip-core/src/socket/tcp/pacing/flight.rs)
uses a delay signal similar to [FAST TCP](https://doyle.caltech.edu/images/doyle/6/64/Fast-network05.pdf).
Starting at 32 segments in flight, a rise above the minimum RTT by more
than 1/16 of that minimum, clamped to 2–8 ms, can activate the bound.
For each update, scale the current window by minimum RTT / sample RTT,
add 16 MSS of queue allowance and move halfway towards that target.
Updates require at least three samples and a quarter of the baseline RTT
with a 1 ms minimum. The implementation bounds growth and uses wide
intermediates even on 32-bit targets.

Reverse traffic can also raise RTT. When the cumulative receive sequence
advances by at least two MSS over a sampling interval, the sender releases
the extra bound for that interval. This lets two-way transfers grow during
startup even when returning ACKs share a queue with payload. A short reply
can still leave the bound active. Sampling continues on later ACKs.

A persistent queue can come from other senders. If excess delay stays
above a quarter of the baseline RTT (at least 8 ms) for three baseline
RTTs (at least 24 ms), the estimator backs off from delay control until
delay falls or the path estimate resets. A long gap between observations
discards the old bound. The congestion and receive windows still apply.
`pacing_window()` returns the bound in bytes or `None` when it is inactive.

BBR can finish a high-gain probe after a full minimum RTT when it reaches
this bound. During persistent queueing it can size the steady congestion
window for 1.5 times the round's minimum RTT at the estimated bandwidth,
within two to four baseline bandwidth-delay products (BDPs) before the
scheduling allowance. Loss, ECN and ProbeRTT can impose smaller windows.

## Two streams on one FIFO

The [test](../../crates/trames-tcpip-core/tests/streams/bottleneck.rs) uses
independent IPv4 connections, one FIFO for data and propagation delay
alone for ACKs. Each full IP packet costs serialization time. When the
queue fills the new packet drops. The application writes every millisecond.
The fine clock also wakes at intervening packet arrivals and deadlines.
The test checks both byte streams and waits for final acknowledgements.

[flows.csv](flows.csv) records 192 runs. The first flow starts at 0.5 s.
Goodput counts payload from 3 to 15 s. Drops cover startup through drain.
Jain's index for goodputs a and b is (a + b)² / (2 × (a² + b²)). Equal
shares score 1. Utilization divides their sum by link rate. The tables
use reported three-decimal values. The tests apply limits before rounding.

| Cases | Runs | Minimum Jain | Median Jain | Minimum utilization | Total drops |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0.7 reference | 108 | 0.524 | 0.918 | 92.89% | 75,589 |
| 0.8 same inputs | 108 | 0.910 | 0.999 | 94.18% | 2,822 |
| 0.8 additional inputs | 84 | 0.986 | 0.998 | 93.71% | 2,067 |
| 0.8 all short runs | 192 | 0.910 | 0.999 | 93.71% | 4,889 |

The reference comprises 12 coarse-clock and 16 fine-clock runs with a
500 ms stagger, plus 80 more fine-clock runs at 48 Mbit/s, 80 ms with one
or two BDPs of queue. The additional seven paths range from 12 to 160 Mbit/s
and 30 to 150 ms, each with three offsets and four controller pairs.
All short tests require at least 90% utilization and a Jain index of 0.90.
The most uneven 0.8 case was BBR followed by CUBIC at 500 ms, with one BDP
of queue on the 48 Mbit/s, 80 ms path. They delivered 30.265 and 15.781 Mbit/s.

[sustained.csv](sustained.csv) covers 32 runs on the same 48 Mbit/s path,
with offsets of 0, 480, 500 and 1,800 ms. Each run records ten 12-second
windows and a 3–123 s aggregate calculated from the original byte counts.
Every window must reach 0.90. Every aggregate must reach 0.98 and use at
least 90% of the link.

| Version | Worst of 320 windows | Worst final window | Worst 120 s aggregate | Median aggregate |
| --- | ---: | ---: | ---: | ---: |
| 0.7 | 0.524 | 0.680 | 0.702 | 0.9385 |
| 0.8 | 0.910 | 0.992 | 0.996 | 1.000 |

The 224 summaries and 320 window records matched across macOS and Linux
on ARM64. All 28 fixed-offset reference cases matched on 32-bit WASI.
This experiment covers two paced senders with equal propagation delays.

## Unequal round-trip times

The [unequal RTT trials](unequal.csv) kept the forward propagation delay
at 40 ms and gave each connection a separate ACK delay, including during
the handshake. The RTT pairs were 60/100, 100/60, 80/160 and 160/80 ms.
The FIFO always held 480,000 or 960,000 bytes at 48 Mbit/s, independent
of the RTT pair. In the log, `rtt_ms` gives the two RTTs. The shared
`80ms` label describes only the reference used to size this queue.
Each pair used four start offsets (0, 480, 500 and 1,800 ms) and all
four CUBIC/BBR combinations on the fine clock.

| Version | Short runs below 0.90 of 128 | Minimum 12 s Jain | Median 12 s Jain | Minimum 120 s Jain | Minimum final 12 s Jain |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0.7 | 78 | 0.523 | 0.834 | 0.530 | 0.537 |
| 0.8 | 2 | 0.792 | 0.998 | 0.992 | 0.987 |

Both low initial scores on 0.8 came from an 80 ms BBR connection
starting simultaneously with a 160 ms CUBIC connection, in either
order, with the smaller queue. In one order, CUBIC initially received
11.147 Mbit/s and BBR received 34.520. Over [two minutes](unequal-sustained.csv)
they received 22.862 and 22.989 Mbit/s. Every 0.8 aggregate used at
least 93.5% of the link. The trials vary only the return delay and
do not establish fairness across arbitrary paths or other TCP stacks.

## When only one sender upgrades

[mixed.py](mixed.py) compiles the same endpoint fixture against both local
crates, with a [shared serializer and event loop](../../crates/trames-tcpip-core/tests/streams/bottleneck/fifo.rs).
Each flow uses its own version on both ends. The two connections compete
on one link. Same-version controls reproduced all 32 matching short and
32 sustained cases from each version. [Short runs](mixed.csv) and
[two-minute runs](mixed-sustained.csv) show both upgrade orders.

| First / second | Minimum 12 s Jain | Median 12 s Jain | Minimum 120 s Jain | Median 120 s Jain |
| --- | ---: | ---: | ---: | ---: |
| 0.7 / 0.7 | 0.524 | 0.852 | 0.702 | 0.9385 |
| 0.7 / 0.8 | 0.538 | 0.795 | 0.727 | 0.9275 |
| 0.8 / 0.7 | 0.623 | 0.9525 | 0.753 | 0.960 |
| 0.8 / 0.8 | 0.910 | 0.999 | 0.996 | 1.000 |

For example, with two BDPs of queue and BBR joining CUBIC 480 ms later,
the first 12-second split went from 44.799/1.095 to 24.021/22.464 Mbit/s
when both upgraded. Upgrading just the late BBR flow gave 44.228/1.672.
That pair improved to 24.372/21.717 in the last 12 seconds, but its
two-minute average was still 32.872/13.281. Some mixed runs remained
uneven in the final window.

## Additional runs with Reno

The [short Reno runs](reno.csv) reuse all 48 path, clock and start-time
combinations. Each version competes against itself with Reno on both
streams or on either side of CUBIC or BBR. These runs measure behavior
outside the CUBIC/BBR acceptance tests above.

| Version | Runs below 0.90 of 240 | Minimum Jain | Median Jain | Minimum utilization | Total drops |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0.7 | 153 | 0.525 | 0.8105 | 90.55% | 157,139 |
| 0.8 | 6 | 0.854 | 0.999 | 94.78% | 4,342 |

In all six cases below 0.90 on 0.8, BBR started first. The largest
imbalance was 32.383/13.439 Mbit/s when Reno joined 500 ms later on
the 48 Mbit/s, 80 ms link with one BDP of queue. The short-run bound
for CUBIC and BBR does not generalize to Reno.

The [two-minute Reno runs](reno-sustained.csv) cover the same two queue
depths and four offsets as the other sustained tests. Across 40 runs
per version, the lowest 120-second Jain index rose from 0.588 to 0.996.
The lowest final 12-second index rose from 0.577 to 0.992. The first
window still reached as low as 0.854 on 0.8.

## Loss and reordering

For small windows without SACK, the sender can use
[Limited Transmit](https://www.rfc-editor.org/rfc/rfc3042#section-2)
on the first two duplicate ACKs. It excludes borrowed credit when reducing
the window on loss and includes the transmitted bytes in PRR.
With SACK, disjoint reports can precede reordering. The sender waits
for [RACK](https://www.rfc-editor.org/rfc/rfc8985) to time those holes.
A late original segment can raise the adaptive allowance only when a
previous ACK already established later delivery. A single ACK listing
blocks out of order does not count as evidence.

[recovery.csv](recovery.csv) records seeds 0–999,999 for each clock.
The [fixture](../../crates/trames-tcpip-core/tests/streams/impairment.rs)
varies IP family, TCP options, congestion control, pacing, offload and MTU
discovery. After the handshake it drops 5% of packets including ACKs,
varies the propagation delay and duplicates 4% of survivors. It checks
both payloads and final queues. Elapsed virtual time includes late
duplicates. Different transmissions can encounter different impairments
even with identical seeds.

| Clock | SACK | P99 ms, 0.7 → 0.8 | Maximum ms, 0.7 → 0.8 | Retransmitted segments, 0.7 → 0.8 |
| --- | --- | ---: | ---: | ---: |
| 1 ms | off | 2,165 → 2,027 | 26,800 → 26,207 | 10,117,323 → 9,998,520 |
| 1 ms | on | 875 → 860 | 6,788 → 6,642 | 14,971,813 → 13,079,531 |
| 1 µs | off | 2,227.382 → 2,065.649 | 25,719.380 → 13,778.198 | 10,270,801 → 10,138,723 |
| 1 µs | on | 907.001 → 870.185 | 6,707.664 → 6,895.152 | 16,311,265 → 13,664,212 |

All two million trials completed. P99 and retransmission counts fell in
each group of 500,000. Across the four groups the stack retransmitted
46,880,986 segments, down 9.3% from 51,671,202. The maximum with SACK on
the fine clock increased by 187.488 ms. The longest single run and the
distribution can move in different directions.

## Echo traffic with Linux

An ARM64 Linux VM opened an IPv4 and an IPv6 connection at the same
time in a fresh network namespace. Linux sent 3 MiB + 17 bytes on each
connection and verified the payload echoed by Rust. The rate applies
to each direction of a full-duplex TUN link. Goodput is the combined
Mbit/s from the first stream start to the later EOF. The controller
name applies to the Rust sender. CUBIC uses the default pacing setting.
BBR always paces.

The [link driver](../delayed-echo.py) charges serialization time even
for lost packets. On each impaired direction it counts TCP packets
with at least 512 payload bytes, starting at one. It drops packet
21 and every 151st thereafter. It holds packet 23 and every 67th
thereafter for 8 ms and duplicates packet 33 and every 191st thereafter
with an additional 1 ms delay. A drop takes precedence. `to-rust`
affects the Linux writes. `to-linux` affects the echoes.

All 160 trials passed the payload, FIN and impairment checks. Each cell
is the median of five runs. The build that ran first differed
between profiles but stayed the same across the five pairs for each
profile. Each version ran first in eight profiles. The longer series
below reverse the build order within each profile on alternate pairs.
Raw measurements are available for [0.7](delay07.jsonl) and
[0.8](delay08.jsonl).

| Link Mbit/s | RTT ms | Faults | CUBIC 0.7 | CUBIC 0.8 | BBR 0.7 | BBR 0.8 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 12 | 20 | none | 10.391 | 10.395 | 9.512 | 9.608 |
| 12 | 20 | both | 8.667 | 8.603 | 9.128 | 9.219 |
| 12 | 80 | none | 10.543 | 10.549 | 8.861 | 8.733 |
| 12 | 80 | both | 4.135 | 3.964 | 4.663 | 4.410 |
| 48 | 80 | none | 34.504 | 34.570 | 32.769 | 32.614 |
| 48 | 80 | both | 3.483 | 3.666 | 3.939 | 3.715 |
| 48 | 80 | to-linux | 4.499 | 4.346 | 15.821 | 15.027 |
| 48 | 80 | to-rust | 3.761 | 3.408 | 3.566 | 3.610 |

For a 48 Mbit/s link at 80 ms, the median without impairments changed by
+0.2% for CUBIC and −0.5% for BBR. With impairments in the Linux writes,
the CUBIC median fell by 9.4%. With faults confined to the echoes, the BBR
median fell by 5.0%. On this host different runs of the same build also
varied, especially when packets were lost.

### Longer transfers at 80 ms

The [second series](long-echo.jsonl) used 8 MiB + 17 bytes per family
on six profiles, with six alternating build pairs per profile. The
[driver](long-echo.py) checks the build order, transfer lengths, FINs,
impairments and timing. The last column counts pairs in which 0.8 had
higher measured goodput. The change compares the two sample medians.

| Link Mbit/s | Rust sender | Faults | 0.7 Mbit/s | 0.8 Mbit/s | Change | 0.8 faster |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 48 | BBR | none | 39.5235 | 39.4870 | -0.1% | 3/6 |
| 48 | BBR | to-linux | 17.4240 | 16.7080 | -4.1% | 1/6 |
| 48 | CUBIC | to-linux | 4.4815 | 4.4675 | -0.3% | 4/6 |
| 48 | CUBIC | to-rust | 3.5830 | 3.9580 | +10.5% | 6/6 |
| 12 | CUBIC | both | 3.7105 | 3.7685 | +1.6% | 3/6 |
| 12 | BBR | both | 4.0240 | 4.1750 | +3.8% | 3/6 |

All 72 transfers passed. The shorter CUBIC result with faults on the Linux
writes changed direction. At 8 MiB the median increased 10.5% and 0.8
was faster in all six pairs. With faults on the echoes, BBR was slower
in five of six pairs. The change between sample medians was −4.1%,
while the median of the six paired percentage changes was −1.7%.

The first two series ran concurrently in separate network namespaces
on a shared Linux VM. Some builds and tests also overlapped. The path
model is deterministic for a given packet sequence, but TCP segmentation,
timing and the set of affected packets vary between runs.

### Additional BBR echo pairs

For [20 more pairs](bbr-loss.jsonl) we used the same two binaries and
the same 8 MiB profile with faults on the echoes at 48 Mbit/s and 80 ms.
We ran one trial at a time and paused our other builds and network tests.
The order switched each pair. Every transfer passed. The driver dropped
1,560 echo packets per build across its 20 trials.

| Version | Minimum Mbit/s | Median Mbit/s | Maximum Mbit/s |
| --- | ---: | ---: | ---: |
| 0.7 | 15.519 | 16.734 | 17.724 |
| 0.8 | 14.667 | 16.641 | 17.443 |

The median fell by 0.56%. Version 0.8 was faster in 8 of 20 pairs.
The median paired change was −0.79%, with individual changes from
−12.22% to +9.81%. The earlier 4–5% decrease was smaller in this series.
All three series use one VM. They leave open a smaller regression and
give no evidence of a general BBR throughput improvement on this path.

## Reproduce the measurements

Run from the 0.8 workspace root. The FIFO driver compiles the two
implementations into one temporary Rust program. It reuses the same
serializer, receiver checks and source of simulated time. The
`--sustained` flag adds the individual 12-second intervals to the
aggregate. The `--reno` and `--unequal-rtt` variants compare two
same-version connections for each build.

```sh
work=$(mktemp -d)
git archive v0.7.0 | tar -x -C "$work"
export TRAMES_TCP_SWEEP=1000000 TRAMES_TCP_SEED=0
(cd "$work" && cargo test --release --locked --all-features --test streams extended_recovery_sweep -- --ignored --nocapture)
cargo test --release --locked --all-features --test streams extended_recovery_sweep -- --ignored --nocapture
cargo test --release --locked --all-features --test streams bottleneck:: -- --ignored --nocapture --test-threads=1
bash validation/check-width.sh
python3 -IB validation/0.8/mixed.py "$work"
python3 -IB validation/0.8/mixed.py "$work" --sustained
python3 -IB validation/0.8/mixed.py "$work" --reno
python3 -IB validation/0.8/mixed.py "$work" --reno --sustained
python3 -IB validation/0.8/mixed.py "$work" --unequal-rtt
python3 -IB validation/0.8/mixed.py "$work" --unequal-rtt --sustained
```

The width check needs Node.js 20+ and the wasm32-wasip1 Rust target.
The following commands verify all four checked-in Linux datasets without
opening a device or requiring network privileges.

```sh
python3 -IB validation/summarize-delays.py validation/0.8/delay07.jsonl
python3 -IB validation/summarize-delays.py validation/0.8/delay08.jsonl
python3 -IB validation/0.8/long-echo.py validation/0.8/long-echo.jsonl
python3 -IB validation/0.8/long-echo.py validation/0.8/bbr-loss.jsonl --bbr-loss
```

For fresh measurements use Linux with TUN and permission to create a
network namespace. The scripts use `unshare -Urn` as an ordinary user and
`unshare -n` as root. Reuse the extracted 0.7 tree and the same shell.

```sh
cargo build --release --locked --example ip_echo --features autoconf --manifest-path "$work/Cargo.toml" --target-dir "$work/old"
cargo build --release --locked --example ip_echo --features autoconf --target-dir "$work/new"
old="$work/old/release/examples/ip_echo"
new="$work/new/release/examples/ip_echo"
python3 -IB validation/0.7/compare-delays.py "$old" "$new" "$work/results" --labels 07 08
python3 -IB validation/0.8/long-echo.py "$work/long-echo.jsonl" --binaries "$old" "$new"
python3 -IB validation/0.8/long-echo.py "$work/bbr-loss.jsonl" --bbr-loss --binaries "$old" "$new"
```
