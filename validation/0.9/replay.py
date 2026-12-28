"""Trace the packet schedule of one default-policy loss trial with a 1 ms clock."""
import argparse
import csv
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
DRIVER = Path("crates/trames-tcpip-core/tests/streams/impairment.rs")
DROP = "                if self.random() % 100 < 5 {"
TRACE = """
                let dropped = self.random() % 100 < 5;
                let ip = IpPacket::parse(&frame).unwrap();
                let t = Tcp::parse(ip.payload).unwrap();
                println!("FRAME {} {} {} {} {} {} {}", now, reverse as u8,
                         t.seq, t.ack, t.payload.len(), t.flags, dropped as u8);
                if dropped {"""


def replay(source, seed):
    # Use the same driver for both endpoints. Keep the drop draw in place
    # and leave the byte checks, timers and every other random draw intact.
    driver = (ROOT / DRIVER).read_text()
    if driver.count(DROP) != 1:
        raise ValueError("the event loop has changed")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(source / name, work / name)
        shutil.copytree(source / "crates", work / "crates", ignore=shutil.ignore_patterns("target"))
        (work / DRIVER).write_text(driver.replace(DROP, TRACE))
        text = subprocess.check_output([
            "cargo", "test", "--release", "--locked", "--all-features", "--test", "streams",
            "impairment::extended_recovery_sweep_automatic", "--", "--exact", "--ignored",
            "--nocapture",
        ], cwd=work, text=True, env=dict(os.environ, TRAMES_TCP_SEED=str(seed), TRAMES_TCP_SWEEP="1"))
    if "test result: ok. 1 passed" not in text:
        raise ValueError("missing trial")
    for line in text.splitlines():
        if line.startswith("FRAME "):
            yield list(map(int, line.split()[1:]))
        elif line.startswith("sack="):
            print(line, file=sys.stderr)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path, help="workspace extracted from v0.8.0")
    parser.add_argument("--seed", type=int, default=314082)
    args = parser.parse_args()
    if not 0 <= args.seed < 2**64 - 1:
        parser.error("seed must allow a one-element u64 range")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow("version seed time_ms reverse seq ack payload_bytes flags dropped".split())
    for label, tree in [("0.8", args.previous), ("0.9", ROOT)]:
        for packet in replay(tree, args.seed):
            writer.writerow([label, args.seed, *packet])
