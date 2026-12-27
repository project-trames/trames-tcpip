#!/usr/bin/env python3
"""Reproduce the separate TCP PSH comparison from a trusted Runtime checkout."""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import tempfile


PLATFORMS = ("native", "kvm", "mac-hosted", "mac-guest")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def single_write(row, body, native):
    # Merge the two writes in Runtime's common NODELAY case. Only the
    # expected PSH on the second full segment differs between the scripts.
    mss = int(row["mss"])
    fd = 3 if "-active-" in row["scenario"] else 4
    length = 2 * mss + 17
    text = body.decode("ascii")
    text = text.replace(f"write({fd}, ..., {2*mss}) = {2*mss}",
                        f"write({fd}, ..., {length}) = {length}")
    text = text.replace(f"+.010 write({fd}, ..., 17) = 17\n", "")
    if not native:
        text = text.replace(f"> P. {1+mss}:", f"> . {1+mss}:")
    data = text.encode("ascii")
    expected = row["native_script_sha256" if native else "trames_script_sha256"]
    if text.count(" write(") != 1 or digest(data) != expected:
        raise ValueError(f"unexpected script for {row['scenario']}")
    return data


def prepare(runtime, output, rows):
    source = runtime / "tests/network"
    matrix = runpy.run_path(str(source / "packet_cases.py"))["matrix"]
    original = {case["name"]: (case, script) for case, script in matrix()}
    output.mkdir(parents=True, exist_ok=False)
    for variant in ("native", "trames"):
        tests = output / variant / "tests"
        dest = tests / "network"
        (dest / "cases").mkdir(parents=True)
        (tests / "gvisor").mkdir()
        shutil.copy2(runtime / "tests/gvisor/native-sandbox.sh", tests / "gvisor")
        for name in ("packet_cases.py", "run-packetdrill.py", "packetdrill-source.json"):
            shutil.copy2(source / name, dest)
        cases = []
        for row in rows:
            name = row["scenario"]
            case, body = original[name.replace("-single-write-", "-out-")]
            data = single_write(row, body, variant == "native")
            cases.append(dict(case, name=name, script=name + ".pkt"))
            (dest / "cases" / (name + ".pkt")).write_bytes(data)
        (dest / "cases.json").write_text(json.dumps({"cases": cases}, indent=2) + "\n")
        print(f"{variant}: {len(cases)} checked scenarios in {dest}")


def segments(stem, family, packets, temporary):
    trace = stem.with_suffix(".hex")
    packets(trace, temporary)
    if temporary.read_bytes() != stem.with_suffix(".pcap").read_bytes():
        raise ValueError(f"capture differs from packet log at {stem}")
    start = None
    result = []
    for line in trace.read_text().splitlines():
        _, direction, size, data = line.split()
        if direction != "observed":
            continue
        ip = bytes.fromhex(data)
        if len(ip) != int(size) or ip[0] >> 4 != family or ip[9 if family == 4 else 6] != 6:
            raise ValueError(f"unexpected IP packet at {stem}")
        tcp = ip[(ip[0] & 15) * 4 if family == 4 else 40:]
        seq = int.from_bytes(tcp[4:8], "big")
        if tcp[13] & 2:
            start = seq
        payload = tcp[(tcp[12] >> 4) * 4:]
        if payload:
            if start is None:
                raise ValueError(f"missing SYN at {stem}")
            result.append(((seq - start) % (1 << 32), payload, tcp[13]))
    return result


def verify(runtime, roots, rows):
    packets = runpy.run_path(str(runtime / "tests/network/run-packetdrill.py"))["packets"]
    reference = {}
    binaries = set()
    with tempfile.TemporaryDirectory() as tmp:
        for platform, root in zip(PLATFORMS, roots):
            plan = json.loads((root / "plan.json").read_text())
            results = json.loads((root / "results.json").read_text())
            if (plan["platform"] != platform or not plan["strict_packet_matching"]
                    or plan["mode"] != "software" or plan["tolerance_usecs"] != 50000):
                raise ValueError(f"unexpected test configuration for {platform}")
            binaries.add(plan["build"]["binary_sha256"])
            if len(rows) != len(results) or len(rows) != len(plan["cases"]):
                raise ValueError(f"missing or extra cases for {platform}")
            for row, case, result in zip(rows, plan["cases"], results):
                name = row["scenario"]
                expected = row[("native" if platform == "native" else "trames") + "_script_sha256"]
                script = (root / "scripts" / (name + ".pkt")).read_bytes()
                if (case["name"] != name or case["sha256"] != expected or digest(script) != expected
                        or result["case"] != name or result["code"] or result["status"] != "passed"):
                    raise ValueError(f"{platform} {name}: script or result mismatch")
                stem = root / "logs" / result["log_stem"]
                wire = segments(stem, int(name[-1]), packets, Path(tmp) / (name + ".pcap"))
                offsets = "/".join(str(seq) for seq, _, _ in wire)
                sizes = "/".join(str(len(data)) for _, data, _ in wire)
                flags = "/".join({16: "A", 24: "PA"}[bits] for _, _, bits in wire)
                content = [(seq, data) for seq, data, _ in wire]
                if (offsets != row["sequence_offsets"] or sizes != row["payload_sizes"]
                        or flags != row[platform] or reference.setdefault(name, content) != content):
                    raise ValueError(f"{platform} {name}: unexpected segmentation, bytes or flags")
    if len(binaries) != 1:
        raise ValueError("different packetdrill binaries")
    print(f"Verified {len(rows)} single writes across {len(roots)} platforms")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runtime", type=Path, help="trusted Runtime checkout at bc501b0")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("prepare").add_argument("output", type=Path, help="new directory")
    actions.add_parser("verify").add_argument("roots", type=Path, nargs=4,
                                              help="results in native, KVM, Hosted, Guest order")
    args = parser.parse_args()
    with (Path(__file__).parent / "0.5/single-write.csv").open(newline="") as csvfile:
        records = list(csv.DictReader(csvfile))
    if len(records) != 16 or len({row["scenario"] for row in records}) != 16:
        parser.error("expected 16 distinct single-write cases")
    if args.action == "prepare":
        prepare(args.runtime, args.output, records)
    else:
        verify(args.runtime, args.roots, records)
