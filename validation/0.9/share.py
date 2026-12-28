"""Compare 0.8 and 0.9 defaults on a private TUN. Requires Linux CUBIC."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import platform
import runpy
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def compile_one(work, source, version, code, service):
    root = work / version
    root.mkdir()
    manifest = root / "Cargo.toml"
    core = (source / "crates/trames-tcpip-core").resolve(strict=True)
    (root / "send.rs").write_bytes(code)
    (root / "service.rs").write_bytes(service)
    manifest.write_text(f'''[workspace]
[package]
name = "tcp-share"
version = "0.0.0"
edition = "2024"
publish = false

[[bin]]
name = "tcp-share"
path = "send.rs"

[dependencies]
trames-tcpip-core = {{version = "={version}.0", path = {json.dumps(str(core))}}}
''')
    subprocess.run(["cargo", "build", "--offline", "--release"], cwd=root, check=True,
                   env=dict(os.environ, CARGO_TARGET_DIR=str(root / "target")))
    return root / "target/release/tcp-share"


def experiment(binary, setup, case, sudo_netns):
    ns = ["unshare", "-n" if os.geteuid() == 0 else "-Urn"]
    if sudo_netns and os.geteuid() != 0:
        ns = ["sudo", "-n", "unshare", "-n"]
    args = [*ns, sys.executable, "-IB", HERE / "share.py", "private", setup, binary,
            *map(str, case)]
    return json.loads(subprocess.check_output(args, timeout=180, text=True))


def private():
    if os.stat("/proc/self/ns/net").st_ino == os.stat("/proc/1/ns/net").st_ino:
        raise RuntimeError("disposable network namespace required")
    with open("/dev/net/tun", "r+b", buffering=0) as tun:
        runpy.run_path(sys.argv[2])["setup"](tun, False, False)
        os.set_blocking(tun.fileno(), False)
        os.dup2(tun.fileno(), 0)
        os.execv(sys.argv[3], sys.argv[3:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path, help="workspace extracted from v0.8.0")
    parser.add_argument("output", type=Path)
    parser.add_argument("--current", type=Path, default=HERE.parents[1])
    parser.add_argument("--pairs", type=int, default=4)
    parser.add_argument("--sudo-netns", action="store_true",
                        help="use sudo to create the private network and TUN, then drop privileges")
    parser.add_argument("--opponent", choices=("kernel", "stack", "control"), default="kernel",
                        help="control uses Linux CUBIC for every sender and the selected stack for all receivers")
    parser.add_argument("--profile", choices=("constant", "step", "loss"), default="constant")
    parser.add_argument("--flows", type=int, choices=(2, 4, 8), default=2)
    parser.add_argument("--seconds", type=int, choices=(12, 120), default=12)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("need at least one pair")
    setup = (args.current / "tests/linux-interop.py").resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="tcpip-shared-") as tmp:
        versions = ("0.8", "0.9")
        paths = [args.old, args.current]
        code = (HERE / "share.rs").read_bytes()
        service = (HERE.parents[1] / "crates/trames-tcpip-core/tests/streams/bottleneck/service.rs").read_bytes()
        build = {v: compile_one(Path(tmp), p, v, code, service) for v, p in zip(versions, paths)}
        common = dict(service_sha256=hashlib.sha256(service).hexdigest(), flows=args.flows,
                      kernel=platform.release(), machine=platform.machine(),
                      driver_sha256=hashlib.sha256(code).hexdigest(), setup_sha256=sha(setup),
                      rustc=subprocess.check_output(["rustc", "-V"], text=True).strip())
        if args.opponent == "kernel":
            cases = [("Linux", "Cubic", 2, 480), ("Cubic", "Linux", 2, 480),
                     ("Linux", "Bbr", 1, 500), ("Bbr", "Linux", 1, 500)]
        elif args.opponent == "control":
            cases = [("Linux", "Linux", 2, 480), ("Linux", "Linux", 1, 500)]
        else:
            cases = [("Cubic", "Cubic", 2, 480), ("Cubic", "Bbr", 2, 480),
                     ("Bbr", "Cubic", 1, 500), ("Bbr", "Bbr", 1, 500)]
        count = args.seconds
        with args.output.open("x") as stream:
            for i in range(args.pairs):
                for case in cases[::1-2*(i%2)]:
                    for k, v in enumerate(versions[::1-2*((i+cases.index(case))%2)]):
                        params = (*case, count, args.profile, args.flows)
                        result = experiment(build[v], setup, params, args.sudo_netns)
                        samples = result["samples"]
                        assert len(samples) == count+1
                        rates = [(y-x) / (count*125_000) for x, y in zip(samples[0], samples[-1])]
                        assert len(rates) == args.flows and min(rates) > 0
                        jain = sum(rates)**2 / (len(rates)*sum(x*x for x in rates))
                        row = dict(common, **result, case=case, pair=i+1, position=k+1,
                                   profile=args.profile, seconds=count,
                                   version=v, binary_sha256=sha(build[v]), Mbps=rates, jain=jain)
                        print(json.dumps(row, separators=(",",":")), file=stream, flush=True)
                        print(case, i+1, v, [round(x,3) for x in rates], round(jain,4),
                              result["drops"], "max late", result["max_sample_lag_us"], flush=True)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "private":
        private()
    else:
        main()
