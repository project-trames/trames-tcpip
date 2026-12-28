"""Run or verify the paired Linux shared-link experiments from this directory."""
import argparse
from collections import defaultdict
import hashlib
import json
import math
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
KERNEL = [("Linux", "Cubic", 2, 480), ("Cubic", "Linux", 2, 480),
          ("Linux", "Bbr", 1, 500), ("Bbr", "Linux", 1, 500)]
STACK = [("Cubic", "Cubic", 2, 480), ("Cubic", "Bbr", 2, 480),
         ("Bbr", "Cubic", 1, 500), ("Bbr", "Bbr", 1, 500)]
CONTROL = [("Linux", "Linux", 2, 480), ("Linux", "Linux", 1, 500)]
CONTROLS = [("control", 2, "constant", 12, 4), ("control", 2, "constant", 120, 2)]
GROUPS = [
    ("kernel", 2, "constant", 12, 4),
    ("kernel", 2, "constant", 120, 2),
    ("kernel", 8, "constant", 12, 2),
    ("kernel", 2, "step", 12, 2),
    ("kernel", 8, "step", 12, 2),
    ("kernel", 8, "step", 120, 2),
    ("kernel", 2, "loss", 12, 2),
    ("kernel", 8, "loss", 12, 2),
    ("stack", 2, "constant", 12, 4),
]


def run(previous, output, sudo, groups):
    with tempfile.TemporaryDirectory() as scratch, output.open("xb") as log:
        for i, (opponent, n, profile, duration, pairs) in enumerate(groups):
            path = Path(scratch) / f"{i}.jsonl"
            subprocess.run([
                sys.executable, "-IB", HERE / "share.py", previous, path,
                "--opponent", opponent, "--flows", str(n), "--profile", profile,
                "--seconds", str(duration), "--pairs", str(pairs),
                *(["--sudo-netns"] if sudo else []),
            ], check=True)
            log.write(path.read_bytes())
            log.flush()


def experiments(groups=GROUPS):
    for opponent, n, profile, seconds, pairs in groups:
        cases = {"kernel": KERNEL, "stack": STACK, "control": CONTROL}[opponent]
        for i in range(pairs):
            for case in cases[::1 - 2 * (i % 2)]:
                order = 1 - 2 * ((i + cases.index(case)) % 2)
                for k, v in enumerate(("0.8", "0.9")[::order]):
                    yield n, profile, seconds, list(case), i + 1, k + 1, v


def rates(samples):
    return [(y - x) / ((len(samples) - 1) * 125_000)
            for x, y in zip(samples[0], samples[-1])]


def fairness(speeds):
    return sum(speeds)**2 / (len(speeds) * sum(x*x for x in speeds))


def check(row, expected):
    keys = ("flows", "profile", "seconds", "case", "pair", "position", "version")
    if tuple(row[k] for k in keys) != expected:
        raise ValueError(f"expected {expected}")
    n, profile, seconds, case = expected[:4]
    bins = row["samples"]
    if (len(bins) != seconds + 1 or row["sent"] != row["received"]
            or not 0 <= row["max_sample_lag_us"] < 1_000_000
            or not (seconds + 3) * 1_000_000 <= row["end_us"] < (seconds + 43) * 1_000_000):
        raise ValueError("incomplete transfer or timing")
    for counts in [*bins, *(row[k] for k in ("received", "start_us", "packets", "drops", "injected"))]:
        if len(counts) != n or any(type(x) is not int or x < 0 for x in counts):
            raise ValueError("invalid counter")
    for i, values in enumerate(zip(*bins)):
        losses = row["packets"][i] // 251 if profile == "loss" else 0
        start = 500_000 + (i % 2) * case[3] * 1000
        if (not start <= row["start_us"][i] < 3_000_000
                or row["injected"][i] != losses or values[-1] > row["received"][i]
                or any(x > y for x, y in zip(values, values[1:]))):
            raise ValueError(f"invalid progress for stream {i}")
    speeds = rates(bins)
    if (min(speeds) <= 0 or speeds != row["Mbps"]
            or not math.isclose(fairness(speeds), row["jain"], rel_tol=1e-12)):
        raise ValueError("inconsistent delivery or fairness")


def summarize(path, selection=GROUPS):
    root = HERE.parents[1]
    sources = {
        "setup": root / "tests/linux-interop.py",
        "service": root / "crates/trames-tcpip-core/tests/streams/bottleneck/service.rs",
        "driver": HERE / "share.rs",
    }
    hashes = {k + "_sha256": hashlib.sha256(p.read_bytes()).hexdigest()
              for k, p in sources.items()}
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    trials = list(experiments(selection))
    if len(rows) != len(trials):
        raise ValueError(f"expected {len(trials)} measurements")
    groups = defaultdict(list)
    for row, trial in zip(rows, trials):
        check(row, trial)
        if (not re.fullmatch("[0-9a-f]{64}", row["binary_sha256"])
                or any(row[k] != v for k, v in hashes.items())):
            raise ValueError("check driver, setup, service or build identifier")
        n, profile, seconds, case = trial[:4]
        speeds = row["Mbps"]
        last = rates(row["samples"][2 * seconds // 3:])
        key = (n, profile, seconds, *case, row["version"])
        groups[key].append((
            sum(speeds[::2]), sum(speeds[1::2]), min(speeds), row["jain"],
            sum(row["drops"]), sum(row["injected"]), sum(last), fairness(last),
        ))
    print(len(rows), "verified transfers, max sample lag (us)",
          max(r["max_sample_lag_us"] for r in rows))
    print("flows profile seconds A B BDP lag_ms version count Mbps_A Mbps_B slowest J drops injected last_Mbps last_J")
    for group, records in groups.items():
        print(*group, len(records), *(f"{median(c):.3f}" for c in zip(*records)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path, help="existing JSONL, or new file with --previous")
    parser.add_argument("--previous", type=Path, help="workspace extracted from v0.8.0")
    parser.add_argument("--sudo-netns", action="store_true", help="see share.py")
    parser.add_argument("--control", action="store_true", help="two Linux CUBIC senders")
    args = parser.parse_args()
    selection = CONTROLS if args.control else GROUPS
    if args.previous:
        run(args.previous, args.file, args.sudo_netns, selection)
    summarize(args.file, selection)
