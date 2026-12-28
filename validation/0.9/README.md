# TCP defaults under load in 0.9

On a 48 Mbit/s path, two CUBIC senders starting 480 ms apart delivered
**43.078 and 2.815 Mbit/s** with 0.8 defaults. With both on 0.9 they
delivered **24.065 and 22.453 Mbit/s**. This is a deterministic example
with 80 ms RTT, two bandwidth-delay products (BDPs) of queue, a 1 µs
clock and a 12 s observation interval. A different sender on the same
link can change the result substantially.

All comparisons use [v0.8.0](https://github.com/project-trames/trames-tcpip/tree/37bcd5f5cd5945f572efa3116ae9bf34af627f65)
as the reference. The [0.8 study](../0.8/README.md) explicitly **enabled**
pacing. Here each version chooses its own default unless labelled explicit.
That distinction explains why the baseline changed.

## Which transfers change

CUBIC is still the default controller. [Automatic pacing](../../crates/trames-tcpip-core/src/socket/tcp/pacing.rs)
applies to CUBIC and Reno. A handshake RTT of at least 4 ms qualifies a
path. Later, the fresh sample and smoothed RTT must both reach 4 ms.
That allows at least four 1 ms scheduling quanta per RTT. An unambiguous
sample at or below 1 ms switches back to unpaced transmission.

* A sender needs four maximum segments waiting to start pacing. While
  waiting, an arrival that exposes at least one MSS of new readable data
  or a read consuming at least one MSS defers activation for four smoothed
  RTTs from the last accepted packet. When the receive buffer fills, the
  application can keep draining requests even though arrivals have paused.
  Reads have no timestamp, so the last packet provides a lower bound.
  Neither reads nor arrivals can cancel a running pacing deadline.
* A fully acknowledged send buffer ends this transfer. A window stall or
  a small write during the transfer leaves the pacing clock intact.
  Below the initial window the spacing calculation uses that initial
  window. Congestion, recovery and receive credit still govern how many
  bytes can actually go out.
* `set_pacing(false)` selects the old unpaced CUBIC/Reno policy.
  `set_pacing(true)` explicitly enables window-based pacing.
  `set_pacing_mode(tcp::PacingMode::Auto)` restores the new default.
  A positive rate limit by itself sets a fixed rate in Auto or Disabled.
  It remains a ceiling on explicit window pacing and BBR.

The [delay estimator](../../crates/trames-tcpip-core/src/socket/tcp/pacing/flight.rs)
can further limit outstanding data. When delay rises by more than a
quarter of base RTT, with an 8 ms floor, it checks actual delivery over
three base RTTs (at least 24 ms). A flow with 32 base RTTs of accumulated
lower delay and at least 48 MSS of progress over the check interval can
retain its limit across a capacity cut. Loss, ECN, timeout and sustained
reverse transfers clear that history. Only newly acknowledged bytes count.

A moderate queue can also persist while another flow takes the freed
space. If the budget falls by a third from a slowly aging peak, the
sender can hand control back to loss recovery until the excess delay
subsides. At handoff Reno and CUBIC cap a stale congestion window at twice
the larger of current flight and the old limit.

[Experimental BBR](../../crates/trames-tcpip-core/src/socket/tcp/bbr.rs)
always paces. A compressed first ACK no longer prevents a later usable
sample from advancing the ten-round bandwidth filter. When a queue
accompanies a fall below half the recent peak delivery rate, the sender
can remember the peak for up to 80 rounds. A round minimum near base RTT
permits [up to twelve rounds of probing](../../crates/trames-tcpip-core/src/socket/tcp/bbr/reprobe.rs).
The previous peak only sets a target. Measured delivery controls the rate.

## Two flows on a simulated FIFO

[flows.csv](flows.csv) contains 2,480 runs. The first application starts
at 0.5 s. The [fixture](../../crates/trames-tcpip-core/tests/streams/bottleneck.rs)
refills every millisecond, alternates tie-breaking and checks both byte
streams through the final ACKs. The forward FIFO charges the full IP
length. Reverse traffic incurs propagation delay only. Short runs count
delivered payload from 3 to 15 s. Long runs cover 3 to 123 s in ten
12-second windows. Overflow counts include startup and drain.

Jain's index is (sum of rates)² / (number of flows × sum of squared rates).
Equal rates score 1. The table gives the worst aggregate index and total
overflow drops from same-version runs. Rates and indices in the CSV are
rounded to three decimals. The Rust tests use the unrounded measurements.

| Scenario | Seconds | Cases per version | Min J 0.8 | Min J 0.9 | Drops 0.8 | Drops 0.9 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Constant, CUBIC and BBR | 12 | 192 | 0.510 | 0.910 | 143,844 | 4,142 |
| Constant, CUBIC and BBR | 120 | 32 | 0.814 | 0.996 | 37,321 | 58 |
| At least one Reno | 12 | 240 | 0.528 | 0.854 | 188,343 | 3,770 |
| At least one Reno | 120 | 40 | 0.582 | 0.996 | 43,335 | 25 |
| Unequal RTTs | 12 | 128 | 0.522 | 0.792 | 89,743 | 1,769 |
| Unequal RTTs | 120 | 128 | 0.621 | 0.962 | 117,978 | 6,376 |
| 48 → 12 → 48 Mbit/s | 12 | 32 | 0.532 | 0.943 | 39,527 | 442 |
| 48 → 12 → 48 Mbit/s | 120 | 32 | 0.711 | 0.995 | 46,921 | 809 |

The 192 short runs cover 48 combinations of link, clock and start offset
with all four CUBIC/BBR orders. Minimum utilization rose from 70.32% to
93.71%. The worst of the 320 constant-rate 12 s windows in the long
runs improved from 0.539 to 0.910. The unequal RTT fixture varies only
the return path (60/100 ms or 80/160 ms round trips in either order).
Four unequal-RTT and seven Reno short runs still scored below 0.90.

### Mixed versions

In the opening example, upgrading just the later sender gave
43.121/2.763 Mbit/s. Upgrading only the earlier one gave 9.459/36.516.
Both competitors can send to independent receivers. Changing one
connection cannot impose the new policy on a competitor.

| First / second sender | Short below 0.90 out of 192 | Long below 0.90 out of 32 | Lowest long J |
| --- | ---: | ---: | ---: |
| 0.8 / 0.8 | 71 | 5 | 0.814 |
| 0.8 / 0.9 | 71 | 5 | 0.792 |
| 0.9 / 0.8 | 43 | 4 | 0.845 |
| 0.9 / 0.9 | 0 | 0 | 0.996 |

### Bandwidth changes and periodic loss

The [service clock](../../crates/trames-tcpip-core/tests/streams/bottleneck/service.rs)
changes serialization speed for the middle third of the measurement,
including bytes already waiting. The byte limit stays fixed. During the
last four seconds of the short runs, the lowest Jain index rose from
0.527 to 0.955, but median combined goodput fell from 44.825 to
42.307 Mbit/s. With 40 s to recover, the medians were 46.013 and
45.889 Mbit/s. An aggregate can hide a transient imbalance. The lowest
12 s window in the 0.9 long step runs scored 0.731.

In a separate experiment, every 251st admitted packet per flow is lost
after serialization, at a constant 48 Mbit/s. The CSV records these
injections at measurement stop separately from overflow through drain.
The 0.9 pair of BBR senders used at least 94.10% of capacity over 120 s.
Two CUBIC senders shared evenly but used only about 12.5%. With CUBIC
starting first and BBR second, median rates were 2.971 and 34.520 Mbit/s.
All 16 long mixed-controller runs scored below 0.90. This periodic model
can synchronize losses and does not represent a random Internet path.

## Recovery after loss and reordering

The [event-driven test](../../crates/trames-tcpip-core/tests/streams/impairment.rs)
sends 131,089 bytes forward and 43,696 back. It drops 5% of packets in
expectation, including ACKs, and introduces jitter and duplicates.
Each clock and policy runs seeds 0 through 999,999. Flags select IP family,
SACK, timestamps, Nagle, segmentation, controller and MTU discovery.
The explicit control also toggles pacing by seed. Each run checks byte
identity, empty send queues and progress to quiescence.

[recovery.csv](recovery.csv) covers four million successful 0.9 runs.
The 0.8 explicit controls come from the [previous sweep](../0.8/recovery.csv).
The new driver also ran two million default-policy trials against 0.8.
The table shows default policies, 500,000 runs per row per version.
Times include both directions, outstanding ACKs, duplicates and timers.

| Clock | SACK | P99 ms 0.8 | P99 ms 0.9 | Retransmits 0.8 | Retransmits 0.9 |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 ms | off | 2,045 | 2,018 | 10,421,321 | 9,663,366 |
| 1 ms | on | 848 | 855 | 13,271,793 | 13,098,391 |
| 1 µs | off | 2,088.905 | 2,051.591 | 10,409,166 | 9,935,703 |
| 1 µs | on | 858.766 | 878.010 | 13,780,601 | 13,791,142 |

Default-policy retransmissions fell 2.91% overall, from 47,882,881 to
46,488,602. SACK P99 rose on both clocks. All reported explicit-policy
percentiles and maxima matched, with three extra retransmissions on the
1 ms SACK run. [Tail probe handling](../../crates/trames-tcpip-core/src/socket/tcp/recovery.rs)
raises the short multi-segment probe floor from 2 to 8 ms for one second
after a DSACK ending at the retransmitted tail. It leaves the first probe,
single-segment delayed-ACK allowance and ordinary RTO unchanged.

The [SACK tail breakdown](tails.csv) shows 14 runs over five seconds in
0.8 and 12 in 0.9 across the two clocks. The 1 ms maximum rose from
6.898 to 12.945 s. In the [packet trace for seed 314082](replay-314082.csv)
(Reno), the clock starts at 10 ms. Times here are clock readings. On
0.9, data at 206, 224 and 424 ms was lost. Data at 824 and 1,624 ms
arrived but both ACKs were lost.
Retransmissions at 3,224 and 6,424 ms were lost too. The next attempt
at 12,824 ms advanced the ACK. The [trace driver](replay.py) records
each send after segmentation and its drop decision. The same seed took
212 ms on 0.8.
A seed determines the random sequence. Changing the packet schedule
changes which packets see those losses.

## Competing with native Linux TCP

[The TUN driver](share.rs) runs in a fresh Linux network namespace for
each trial. The Rust stack opens every connection. For a Linux sender,
the accepted kernel socket sends to the Rust receiver. In the other
direction the Rust socket sends to Linux. The driver checks the system
default is CUBIC before starting a Linux sender. The stack uses its
default pacing policy. One application thread drives the link and checks
the payload of every stream until both ends close.

The shared FIFO charges complete data-direction IP packets across all
flows, even when some streams run in the opposite direction to others.
It uses the same service clock as the simulated tests at 48 Mbit/s, with
40 ms propagation each way and an unmetered ACK path. Each trial runs
on wall time. A data stream's first write is at 500 ms or later, with
the second group starting another 480 or 500 ms later. Every second
from second three the driver samples cumulative delivered bytes.
Eight-flow trials alternate policies by stream number, four per group.
Fairness uses all eight individual rates.

[competition.jsonl](competition.jsonl) has 176 runs. [controls.jsonl](controls.jsonl)
adds 24 runs with two Linux CUBIC senders. For those controls the
version identifies the receiving stack. Pairs alternate build order.
All 784 streams completed, with 38,690,847,398 bytes checked through drain.
The machine was an ARM64 Linux 7.0.0-44-generic VM with six vCPUs.
Independent namespaces ran concurrently, so scheduler timing can affect
the results. All numbers below describe this software link.

### Staggered starts on the constant link

The following entries are medians of four 12 s runs per build. Columns
A and B identify the earlier and later senders. Each cell gives their
goodputs in Mbit/s. The Jain columns are medians of the per-run indices.
Each pair has its own sockets, with no information about the competing
flow supplied to either controller.

| A | B | BDP | Stagger ms | 0.8 A / B | 0.9 A / B | J 0.8 | J 0.9 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| CUBIC | CUBIC | 2 | 480 | 43.135 / 2.940 | 23.272 / 23.135 | 0.568 | 1.000 |
| CUBIC | BBR | 2 | 480 | 44.008 / 2.106 | 24.117 / 21.947 | 0.548 | 0.998 |
| BBR | CUBIC | 1 | 500 | 21.722 / 24.381 | 30.448 / 15.473 | 0.989 | 0.903 |
| BBR | BBR | 1 | 500 | 22.823 / 23.162 | 21.543 / 21.904 | 1.000 | 1.000 |
| Linux | CUBIC | 2 | 480 | 42.364 / 4.310 | 41.558 / 5.089 | 0.601 | 0.622 |
| CUBIC | Linux | 2 | 480 | 43.509 / 2.692 | 18.983 / 27.670 | 0.562 | 0.966 |
| Linux | BBR | 1 | 500 | 41.548 / 5.172 | 39.621 / 7.097 | 0.623 | 0.674 |
| BBR | Linux | 1 | 500 | 17.241 / 29.399 | 21.257 / 25.184 | 0.936 | 0.993 |
| Linux | Linux | 2 | 480 | 42.613 / 4.079 | 42.641 / 4.078 | 0.595 | 0.595 |
| Linux | Linux | 1 | 500 | 42.155 / 4.569 | 42.168 / 4.553 | 0.607 | 0.607 |

An early Trames CUBIC sender left more room for the newcomer. In the
opposite order a late Trames CUBIC sender still got only 5.089 Mbit/s.
The two kernel senders show a similar dependence on start order. The
control still uses Trames receivers, so application service, available
buffers and ACK timing can influence the result.

With Trames BBR first and Trames CUBIC second, median fairness fell
from 0.989 to 0.903. For this order, swapping in Linux CUBIC as the
second sender gave the opposite change. Two BBR senders shared evenly
on both builds but delivered less total payload on 0.9. Four pairs
are a limited sample of a timing-sensitive test.

### Two minutes of competition

The remaining competition tests use two runs per build. BBR cases
use one BDP of queue and a 500 ms stagger. Trames CUBIC cases use two
BDPs and 480 ms. The controls use the same settings as their respective
competitors. First and last refer to the opening and closing 12 s of a
single 120 s measurement. As above, rates are medians in Mbit/s. The
observed change in the Linux/Linux controls illustrates how much these
small samples can vary even with the same sending kernel.

| A | B | BDP | 0.8 A / B | 0.9 A / B | J 0.8 | J 0.9 | First J 0.9 | Last J 0.9 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Linux | CUBIC | 2 | 30.255 / 16.296 | 30.637 / 16.005 | 0.917 | 0.910 | 0.588 | 0.998 |
| CUBIC | Linux | 2 | 30.064 / 16.267 | 18.069 / 28.552 | 0.918 | 0.943 | 0.828 | 0.998 |
| Linux | BBR | 1 | 32.786 / 13.874 | 34.435 / 12.259 | 0.857 | 0.816 | 0.666 | 0.798 |
| BBR | Linux | 1 | 15.479 / 31.162 | 14.149 / 32.500 | 0.898 | 0.866 | 0.995 | 0.851 |
| Linux | Linux | 2 | 29.236 / 17.387 | 30.131 / 16.589 | 0.939 | 0.922 | 0.596 | 0.996 |
| Linux | Linux | 1 | 29.195 / 17.503 | 33.737 / 12.983 | 0.941 | 0.829 | 0.586 | 0.842 |

The first 12 s did not predict the whole interval. For example, with
BBR starting before Linux, median fairness on 0.9 fell from 0.995 in
the opening window to 0.851 in the closing one. In both BBR orders
Linux delivered more than twice the Trames goodput over 120 s.
In all eight two-minute Linux/Linux controls, the later sender also
received more bandwidth in the closing window than in the first 12 s.

### Eight flows on the constant link

In this table A and B are the **totals** for the four senders of each
type. Slowest is the median of the minimum individual flow rate in each
trial. Drops count queue overflow across all eight flows, including
startup and drain.

| A | B | 0.8 A / B | 0.9 A / B | J 0.8 | J 0.9 | Slowest 0.9 | Drops 0.8 | Drops 0.9 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Linux | CUBIC | 34.665 / 11.596 | 36.139 / 10.498 | 0.655 | 0.640 | 2.470 | 166.5 | 145 |
| CUBIC | Linux | 39.650 / 6.643 | 24.670 / 21.913 | 0.662 | 0.990 | 5.166 | 822 | 64.5 |
| Linux | BBR | 11.474 / 35.377 | 20.533 / 25.813 | 0.633 | 0.868 | 3.287 | 2080.5 | 1835 |
| BBR | Linux | 30.965 / 15.296 | 27.838 / 18.550 | 0.888 | 0.934 | 3.522 | 353.5 | 383.5 |

With Trames CUBIC first, aggregate goodput stayed near 46 Mbit/s and the
later group of Linux senders went from 6.643 to 21.913 Mbit/s. With
Linux first, the later CUBIC group went from 11.596 to 10.498 Mbit/s.
The two orders need to be evaluated separately.

### Reducing the rate and restoring it

The link runs at 48, 12 and 48 Mbit/s for equal intervals. A and B give
the rates for the whole run. End gives the combined goodput and fairness
of the final third, after the rate returns to 48 Mbit/s.

| Flows | s | A | B | 0.8 A / B | 0.9 A / B | J 0.8 | J 0.9 | End 0.8 | End 0.9 | End J 0.9 |
| ---: | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 12 | Linux | CUBIC | 32.849 / 2.084 | 32.595 / 2.431 | 0.563 | 0.574 | 46.354 | 46.356 | 0.575 |
| 2 | 12 | CUBIC | Linux | 32.659 / 1.538 | 15.923 / 19.053 | 0.547 | 0.992 | 45.828 | 46.309 | 0.945 |
| 2 | 12 | Linux | BBR | 22.253 / 11.360 | 28.917 / 5.755 | 0.783 | 0.692 | 42.365 | 45.841 | 0.713 |
| 2 | 12 | BBR | Linux | 13.226 / 20.515 | 17.268 / 16.709 | 0.955 | 0.995 | 42.522 | 43.236 | 0.963 |
| 8 | 12 | Linux | CUBIC | 28.469 / 6.277 | 28.311 / 6.534 | 0.624 | 0.603 | 46.268 | 46.417 | 0.618 |
| 8 | 12 | CUBIC | Linux | 31.113 / 3.565 | 14.444 / 20.227 | 0.613 | 0.950 | 45.931 | 46.192 | 0.788 |
| 8 | 12 | Linux | BBR | 9.381 / 24.991 | 9.669 / 24.941 | 0.629 | 0.545 | 43.472 | 44.512 | 0.768 |
| 8 | 12 | BBR | Linux | 20.587 / 12.706 | 21.739 / 11.960 | 0.924 | 0.899 | 41.832 | 42.585 | 0.897 |
| 8 | 120 | Linux | CUBIC | 20.776 / 14.068 | 22.015 / 12.884 | 0.916 | 0.904 | 46.431 | 46.617 | 0.919 |
| 8 | 120 | CUBIC | Linux | 21.907 / 12.900 | 16.421 / 18.470 | 0.933 | 0.969 | 46.506 | 46.528 | 0.974 |
| 8 | 120 | Linux | BBR | 17.505 / 17.452 | 16.904 / 17.977 | 0.950 | 0.955 | 46.585 | 46.601 | 0.928 |
| 8 | 120 | BBR | Linux | 15.377 / 19.596 | 15.222 / 19.752 | 0.969 | 0.966 | 46.627 | 46.635 | 0.915 |

For two flows with Linux starting first and BBR second, BBR's share
fell even though the total delivered in the last four seconds increased.
In the other order the aggregate index rose to 0.995. With eight flows
both BBR orders had lower median fairness in the short runs.
Over 120 s with eight senders and Trames CUBIC starting first, the
later Linux group rose from 12.900 to 18.470 Mbit/s. With Linux first
and BBR second the full-run index was 0.955 on 0.9, up from just 0.602
in the opening 12 s of those runs.

### Periodic loss at 48 Mbit/s

Every 251st admitted packet per flow is lost after serialization.
These are 12 s measurements. As with the simulation, a regular loss
schedule can affect each controller differently.

| Flows | A | B | 0.8 A / B | 0.9 A / B | J 0.8 | J 0.9 |
| ---: | --- | --- | ---: | ---: | ---: | ---: |
| 2 | Linux | CUBIC | 2.677 / 2.591 | 2.673 / 2.909 | 1.000 | 0.998 |
| 2 | CUBIC | Linux | 2.778 / 2.760 | 2.990 / 2.759 | 1.000 | 0.998 |
| 2 | Linux | BBR | 2.669 / 33.543 | 2.671 / 32.809 | 0.579 | 0.581 |
| 2 | BBR | Linux | 33.502 / 2.756 | 32.823 / 2.700 | 0.582 | 0.582 |
| 8 | Linux | CUBIC | 11.386 / 12.870 | 11.064 / 13.536 | 0.996 | 0.988 |
| 8 | CUBIC | Linux | 11.918 / 9.937 | 12.363 / 10.705 | 0.989 | 0.995 |
| 8 | Linux | BBR | 8.176 / 38.041 | 8.701 / 37.788 | 0.670 | 0.711 |
| 8 | BBR | Linux | 37.018 / 8.888 | 34.157 / 10.684 | 0.724 | 0.782 |

In both starting orders one Linux CUBIC and one Trames CUBIC sender
scored 0.998 with 0.9. Together they delivered under 6 Mbit/s. Replacing
the Trames sender with BBR lifted the combined rate above 35 Mbit/s
but left the Linux stream below 3 Mbit/s. A high index alone does not
establish good utilization.

The scheduler sometimes delivered a sample late. Across all 200 trials
the median of the per-trial worst delays was 0.180 ms and the largest
was 60.496 ms. The rates use the nominal intervals between samples.
Treat small changes and the time to regain a share as estimates.

## Dual-stack echo over TUN

These [wall-clock tests](../delayed-echo.py) share one serializer per
direction between concurrent IPv4 and IPv6 connections. Linux sends
a request on each. Rust reads and echoes while the requests are still in
flight. Linux compares each byte and both sides must send FIN. Each
rate counts only the two echoed payloads, starting at the first accept
and ending when Linux sees the last EOF.

Faults apply to requests (`to-rust`), replies (`to-linux`), both or
neither. In each selected direction the driver counts TCP packets with
at least 512 payload bytes from one. It drops packets 21, 172, … after
serialization. Of the survivors it delays packets numbered 23 modulo
67 by 8 ms and sends an extra copy of packets numbered 33 modulo 191
after 1 ms. The copies use no additional serialization time.

[0.8](delay08.jsonl) and [0.9](delay09.jsonl) each ran five times per
setting with 3 MiB + 17 bytes per family. Columns show median Mbit/s.

| Mbit/s each way | RTT ms | Faults | CUBIC 0.8 | CUBIC 0.9 | BBR 0.8 | BBR 0.9 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 12 | 20 | none | 10.403 | 10.396 | 9.610 | 9.688 |
| 12 | 20 | both | 8.628 | 8.481 | 9.086 | 9.318 |
| 12 | 80 | none | 10.558 | 10.560 | 8.702 | 8.838 |
| 12 | 80 | both | 4.201 | 4.087 | 4.929 | 5.266 |
| 48 | 80 | none | 34.586 | 34.617 | 32.666 | 32.663 |
| 48 | 80 | both | 3.360 | 3.695 | 3.785 | 3.732 |
| 48 | 80 | to-linux | 4.382 | 4.372 | 14.937 | 13.865 |
| 48 | 80 | to-rust | 3.536 | 4.268 | 3.961 | 3.460 |

[Longer transfers](long-echo.jsonl) use 8 MiB + 17 bytes per family,
80 ms RTT and six pairs per setting. Each pair uses both builds with
alternating order across repetitions. Change is the median percentage
change within pairs. Wins count pairs where 0.9 delivered more Mbit/s.

| Sender | Mbit/s each way | Faults | 0.8 | 0.9 | Change | Wins |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| BBR | 48 | none | 39.5380 | 39.5310 | -0.12% | 2/6 |
| BBR | 48 | to-linux | 16.9110 | 16.9470 | -3.10% | 2/6 |
| CUBIC | 48 | to-linux | 4.4970 | 4.3490 | -3.84% | 2/6 |
| CUBIC | 48 | to-rust | 3.7435 | 3.7490 | -3.27% | 2/6 |
| CUBIC | 12 | both | 3.7215 | 3.8300 | +3.02% | 5/6 |
| BBR | 12 | both | 3.8825 | 4.0520 | +4.98% | 5/6 |

Four cases have another 20 pairs each, with the same 8 MiB + 17 bytes.
See [BBR](bbr-loss.jsonl) and [CUBIC](cubic-48-to-linux.jsonl) at
48 Mbit/s and [CUBIC](cubic-12-both.jsonl) and [BBR](bbr-12-both.jsonl)
at 12 Mbit/s.

| Sender | Mbit/s each way | Faults | 0.8 | 0.9 | Change | Wins |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| BBR | 48 | to-linux | 16.5275 | 16.5140 | -1.07% | 9/20 |
| CUBIC | 48 | to-linux | 4.3605 | 4.4605 | +3.01% | 14/20 |
| CUBIC | 12 | both | 3.7635 | 3.7925 | +1.35% | 13/20 |
| BBR | 12 | both | 4.0105 | 4.0495 | -0.62% | 9/20 |

All 392 trials delivered both payloads. In the short 48 Mbit/s tests without
faults, both controllers had similar medians across versions.
With faults only on the 48 Mbit/s reply path, CUBIC won two of six
pairs and fourteen of a separate twenty. BBR in the latter test ranged
from −51.59% to +48.13% within pairs. The sign of a small median change
alone is weak evidence for a general improvement on impaired paths.

## Reproduction

Use a checkout with the `v0.8.0` tag, a current Rust toolchain and Python
3. The following commands run from the workspace root in one shell.
The simulation driver builds both versions in temporary directories.
Changing the test driver in the extracted 0.8 tree leaves the stack
implementation untouched.

```sh
set -e
work=$(mktemp -d)
mkdir "$work/old"
git archive v0.8.0 | tar -x -C "$work/old"
cargo test --workspace --locked --all-features
cargo test --release --locked --all-features --test streams bottleneck:: -- --ignored
python3 -IB validation/0.9/flows.py "$work/flowlogs" --previous "$work/old" > "$work/flows.csv"
cmp "$work/flows.csv" validation/0.9/flows.csv

driver=crates/trames-tcpip-core/tests/streams/impairment.rs
cp "$driver" "$work/old/$driver"
export TRAMES_TCP_SWEEP=1000000 TRAMES_TCP_SEED=0
(cd "$work/old" && cargo test --locked --release --all-features --test streams \
  extended_recovery_sweep_automatic -- --ignored --nocapture) > "$work/08.log"
cargo test --locked --release --all-features --test streams \
  extended_recovery_sweep -- --ignored --nocapture > "$work/09.log"
python3 -IB validation/0.9/recovery.py "$work/08.log" "$work/09.log" > "$work/recovery.csv"
cmp "$work/recovery.csv" validation/0.9/recovery.csv
python3 -IB validation/0.9/tails.py "$work/old" > "$work/tails.csv"
cmp "$work/tails.csv" validation/0.9/tails.csv
TRAMES_TCP_SEED=314082 TRAMES_TCP_SWEEP=1 cargo test --release --locked --all-features \
  --test streams impairment::extended_recovery_sweep_automatic -- --exact --ignored --nocapture
unset TRAMES_TCP_SWEEP TRAMES_TCP_SEED
python3 -IB validation/0.9/replay.py "$work/old" > "$work/replay.csv"
cmp "$work/replay.csv" validation/0.9/replay-314082.csv
```

### Check stored measurements offline

The competition verifier checks the driver, service clock and setup
script hashes. It recomputes rates and fairness from cumulative byte
counters and checks the run schedule, induced loss counts and final
delivery. The echo verifiers check both families and the fault directions.

```sh
v=validation/0.9
python3 -IB "$v/competition.py" "$v/competition.jsonl"
python3 -IB "$v/competition.py" "$v/controls.jsonl" --control
for tag in 08 09; do
  python3 -IB validation/summarize-delays.py "$v/delay$tag.jsonl"
done
long=validation/0.8/long-echo.py
python3 -IB "$long" "$v/long-echo.jsonl" --versions 0.8 0.9
python3 -IB "$long" "$v/bbr-loss.jsonl" --versions 0.8 0.9 --bbr-loss
for item in cubic-48-to-linux cubic-12-both bbr-12-both; do
  python3 -IB "$long" "$v/$item.jsonl" --versions 0.8 0.9 --repeat-case "$item"
done
```

### Collect new wall-clock samples

Use Linux with TUN, `ip`, CUBIC and permission to create a network
namespace. These commands use `unshare -Urn` as a regular user or
`unshare -n` as root. Where unprivileged namespaces are disabled,
`competition.py --sudo-netns` can use `sudo -n` to set up the private
link and drop privileges before running the test. Expect variations
in timing and flow share. All output paths must be fresh.

```sh
python3 -IB "$v/competition.py" "$work/competition.jsonl" --previous "$work/old"
python3 -IB "$v/competition.py" "$work/controls.jsonl" --control --previous "$work/old"
cargo build --release --locked --example ip_echo --features autoconf \
  --manifest-path "$work/old/Cargo.toml" --target-dir "$work/bin08"
cargo build --release --locked --example ip_echo --features autoconf --target-dir "$work/bin09"
old="$work/bin08/release/examples/ip_echo"
new="$work/bin09/release/examples/ip_echo"
python3 -IB validation/0.7/compare-delays.py "$old" "$new" "$work/short" --labels 08 09
python3 -IB "$long" "$work/long-echo.jsonl" --versions 0.8 0.9 --binaries "$old" "$new"
python3 -IB "$long" "$work/bbr-loss.jsonl" --versions 0.8 0.9 --bbr-loss --binaries "$old" "$new"
for item in cubic-48-to-linux cubic-12-both bbr-12-both; do
  python3 -IB "$long" "$work/$item.jsonl" --versions 0.8 0.9 --repeat-case "$item" --binaries "$old" "$new"
done
```
