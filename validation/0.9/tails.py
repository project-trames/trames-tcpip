"""Identify outliers in the two default-policy SACK sweeps."""
import argparse
import csv
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CORE = Path("crates/trames-tcpip-core")
DRIVER = CORE / "tests/streams/impairment.rs"

# Keep trial() and the packet clock verbatim. Replace only the collector
# in a temporary copy so a million seed IDs do not appear in the test log.
COLLECT = """
    use std::io::Write;
    assert!(automatic);
    let file = std::fs::File::create(format!("tail-{tick_us}.csv")).unwrap();
    let mut writer = std::io::BufWriter::new(file);
    for seed in 0..1_000_000 {
        if seed & 2 != 0 {
            let (ticks, retries) = trial(seed, 128 * 1024 + 17, tick_us, true);
            writeln!(writer, "{seed},{},{retries}", ticks * tick_us).unwrap();
        }
    }
    writer.flush().unwrap();
}
"""


def run(source, dst):
    for name in ("Cargo.toml", "Cargo.lock"):
        shutil.copyfile(source / name, dst / name)
    shutil.copytree(source / "crates", dst / "crates", ignore=shutil.ignore_patterns("target"))
    text = (ROOT / DRIVER).read_text()
    signature = "fn sweep(tick_us: u64, automatic: bool) {"
    (dst / DRIVER).write_text(text[:text.index(signature) + len(signature)] + COLLECT)
    subprocess.run(["cargo", "test", "--locked", "--release", "--all-features",
                    "--test", "streams", "extended_recovery_sweep_automatic",
                    "--", "--ignored", "--test-threads=2"],
                   cwd=dst, stdout=sys.stderr, check=True)


def summarize(directory, version, tick, reference):
    with (directory / f"tail-{tick}.csv").open() as source:
        rows = [tuple(map(int, row)) for row in csv.reader(source)]
    if len(rows) != 500_000 or any(seed != 4 * (i // 2) + 2 + i % 2
                                  for i, (seed, _, _) in enumerate(rows)):
        raise ValueError("incomplete seed list")
    groups = {"all": [], "cubic": [], "reno": [], "bbr": []}
    for seed, elapsed, retries in rows:
        kind = "bbr" if seed & 256 else "reno" if seed & 64 else "cubic"
        groups[kind].append((elapsed, seed, retries))
        groups["all"].append((elapsed, seed, retries))
    for kind, group in groups.items():
        group.sort()
        n = len(group)
        quantiles = [group[(n * q - 1) // 10_000][0] for q in (5000, 9500, 9900, 9990, 9999)]
        worst, seed, _ = group[-1]
        total = sum(r for _, _, r in group)
        if kind == "all":
            fields = ["p50_us", "p95_us", "p99_us", "max_us", "retransmitted_segments"]
            if quantiles[:3] + [worst, total] != [int(reference[k]) for k in fields]:
                raise ValueError("distribution differs from recovery.csv")
        counts = [sum(t > s * 1_000_000 for t, _, _ in group) for s in (1, 2, 3, 5, 10)]
        yield [version, tick, kind, n, *quantiles, worst, seed, total, *counts]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path, help="workspace extracted from v0.8.0")
    args = parser.parse_args()
    with (HERE / "recovery.csv").open() as f:
        reference = {(r["version"], int(r["tick_us"])): r for r in csv.DictReader(f)
                     if r["pacing"] == "default" and r["sack"] == "1"}
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("version tick_us algorithm samples p50_us p95_us p99_us p999_us p9999_us "
                    "max_us max_seed retransmitted over1s over2s over3s over5s over10s".split())
    for version, source in [("0.8", args.previous), ("0.9", ROOT)]:
        with tempfile.TemporaryDirectory() as tmp:
            run(source, Path(tmp))
            for tick in (1000, 1):
                writer.writerows(summarize(Path(tmp) / CORE, version, tick, reference[version, tick]))


if __name__ == "__main__":
    main()
