#!/usr/bin/env python3
"""Verify an entire run-delays.sh output and print Markdown rows of median goodput."""
import argparse
import collections
import json
from pathlib import Path
import statistics


def profiles():
    for rate, rtt in ((12, 20), (12, 80), (48, 80)):
        for faults in ("none", "both", "to-linux", "to-rust"):
            if rate == 48 or faults in ("none", "both"):
                yield rate, rtt, faults


def check(row, expected_size=3 * 1024 * 1024 + 17):
    size = row["bytes_per_family"]
    if size != expected_size or row["policy"] not in ("cubic", "bbr"):
        raise ValueError("unexpected transfer size or policy")
    for source, destination in (("rust", "to-linux"), ("linux", "to-rust")):
        link = row[source]
        if link["fin"] != [4, 6] or link["bytes"] < 2 * size or link["data"] <= 0:
            raise ValueError(f"incomplete delivery from {source}")
        impaired = row["faults"] in ("both", destination)
        for key in ("drops", "delayed", "duplicates"):
            valid = link[key] > 0 if impaired else link[key] == 0
            if not valid:
                raise ValueError(f"unexpected {key} from {source}")
    # Seconds and goodput are rounded separately in the fixture.
    if not all(0 < row[k] <= row["seconds"] for k in ("v4_seconds", "v6_seconds")):
        raise ValueError("invalid timing")
    expected = size * 16 / row["seconds"] / 1e6
    if not abs(row["down_Mbps"] - expected) <= 0.004:
        raise ValueError("goodput inconsistent with bytes and duration")


def summarize(path):
    samples = collections.defaultdict(list)
    for index, line in enumerate(path.read_text().splitlines(), 1):
        try:
            row = json.loads(line)
            check(row)
        except (KeyError, TypeError, ValueError) as exc:
            raise ValueError(f"{path} line {index}: {exc}") from exc
        key = row["mbps"], row["rtt"], row["faults"], row["policy"]
        samples[key].append(row["down_Mbps"])
    expected = {(*p, policy) for p in profiles() for policy in ("cubic", "bbr")}
    if samples.keys() != expected or any(len(v) != 5 for v in samples.values()):
        raise ValueError("expected five trials per profile and per policy")
    for profile in profiles():
        values = [statistics.median(samples[(*profile, policy)]) for policy in ("cubic", "bbr")]
        print(f"| {profile[0]} | {profile[1]} | {profile[2]} | {values[0]:.3f} | {values[1]:.3f} |")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, help="JSON lines written by run-delays.sh")
    summarize(parser.parse_args().path)
