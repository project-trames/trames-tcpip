#!/usr/bin/env python3
"""Exchange two TCP streams with Linux over a delayed, full-duplex TUN link.

Run from the workspace root in a disposable network namespace. Each endpoint
has its own clock. The queues below schedule IP packets in real time.
"""
import argparse
import contextlib
import hashlib
import heapq
import json
import os
from pathlib import Path
import runpy
import select
import socket
import subprocess
from time import monotonic

ROOT = Path(__file__).resolve().parents[1]
INTEROP = runpy.run_path(str(ROOT / "tests/linux-interop.py"))


class Link:
    """One serializer per direction, shared by the IPv4 and IPv6 streams."""

    def __init__(self, args, destination):
        self.delay = args.rtt / 2000
        self.rate = args.rate * 1_000_000
        self.faults = args.faults in ("both", destination)
        self.end = 0.0
        self.queue = []
        self.data = self.drops = self.delayed = self.duplicates = self.bytes = 0
        self.fin = set()

    def push(self, packet):
        assert packet and len(packet) <= 1500
        version = packet[0] >> 4
        ip_len = (packet[0] & 15) * 4 if version == 4 else 40
        tcp = (packet[9] if version == 4 else packet[6]) == 6
        self.bytes += len(packet)
        self.end = max(self.end, monotonic()) + len(packet) * 8 / self.rate
        when = self.end + self.delay
        # This fixture emits plain IPv4 or IPv6 without extension headers.
        if tcp:
            if packet[ip_len + 13] & 1:
                self.fin.add(version)
            tcp_len = (packet[ip_len + 12] >> 4) * 4
            if len(packet) - ip_len - tcp_len >= 512:
                self.data += 1
                if self.faults:
                    # Model impairments after serialization. Loss still consumes
                    # bandwidth. Duplicate delivery has no serialization cost.
                    if self.data % 151 == 21:
                        self.drops += 1
                        return
                    if self.data % 67 == 23:
                        self.delayed += 1
                        when += 0.008
                    if self.data % 191 == 33:
                        self.duplicates += 1
                        heapq.heappush(self.queue, (when + 0.001, packet))
        heapq.heappush(self.queue, (when, packet))

    def send_ready(self, send):
        now = monotonic()
        while self.queue and self.queue[0][0] <= now:
            _, packet = self.queue[0]
            try:
                written = send(packet)
            except BlockingIOError:
                return
            if written is None:  # Nonblocking FileIO can have no space yet.
                return
            if written != len(packet):
                raise RuntimeError("partial IP packet")
            heapq.heappop(self.queue)

    def info(self):
        return dict(bytes=self.bytes, data=self.data, drops=self.drops, delayed=self.delayed,
                    duplicates=self.duplicates, fin=sorted(self.fin))


class Peer:
    """Linux application. Keep reading while writing to avoid a full-duplex stall."""

    def __init__(self, stream, family, size):
        self.buf = memoryview(hashlib.shake_128(bytes([family])).digest(size))
        self.tx = self.rx = 0
        self.family = family
        self.stream = stream
        self.start = monotonic()
        self.end = None
        stream.setblocking(False)

    def write(self):
        try:
            self.tx += self.stream.send(self.buf[self.tx:self.tx + 65536])
        except BlockingIOError:
            return
        if self.tx == len(self.buf):
            self.stream.shutdown(socket.SHUT_WR)

    def read(self):
        try:
            piece = self.stream.recv(65536)
        except BlockingIOError:
            return
        if not piece:
            assert self.tx == self.rx == len(self.buf), (self.family, self.tx, self.rx)
            self.end = monotonic()
            return
        if self.buf[self.rx:self.rx + len(piece)] != piece:
            raise AssertionError(("stream mismatch", self.family, self.rx))
        self.rx += len(piece)


