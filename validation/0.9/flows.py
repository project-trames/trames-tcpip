"""Collect both stack versions and both upgrade orders in the same FIFO."""
import argparse
import collections
import csv
from pathlib import Path
import re
import statistics
import subprocess
import sys

HERE = Path(__file__).resolve().parent
GROUPS = [
    ("final", "constant", 192, ["--all-paths"]),
    ("long", "constant", 32, ["--sustained"]),
    ("step", "step", 32, ["--profile", "step"]),
    ("steplong", "step", 32, ["--profile", "step", "--sustained"]),
    ("loss", "loss", 32, ["--profile", "loss"]),
    ("losslong", "loss", 32, ["--profile", "loss", "--sustained"]),
    ("reno", "reno", 240, ["--reno"]),
    ("renolong", "reno", 40, ["--reno", "--sustained"]),
    ("unequal", "unequal", 128, ["--unequal-rtt"]),
    ("unequallong", "unequal", 128, ["--unequal-rtt", "--sustained"]),
]
HEADER = (
    "profile seconds version_a version_b capacity_Mbps rtt_a_ms rtt_b_ms queue_bdp "
    "tick_us stagger_ms a b a_Mbps b_Mbps jain drops_a drops_b min_window_jain "
    "injected_a_at_stop injected_b_at_stop "
    "first_a_Mbps first_b_Mbps first_jain middle_a_Mbps middle_b_Mbps middle_jain "
    "last_a_Mbps last_b_Mbps last_jain"
).split()
RESULT = re.compile(
    r"(\d+)Mbps (\d+)ms (\d+)BDP \[(\w+), (\w+)\] tick=(\d+)us stagger=(\d+)ms "
    r"Mbps=([\d.]+),([\d.]+) J=([\d.]+) drops=(\d+),(\d+) windows=(\d+)"
)
PHASE = re.compile(
    r"profile=(Step|Loss) phase=(\d+) Mbps=([\d.]+),([\d.]+) J=([\d.]+) "
    r"drops=\[\d+, \d+\] injected=\[(\d+), (\d+)\]"
)


def parse(lines, profile, count, sustained):
    windows, phases = [], []
    paths = collections.defaultdict(set)
    control = {("0.8", "0.8"), ("0.9", "0.9")}
    if profile not in ("reno", "unequal"):
        control.update([("0.8", "0.9"), ("0.9", "0.8")])
    versions = rtts = None
    injected = ("", "")
    for line in lines:
        if line.startswith("versions="):
            versions = tuple(line[9:].split(","))
            rtts = None
        elif line.startswith("rtt_ms="):
            rtts = line[7:].split(",")
        elif line.startswith("end="):
            end, x, y, j = re.fullmatch(
                r"end=(\d+)s .* Mbps=([\d.]+),([\d.]+) J=([\d.]+)", line
            ).groups()
            if int(end) != 15 + 12 * len(windows):
                raise ValueError(line)
            windows.append((x, y, j))
        elif phase := PHASE.fullmatch(line):
            kind, number, x, y, j, ia, ib = phase.groups()
            if profile != kind.lower() or int(number) != len(phases) + 1:
                raise ValueError(line)
            phases.append((x, y, j))
            injected = (ia, ib)
        else:
            rate, rtt, depth, a, b, tick, lag, x, y, j, da, db, n = RESULT.fullmatch(line).groups()
            if (n, len(windows)) != (("10", 10) if sustained else ("1", 0)):
                raise ValueError(line)
            if len(phases) != (3 if profile in ("step", "loss") else 0):
                raise ValueError(line)
            for samples in (windows, phases):
                for col, total in enumerate((x, y)):
                    if samples and abs(statistics.mean(float(v[col]) for v in samples)
                                       - float(total)) > 0.00101:
                        raise ValueError(line)
            path = (rate, *(rtts or [rtt, rtt]), depth, tick, lag, a, b)
            if (len(path) != 8 or (rtts is not None) != (profile == "unequal")
                    or path in paths[versions]):
                raise ValueError(line)
            paths[versions].add(path)
            yield [profile, 12 * int(n), *versions, *path, x, y, j, da, db,
                   min((v[2] for v in windows), default=""), *injected,
                   *([s for v in phases for s in v] if phases else [""] * 9)]
            windows, phases = [], []
            injected = ("", "")
    if windows or phases or paths.keys() != control or any(
            len(p) != count or p != paths["0.9", "0.9"] for p in paths.values()):
        raise ValueError(f"incomplete comparison for {profile}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", type=Path, help="new log directory with --previous, otherwise existing")
    parser.add_argument("--previous", type=Path, help="workspace extracted from v0.8.0")
    args = parser.parse_args()
    if args.previous:
        args.logs.mkdir(parents=True, exist_ok=False)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(HEADER)
    for label, profile, count, options in GROUPS:
        path = args.logs / f"mixed-{label}.log"
        if args.previous:
            with path.open("x") as log:
                subprocess.run([sys.executable, "-IB", HERE.parent / "0.8/mixed.py",
                                args.previous, "--defaults", *options], check=True, stdout=log)
        rows = list(parse(path.read_text().splitlines(), profile, count, "--sustained" in options))
        writer.writerows(rows)


if __name__ == "__main__":
    main()
