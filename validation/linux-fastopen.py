#!/usr/bin/env python3
"""Measure native Linux echo latency with and without TCP Fast Open.

Use a fresh network namespace with loopback only. Run once per namespace
so the first request to each destination starts without a cached cookie.
This reference uses the operating system for both endpoints.
"""
import argparse
import csv
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import threading
from time import perf_counter_ns

# Linux UAPI, include/uapi/linux/tcp.h. TCP_INFO.tcpi_options is byte 5.
FASTOPEN = 23
FASTOPEN_CONNECT = 30
SYN_DATA = 32


def setup(delay):
    if (os.stat("/proc/self/ns/net").st_ino == os.stat("/proc/1/ns/net").st_ino
            or [name for _, name in socket.if_nameindex()] != ["lo"]):
        raise RuntimeError("use a fresh, disposable network namespace with only loopback")
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    Path("/proc/sys/net/ipv4/tcp_fastopen").write_text("3\n")
    subprocess.run(["tc", "qdisc", "add", "dev", "lo", "root", "netem", "delay", f"{delay}ms"],
                   check=True)
    if os.geteuid() == 0 and "SUDO_UID" in os.environ:
        os.setgroups([])
        os.setgid(int(os.environ["SUDO_GID"]))
        os.setuid(int(os.environ["SUDO_UID"]))


def read_frame(stream):
    data = bytearray()
    while len(data) < 32:
        part = stream.recv(32 - len(data))
        if not part:
            raise EOFError("early end of echo")
        data.extend(part)
    return data


def serve(server, pairs, errors):
    try:
        for index in range(2 * pairs + 2):
            with server.accept()[0] as peer:
                peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                # The last connection serves all the reused requests.
                for _ in range(pairs if index == 2 * pairs + 1 else 1):
                    peer.sendall(read_frame(peer))
    except Exception as exc:
        errors.append(exc)


def exchange(out, family, address, mode, pairs, delay):
    with socket.socket(family, socket.SOCK_STREAM) as stream:
        if mode in ("cold", "warm"):
            stream.setsockopt(socket.IPPROTO_TCP, FASTOPEN_CONNECT, 1)
        stream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        if mode == "reuse":
            stream.connect(address)
        for index in pairs:
            payload = struct.pack("!QQQQ", int(family), delay, ord(mode[0]), index)
            start = perf_counter_ns()
            if mode != "reuse":
                stream.connect(address)
            connected = perf_counter_ns()
            stream.sendall(payload)
            answer = read_frame(stream)
            end = perf_counter_ns()
            if answer != payload:
                raise AssertionError("incorrect echo")
            info = stream.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 104)
            acked = bool(info[5] & SYN_DATA)
            out.writerow((4 if family == socket.AF_INET else 6, delay, mode, index,
                          round((connected - start) / 1e6, 3), round((end - start) / 1e6, 3),
                          int(acked)))
            if acked != (mode == "warm"):
                raise AssertionError((family, mode, index, "unexpected SYN data status", acked))
        if stream.recv(1):
            raise AssertionError("extra data after echo")


def run(out, family, host, args):
    with socket.socket(family, socket.SOCK_STREAM) as server:
        server.setsockopt(socket.IPPROTO_TCP, FASTOPEN, 16)
        server.bind((host, 0))
        server.listen(16)
        address = server.getsockname()
        errors = []
        worker = threading.Thread(target=serve, args=(server, args.pairs, errors), daemon=True)
        worker.start()
        exchange(out, family, address, "cold", [0], args.delay)
        for pair in range(args.pairs):
            for mode in (("plain", "warm") if pair % 2 == 0 else ("warm", "plain")):
                exchange(out, family, address, mode, [pair], args.delay)
        exchange(out, family, address, "reuse", range(args.pairs), args.delay)
        worker.join(2)
        if errors:
            raise errors[0]
        if worker.is_alive():
            raise TimeoutError("echo service failed to stop")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--delay", type=int, required=True, help="one-way netem delay in ms")
    parser.add_argument("--pairs", type=int, default=12, help="pairs per address family")
    args = parser.parse_args()
    if args.delay <= 0 or args.pairs <= 0:
        parser.error("delay and pair count must be positive")
    # Bound any failed blocking connect or read. Nonblocking connect has a
    # different API contract and is not part of this experiment.
    signal.alarm(30 + (args.pairs * 24 + 16) * args.delay // 1000)
    setup(args.delay)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("family", "one_way_delay_ms", "phase", "pair", "connect_ms", "echo_ms",
                     "syn_data_acked"))
    run(writer, socket.AF_INET, "127.0.0.1", args)
    run(writer, socket.AF_INET6, "::1", args)
