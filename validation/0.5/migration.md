# Moving a 0.1.1 client to 0.5.0

These notes compare [706a8ea](https://github.com/project-trames/trames-tcpip/tree/706a8ea8fe5a176e235f5bac13cd6717d4e81e7c)
with [489f919](https://github.com/project-trames/trames-tcpip/tree/489f919d65ee7c9fb0802f32f0d4d42d83fb61bc).
Update both crates together if you import the wire crate directly. The
core crate depends on the matching wire version. Both still target Rust
1.88. The default feature set keeps the IP-only, caller-driven interface.

## Changes that can require a source edit

| Existing code | Update |
|---|---|
| Full `device::PacketMeta` initializer | Add `udp_segment_size: 0` for ordinary packets or fill unused fields with `..PacketMeta::default()`. |
| Exhaustive `tcp::CongestionControl` match | Handle `Bbr`. The default remains `Cubic`. |
| Exhaustive `tcp::Failure` match | Handle `NetworkUnreachable`, `PermissionDenied`, `ProtocolUnreachable` and `ParameterProblem`. |
| Exhaustive `udp::SendError` match | Handle `InvalidSegment` separately from queue exhaustion and oversized datagrams. |

One external `no_std` client used a full initializer and all three exhaustive
matches. It compiled against 0.1.1. With 0.5.0, Rust reported one missing
field and three non-exhaustive matches. Adding the field and variants
listed above made that same client compile.

## Devices and callbacks

- `device::Packet` names the existing `(Vec<u8>, PacketMeta)` tuple.
  An existing `Device::receive` implementation can keep its tuple signature.
- `Device::udp_gso_max_size` defaults to zero. The stack then segments
  before transmission. A device that advertises a nonzero limit must
  honor the full checksummed datagrams and segment them before exposing
  them on an ordinary wire. TCP and UDP segmentation sizes are mutually
  exclusive.
- The new `raw::ErrorReceiver::report`, `udp::ErrorReceiver::report` and
  `udp::ErrorReceiver::too_big` methods have defaults. Existing
  `unreachable` implementations remain usable.
- `socket::Shared` is an alias for `Arc` on targets with pointer-width
  atomics. On targets without them, it uses `Rc`. Keep the latter
  callbacks and sockets in one execution context. See the
  [bare-metal checks](README.md#bare-metal-callbacks).

## Rescheduling TCP

Use the earliest deadline returned by `Interface::poll_at` and recompute it
after processing incoming packets, socket changes or a timer. The next
wakeup can be a recovery action, even if an application timeout is pending.

- **A corked write.** In the [stream fixture](../../crates/trames-tcpip-core/tests/streams.rs)
  the data leaves at 5,200 ms. A tail loss probe now wakes the stack at
  5,244 ms. After servicing it, the application deadline is still 5,300 ms
  and the unacknowledged write times out there.
- **An unanswered keepalive.** The fixture uses a 100 ms keepalive
  interval and an 80 ms user timeout. After a probe at 204 ms, the next
  wakeup is now 304 ms instead of 284 ms. The stack evaluates the idle
  period at a retry after at least one unanswered probe. Use
  `set_keepalive` with `tcp::KeepAlive` to set idle time, retry interval
  and probe count independently. The older `set_keep_alive` method sets
  idle time and interval to the same value and uses nine probes.

These times come from deterministic fixtures. RTT, loss and application
activity affect the deadlines on a live connection.

## Compatibility check

The old core and wire integration tests and the old `ip_echo` example were
copied into separate client packages outside the workspace. Each client
depended on the corresponding library by path. The 41 integration tests
were run on macOS ARM64 with Rust 1.101 and
Linux ARM64 with Rust 1.88, using distinct target directories for each
client revision.

| Client | Libraries | Result on each host |
|---|---|---|
| Original 0.1.1 | 0.1.1 | 41 passed |
| Original 0.1.1 | 0.5.0, default and all features | 39 passed in each build. Two deadline assertions differed. |
| Updated timer expectations | 0.5.0, default and all features | 41 passed in each build |

The update serviced the extra tail probe, checked the unchanged absolute
timeout and moved the expected keepalive wakeup to the retry. The two
original failures were `deadlines_cork_defer_and_user_timeout` and
`user_timeout_tracks_probes_and_a_blocked_window_but_not_idle_time`.

The unmodified 0.1.1 `ip_echo` example also ran against the
[original Linux TUN fixture](https://github.com/project-trames/trames-tcpip/blob/706a8ea8fe5a176e235f5bac13cd6717d4e81e7c/tests/linux-interop.py)
on ARM64 Linux with Rust 1.88. It passed on the old libraries and on
both new feature configurations. Each run exercised IPv4 and IPv6,
active and passive open, half-close, reset, UDP and ICMP, four dropped
TCP segments and eight waves of 24 concurrent streams. This exercise
covers those callers and their observable behavior only.
