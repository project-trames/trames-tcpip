#!/usr/bin/env python3
"""Alternate two ip_echo executables in isolated Linux network namespaces."""
import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys

HERE = Path(__file__).resolve().parents[1]
CHECKS = runpy.run_path(str(HERE / "summarize-delays.py"))
NAMESPACE = ["unshare", "-n" if os.geteuid() == 0 else "-Urn"]


def schedule():
    for i in range(5):
        policies = ("cubic", "bbr") if i % 2 == 0 else ("bbr", "cubic")
        for j, (mbps, rtt, faults) in enumerate(CHECKS["profiles"]()):
            for z, policy in enumerate(policies):
                for index in ((0, 1) if (i + j + z) % 2 == 0 else (1, 0)):
                    yield index, policy, mbps, rtt, faults


def compare(binaries, out, labels=("06", "07")):
    for binary in binaries:
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError(f"expected executable {binary}")
    out.mkdir(parents=True, exist_ok=False)
    paths = [out / f"delay{tag}.jsonl" for tag in labels]
    with paths[0].open("x") as old, paths[1].open("x") as new:
        for index, policy, mbps, rtt, faults in schedule():
            print(paths[index].name, policy, mbps, rtt, faults, file=sys.stderr, flush=True)
            result = subprocess.check_output([
                *NAMESPACE, sys.executable, "-I", "-B", HERE / "delayed-echo.py",
                binaries[index].resolve(), policy, "--rate", str(mbps),
                "--rtt", str(rtt), "--faults", faults,
            ], timeout=90, text=True)
            row = json.loads(result)
            CHECKS["check"](row)
            if (row["policy"], row["mbps"], row["rtt"], row["faults"]) != (policy, mbps, rtt, faults):
                raise ValueError(row)
            print(result.strip(), file=(old, new)[index], flush=True)
    for path in paths:
        print(path)
        CHECKS["summarize"](path)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("output", type=Path, help="new directory for both JSONL files")
    parser.add_argument("--labels", nargs=2, default=("06", "07"), metavar=("OLD", "NEW"))
    args = parser.parse_args()
    if len(set(args.labels)) != 2 or not all(tag.isdecimal() for tag in args.labels):
        parser.error("use distinct numeric version labels")
    compare([args.old, args.new], args.output, args.labels)
