"""Compare registry inputs to the public base without re-labelling its review."""
from __future__ import annotations
import argparse
import hashlib
import json
import subprocess
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASE = "75972126b4a52de1b41141bdc9082d89512b7040"

def registry(raw: bytes) -> dict:
    return {(p["name"], p["version"], p.get("source")): p for p in tomllib.loads(raw.decode())["package"] if p.get("source", "").startswith("registry+")}

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="new report path; existing reports are never overwritten")
    args = parser.parse_args()
    old = subprocess.check_output(["git", "-C", str(ROOT), "show", f"{BASE}:Cargo.lock"])
    current = (ROOT/"Cargo.lock").read_bytes()
    same = registry(old) == registry(current)
    if not same:
        raise RuntimeError("Registry input changed; a new license/dependency review is required")
    result = {"schema":"cad-dwg-sheets-dependency-delta-v1", "base_commit": BASE,
              "base_lock_sha256":hashlib.sha256(old).hexdigest(), "current_lock_sha256":hashlib.sha256(current).hexdigest(),
              "registry_package_count":len(registry(current)), "registry_package_records_identical":same,
              "added_owned_mit_crates":["drawing_sheets", "cad_interop"],
              "scope":"Supplement to the historical registry inventory; no new registry package input, no ODA binary/SDK/font redistribution or binary-license clearance."}
    output=args.output or ROOT/"licenses"/"cad-dwg-sheets-dependency-delta.json"
    with output.open("x", encoding="utf-8", newline="\n") as stream:
        json.dump(result, stream, indent=2); stream.write("\n")
    print(json.dumps(result, indent=2))
