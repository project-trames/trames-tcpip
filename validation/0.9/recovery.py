"""Combine the 0.8 and 0.9 recovery sweeps. Write times in microseconds."""
import argparse
import csv
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
LINE = re.compile(
    r"sack=([01]) cases=(\d+) tick=(1|1000)us ticks_to_idle p50=(\d+) "
    r"p95=(\d+) p99=(\d+) max=(\d+) retrans=(\d+) automatic=(true|false)"
)


def collect(path, version):
    text = path.read_text()
    count = 2 if version == "0.8" else 4
    if f"test result: ok. {count} passed; 0 failed" not in text:
        raise ValueError(f"incomplete sweep in {path}")
    samples = {}
    for match in LINE.finditer(text):
        sack, cases, tick, *times, retrans = map(int, match.groups()[:-1])
        mode = "default" if match[9] == "true" else "explicit"
        key = mode, tick, sack
        if (cases != 500_000 or key in samples or times != sorted(times)
                or times[0] <= 0 or retrans <= 0):
            raise ValueError(match[0])
        samples[key] = [version, mode, tick, sack, cases, *(n * tick for n in times), retrans]
    modes = ["default"] if version == "0.8" else ["default", "explicit"]
    expected = [(mode, tick, sack) for mode in modes for tick in (1000, 1) for sack in (0, 1)]
    if set(samples) != set(expected):
        raise ValueError(f"unexpected results in {path}")
    return [samples[k] for k in expected]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path, help="0.8 with the 0.9 test driver, automatic tests only")
    parser.add_argument("new", type=Path, help="0.9 with all four extended recovery tests")
    args = parser.parse_args()
    with (HERE.parent / "0.8/recovery.csv").open() as f:
        header, *prior = csv.reader(f)
    rows = collect(args.old, "0.8")
    explicit = [[v, "explicit", *rest] for v, *rest in prior if v == "0.8"]
    if len(explicit) != 4:
        raise ValueError("missing 0.8 explicit controls")
    rows.extend(explicit)
    rows.extend(collect(args.new, "0.9"))
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow([header[0], "pacing", *header[1:]])
    writer.writerows(rows)
