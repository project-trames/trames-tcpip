#!/usr/bin/env python3
"""Check a completed dual-stack tests/linux-interop.py soak log and emit CSV."""
import argparse
import ast
import csv
from pathlib import Path
import re
import sys


def intervals(log, seconds):
    if not re.search(r"^(TUN|TAP with ARP and NDP) interop complete, dropped \d+ TCP segments$",
                     log, re.MULTILINE):
        raise ValueError("missing final interoperability result")
    rows = []
    for line in log.splitlines():
        if not line.startswith("soak "):
            continue
        match = re.fullmatch(
            r"soak elapsed=([0-9.]+)s rounds=(\d+) TCP_bytes_each_direction_per_family=(\d+) "
            r"short_connections=(\d+) Rust_KiB=(\{.*\})", line)
        if not match:
            raise ValueError(f"invalid interval: {line}")
        elapsed = float(match[1])
        rounds, size, short = map(int, match.group(2, 3, 4))
        memory = ast.literal_eval(match[5])
        rss, peak = memory["VmRSS"], memory["VmHWM"]
        # One 131071-byte block between two nine-byte tags, per direction
        # and family. Both families open a short connection on round zero.
        if (not rounds or size != rounds * (131071 + 2 * 9)
                or short != 2 * ((rounds + 63) // 64) or not 0 < rss <= peak):
            raise ValueError(f"inconsistent counters: {line}")
        # The final report follows shutdown and can repeat the last round.
        if rows and (elapsed < rows[-1][0] or rounds < rows[-1][1]):
            raise ValueError(f"non-monotonic sample: {line}")
        rows.append((elapsed, rounds, size, short, rss, peak))
    if not rows or rows[-1][0] < seconds:
        raise ValueError("soak did not reach the requested duration")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--seconds", type=int, default=3600)
    args = parser.parse_args()
    if args.seconds < 1:
        parser.error("expected a positive duration")
    samples = intervals(args.log.read_text(), args.seconds)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("elapsed_s", "rounds", "bytes_each_direction_each_family",
                     "short_connections", "rss_KiB", "peak_rss_KiB"))
    writer.writerows(samples)