def exchange(args, resources, tun, parent, servers, stack):
    peers = {}
    rust = Link(args, "to-linux")
    linux = Link(args, "to-rust")
    deadline = monotonic() + args.timeout
    while True:
        now = monotonic()
        if now >= deadline or stack.poll() is not None:
            progress = [(p.family, p.tx, p.rx) for p in peers.values()]
            raise RuntimeError(("stalled link or exit", stack.returncode, progress))
        readers = [parent, tun, *servers, *(p.stream for p in peers.values() if p.end is None)]
        writers = [p.stream for p in peers.values() if p.tx < len(p.buf)]
        wakeup = deadline
        for link, sink in ((rust, tun), (linux, parent)):
            if link.queue:
                due = link.queue[0][0]
                if due <= now:
                    writers.append(sink)
                else:
                    wakeup = min(wakeup, due)
        if not servers and all(p.end is not None for p in peers.values()):
            if not rust.queue and not linux.queue:
                break
        ready, writable, _ = select.select(readers, writers, [], max(0, wakeup - monotonic()))
        if tun in writable:
            rust.send_ready(tun.write)
        if parent in writable:
            linux.send_ready(parent.send)
        if parent in ready:
            rust.push(parent.recv(65536))
        if tun in ready:
            packet = tun.read(65536)
            if packet is not None:
                linux.push(packet)
        for listener in tuple(servers):
            if listener in ready:
                client = resources.enter_context(listener.accept()[0])
                peers[client] = Peer(client, servers.pop(listener), args.size)
        for peer in peers.values():
            if peer.stream in writable:
                peer.write()
            if peer.stream in ready:
                peer.read()

    assert len(peers) == 2 and rust.fin == linux.fin == {4, 6}
    for link in (rust, linux):
        if link.faults and not (link.drops and link.delayed and link.duplicates):
            raise AssertionError(("not enough large packets to exercise impairments", link.info()))
    seconds = max(p.end for p in peers.values()) - min(p.start for p in peers.values())
    durations = {p.family: round(p.end - p.start, 4) for p in peers.values()}
    return dict(policy=args.policy, rtt=args.rtt, mbps=args.rate, faults=args.faults,
                bytes_per_family=args.size, seconds=round(seconds, 4),
                down_Mbps=round(16 * args.size / seconds / 1e6, 3),
                v4_seconds=durations[4], v6_seconds=durations[6],
                rust=rust.info(), linux=linux.info())


def run(args):
    with contextlib.ExitStack() as resources:
        tun = resources.enter_context(open("/dev/net/tun", "r+b", buffering=0))
        INTEROP["setup"](tun, False, False)
        parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM)
        resources.enter_context(parent)
        resources.enter_context(child)
        parent.setblocking(False)
        os.set_blocking(tun.fileno(), False)
        servers = {}
        for family, address, _ in INTEROP["PAIRS"]:
            listener = resources.enter_context(socket.socket(family, socket.SOCK_STREAM))
            listener.bind((address, 4100))
            listener.listen(1)
            servers[listener] = 4 if family == socket.AF_INET else 6

        env = dict(os.environ)
        for key in ("TRAMES_TCP_BBR", "TRAMES_TAP", "TRAMES_AUTOCONF"):
            env.pop(key, None)
        if args.policy == "bbr":
            env["TRAMES_TCP_BBR"] = "1"
        with subprocess.Popen([args.example], stdin=child, env=env) as stack:
            child.close()
            try:
                result = exchange(args, resources, tun, parent, servers, stack)
                parent.settimeout(3)
                parent.send(b"")
                assert stack.wait(3) == 0
                return result
            finally:
                if stack.poll() is None:
                    stack.terminate()
                    try:
                        stack.wait(3)
                    except subprocess.TimeoutExpired:
                        stack.kill()
                        stack.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("example", type=Path)
    parser.add_argument("policy", choices=("cubic", "bbr"))
    parser.add_argument("--rtt", type=int, default=20, help="round-trip propagation in ms")
    parser.add_argument("--rate", type=int, default=12, help="Mbit/s per direction")
    parser.add_argument("--size", type=int, default=3 * 1024 * 1024 + 17,
                        help="bytes to echo on each connection")
    parser.add_argument("--timeout", type=int, default=75, help="seconds per run")
    parser.add_argument("--faults", nargs="?", const="both", default="none",
                        choices=("none", "both", "to-linux", "to-rust"),
                        help="apply loss, extra delay and duplication in the selected direction")
    options = parser.parse_args()
    if not __debug__:
        parser.error("run with Python assertions enabled")
    if options.rtt < 0 or min(options.rate, options.timeout, options.size) <= 0:
        parser.error("RTT must be nonnegative. Rate, timeout and size must be positive.")
    print(json.dumps(run(options)), flush=True)
