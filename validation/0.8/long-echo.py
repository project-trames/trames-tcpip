#!/usr/bin/env python3
"""Repeat selected 80 ms TUN transfers with longer streams in alternating build order."""
import argparse
import collections
import json
from pathlib import Path
import runpy
import statistics
import subprocess
import sys

HERE = Path(__file__).resolve().parents[1]
COMMON = runpy.run_path(str(HERE / "0.7/compare-delays.py"))
SIZE = 8 * 1024 * 1024 + 17
VERSIONS = ("0.7", "0.8")
BBR_LOSS = ("bbr", 48, "to-linux")
PROFILES = [
    ("bbr", 48, "none"),
    BBR_LOSS,
    ("cubic", 48, "to-linux"),
    ("cubic", 48, "to-rust"),
    ("cubic", 12, "both"),
    ("bbr", 12, "both"),
]


def schedule(profiles, pairs):
    for i in range(pairs):
        for j, profile in enumerate(profiles):
            for version in VERSIONS[::1 - 2 * ((i + j) % 2)]:
                yield i + 1, version, *profile


def check(row, expected):
    COMMON["CHECKS"]["check"](row, expected_size=SIZE)
    actual = row["pair"], row["version"], row["policy"], row["mbps"], row["faults"]
    if actual != expected or row["rtt"] != 80:
        raise ValueError(row)


def run(path, binaries, profiles=PROFILES, pairs=6):
    with path.open("x") as output:
        for trial in schedule(profiles, pairs):
            pair, version, policy, rate, faults = trial
            text = subprocess.check_output([
                *COMMON["NAMESPACE"], sys.executable, "-IB", HERE / "delayed-echo.py",
                binaries[version].resolve(), policy, "--rate", str(rate), "--rtt", "80",
                "--faults", faults, "--size", str(SIZE), "--timeout", "150",
            ], timeout=165, text=True)
            row = dict(json.loads(text), pair=pair, version=version)
            check(row, trial)
            print(json.dumps(row), file=output, flush=True)
            print(*trial, row["down_Mbps"], file=sys.stderr, flush=True)


def summarize(path, profiles=PROFILES, pairs=6):
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    trials = list(schedule(profiles, pairs))
    if len(rows) != len(trials):
        raise ValueError(f"expected {len(trials)} measurements")
    data = collections.defaultdict(list)
    for row, trial in zip(rows, trials):
        check(row, trial)
        data[trial[2:], trial[1]].append(row["down_Mbps"])
    for profile in profiles:
        old, new = (data[profile, version] for version in VERSIONS)
        wins = sum(b > a for a, b in zip(old, new))
        change = statistics.median(100 * (b / a - 1) for a, b in zip(old, new))
        print(*profile, f"{statistics.median(old):.4f} {statistics.median(new):.4f}",
              f"{wins}/{pairs} median paired change {change:+.2f}%")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path, help="new file with --binaries, otherwise an existing run")
    parser.add_argument("--binaries", type=Path, nargs=2, metavar=("OLD", "NEW"))
    parser.add_argument("--versions", nargs=2, default=VERSIONS, metavar=("OLD", "NEW"))
    repeat = parser.add_mutually_exclusive_group()
    repeat.add_argument("--bbr-loss", action="store_true", help="20 pairs with faults only on the 48 Mbit/s echoes")
    cases = {"-".join(map(str, profile)): profile for profile in PROFILES}
    repeat.add_argument("--repeat-case", choices=cases, help="repeat a single profile for 20 pairs")
    args = parser.parse_args()
    if args.versions[0] == args.versions[1]:
        parser.error("provide distinct version labels")
    VERSIONS = tuple(args.versions)
    profiles, pairs = ([BBR_LOSS], 20) if args.bbr_loss else (PROFILES, 6)
    if args.repeat_case:
        profiles, pairs = [cases[args.repeat_case]], 20
    if args.binaries:
        if args.binaries[0].samefile(args.binaries[1]):
            parser.error("provide two distinct ip_echo builds")
        run(args.file, dict(zip(VERSIONS, args.binaries)), profiles, pairs)
    summarize(args.file, profiles, pairs)
