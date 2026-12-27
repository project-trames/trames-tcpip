# Linux TCP Fast Open reference

The 0.5 stack uses ordinary handshakes. This experiment estimates the
potential benefit of TCP Fast Open (TFO) for a client that frequently
reconnects to one service. Both endpoints are **native Linux sockets**.

## Method

[linux-fastopen.py](../linux-fastopen.py) requires Linux, iproute2 with
netem, Python 3 and a fresh loopback-only network namespace. Inside that
namespace it enables the Linux TFO client and server bits, sets a fixed
one-way loopback delay and creates an ephemeral local listener. A machine
that cannot create user namespaces needs an equivalent disposable test VM
or namespace with the necessary network permissions.

```sh
unshare -Urn python3 -I -B validation/linux-fastopen.py --delay 10
unshare -Urn python3 -I -B validation/linux-fastopen.py --delay 40
```

Each client sends 32 bytes and waits for the exact echo. For new connections
the timer starts before connect. The reused connection starts timing just
before the write. Each address family first uses TCP_FASTOPEN_CONNECT on
a fresh destination. Next, 12 ordinary connections alternate with 12 warm
TFO connections in pairs, reversing the order every pair. A final established
connection handles 12 more requests. The test checks TCPI_OPT_SYN_DATA
in TCP_INFO after each response. It also checks for early EOF or extra bytes.

## Results

[Raw samples](fast-open.csv) from an ARM64 Linux VM. The cold column holds
one observation per row. The other three columns give medians in milliseconds.
The nominal RTT excludes scheduling overhead.

| RTT | Family | Cold TFO | Ordinary connect | Warm TFO | Reuse |
|---:|---|---:|---:|---:|---:|
| 20 ms | IPv4 | 42.02 | 43.61 | 21.53 | 21.61 |
| 20 ms | IPv6 | 46.15 | 44.44 | 22.28 | 21.74 |
| 80 ms | IPv4 | 160.88 | 160.69 | 80.32 | 80.37 |
| 80 ms | IPv6 | 160.83 | 160.72 | 80.24 | 80.45 |

Linux reported acknowledged SYN data on all 48 warm connections and on none
of the cold, ordinary or reused exchanges. A warm reconnect saved about one
round trip in this setup. Reusing a connection offered similar latency for
this small request. The test covers blocking sockets, local paths and a
replay-tolerant echo. It gives no estimate of success on public networks.

## Implications for Trames

Keep ordinary connect as the default. A future TFO API should let the
application identify requests that tolerate duplicate delivery, as discussed
in [RFC 7413 §6.1](https://www.rfc-editor.org/rfc/rfc7413.html#section-6.1).
Test cold cache, warm reconnect, peer fallback and partial writes separately.
The Runtime would also have to preserve the different blocking and
nonblocking behaviors of [TCP_FASTOPEN_CONNECT](https://man7.org/linux/man-pages/man7/tcp.7.html)
and [MSG_FASTOPEN](https://man7.org/linux/man-pages/man2/send.2.html).
The [Linux TCP sysctl reference](https://docs.kernel.org/networking/ip-sysctl.html)
documents the per-namespace test settings.
