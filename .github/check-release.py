"""Check the two packages before a workspace release, from the repository root."""

import json
import os
from pathlib import Path
import subprocess

metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
))
packages = {p["name"]: p for p in metadata["packages"]}
wire, core = "trames-tcpip-wire", "trames-tcpip-core"
if packages.keys() != {wire, core}:
    raise SystemExit(f"Unexpected workspace packages: {sorted(packages)}")

version = packages[wire]["version"]
requirements = [d["req"] for d in packages[core]["dependencies"] if d["name"] == wire]
if packages[core]["version"] != version or requirements != [f"={version}"]:
    raise SystemExit(f"Both packages and the exact wire dependency must match {version}")
if os.environ.get("GITHUB_REF_TYPE") == "tag":
    tag = os.environ["GITHUB_REF_NAME"]
    if tag != f"v{version}":
        raise SystemExit(f"Expected tag v{version}, got {tag}")

for package in packages.values():
    directory = Path(package["manifest_path"]).parent
    for license_file in ("LICENSE-APACHE", "LICENSE-MIT"):
        if (directory / license_file).read_bytes() != Path(license_file).read_bytes():
            raise SystemExit(f"Update {directory / license_file} from the repository root")
print(f"Verified {wire} and {core} v{version}")
