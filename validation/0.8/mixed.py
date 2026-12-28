#!/usr/bin/env python3
"""Run one FIFO with two local versions in both orders and two controls."""
import argparse
import csv
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TESTS = ROOT / "crates/trames-tcpip-core/tests"

# Compile the current endpoint fixture twice, against different crate names.
# The FIFO implementation and the driver clock are shared by both streams.
ENDPOINT = """
use super::fifo::{Endpoint, MS};
use CongestionControl::{Bbr, Cubic, Reno};

pub(super) fn make(mode: super::CongestionControl, id: usize, delay: u64, rtt: u64) -> Box<dyn Endpoint> {
    let local = match mode {
        super::Cubic => Cubic,
        super::Bbr => Bbr,
        super::Reno => Reno,
        _ => unreachable!(),
    };
    Box::new(Flow::new(local, id, delay, rtt * MS - delay))
}
"""

MAIN = """
mod fifo;
mod old;
mod new;
use trames_tcpip_core::socket::tcp::CongestionControl::{self, Bbr, Cubic, Reno};

fn main() {
    let windows = if std::env::args().any(|arg| arg == "--sustained") { 10 } else { 1 };
    let reno = std::env::args().any(|arg| arg == "--reno");
    let unequal = std::env::args().any(|arg| arg == "--unequal-rtt");
    let pairs = [[Reno, Reno], [Reno, Cubic], [Cubic, Reno], [Reno, Bbr], [Bbr, Reno]];
    let pairs: &[_] = if reno { &pairs } else { &new::PAIRS };
    for versions in [[OLD, NEW], [NEW, OLD], [NEW, NEW], [OLD, OLD]] {
        if (reno || unequal) && versions[0] != versions[1] { continue; }
        println!("versions={},{}", versions[0], versions[1]);
        for &[mbps, rtt, depth, tick, stagger, first, second] in PATHS {
            if first != second {
                println!("rtt_ms={first},{second}");
            }
            for &modes in pairs {
                let case = fifo::Case { modes, mbps, rtt, depth, tick, stagger, windows };
                let mut flows = [0, 1].map(|id| {
                    let make = if versions[id] == OLD { old::make } else { new::make };
                    make(modes[id], id, case.delay(), [first, second][id])
                });
                let [a, b] = &mut flows;
                case.run_profile([a.as_mut(), b.as_mut()], PROFILE, |_, _| {}, |_,_,_,_| {});
            }
        }
    }
}
"""


def paths(all_paths, sustained, unequal):
    if all_paths and not sustained:
        # Run every path, clock and start offset from the short tests.
        with Path(__file__).with_name("flows.csv").open(newline="") as f:
            keys = ("capacity_Mbps", "rtt_ms", "queue_bdp", "tick_us", "stagger_ms")
            rows = sorted({tuple(int(row[k]) for k in keys) for row in csv.DictReader(f)})
        if len(rows) != 48:
            raise ValueError("expected 48 distinct paths including start offsets")
    else:
        rows = [(48, 80, d, 1, s) for d in (1, 2) for s in (0, 480, 500, 1800)]
    # Hold both the forward propagation delay and the byte budget fixed.
    # Vary only the delay of each independent return path, in both orders.
    if unequal:
        paths = [(*p, a, b) for a, b in [(60, 100), (100, 60), (80, 160), (160, 80)] for p in rows]
    else:
        paths = [(*p, p[1], p[1]) for p in rows]
    return "const PATHS: &[[u64; 7]] = &" + json.dumps(paths) + ";\n"


def version(repo):
    meta = subprocess.check_output(["cargo", "metadata", "--offline", "--locked",
                                    "--format-version", "1", "--no-deps"], cwd=repo)
    versions = {p["version"] for p in json.loads(meta)["packages"]}
    value, = versions
    return json.dumps(value.removesuffix(".0"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path, help="previous workspace")
    parser.add_argument("--current", type=Path, default=ROOT, help="second workspace, default this checkout")
    parser.add_argument("--defaults", action="store_true", help="leave each version's pacing policy unchanged")
    parser.add_argument("--profile", choices=("constant", "step", "loss"), default="constant")
    parser.add_argument("--sustained", action="store_true", help="measure ten 12-second intervals")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--all-paths", action="store_true", help="extend the short comparison to all 48 paths")
    selection.add_argument("--reno", action="store_true", help="compare Reno pairs within each version")
    selection.add_argument("--unequal-rtt", action="store_true", help="compare unequal RTTs within each version")
    args = parser.parse_args()
    streams = (TESTS / "streams.rs").read_text()
    side = streams[:streams.index("fn segment(")]
    fixture = (TESTS / "streams/bottleneck.rs").read_text()
    flow = fixture[fixture.index("const LIMIT:"):fixture.index("fn compete(")]
    if not args.defaults:
        # Preserve the original opt-in comparison from the 0.8 report.
        setter = "sender.socket().set_congestion_control(mode);"
        assert flow.count(setter) == 1
        flow = flow.replace(setter, setter + "\n        sender.socket().set_pacing(true);")
    old, new = version(args.previous), version(args.current)
    if old == new:
        parser.error("need two distinct workspace versions")
    program = f"const OLD: &str = {old}; const NEW: &str = {new};\n"
    program += f"const PROFILE: fifo::Profile = fifo::Profile::{args.profile.title()};\n"
    program += paths(args.reno or args.all_paths, args.sustained, args.unequal_rtt) + MAIN
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        cargo = '[package]\nname="contend"\nversion="0.0.0"\nedition="2024"\n[workspace]\n[dependencies]\n'
        for alias, repo in [("previous", args.previous), ("trames-tcpip-core", args.current)]:
            path = json.dumps(str(repo.resolve() / "crates/trames-tcpip-core"))
            cargo += f'{alias}={{package="trames-tcpip-core",path={path}}}\n'
        (root / "Cargo.toml").write_text(cargo)
        src = root / "src"
        src.mkdir()
        for name in ("fifo.rs", "service.rs"):
            (src / name).write_bytes((TESTS / "streams/bottleneck" / name).read_bytes())
        endpoint = side + ENDPOINT + flow.replace("const PAIRS:", "pub(super) const PAIRS:")
        (src / "old.rs").write_text("use previous as trames_tcpip_core;\n" + endpoint)
        (src / "new.rs").write_text(endpoint)
        (src / "main.rs").write_text("#![allow(dead_code, unused_imports)]\n" + program)
        command = ["cargo", "run", "--offline", "--release"]
        command.append("--")
        if args.sustained:
            command.append("--sustained")
        if args.reno:
            command.append("--reno")
        if args.unequal_rtt:
            command.append("--unequal-rtt")
        subprocess.run(command, cwd=root, check=True)


if __name__ == "__main__":
    main()
