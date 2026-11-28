"""Hash public application source and the exact separately fetched SDK revision.

No local credentials or absolute paths enter the manifest. This is a source
identity helper, not compiler input tracing or engineering certification.
"""
from __future__ import annotations
import argparse, hashlib, json, os, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SDK_REVISION = "2271c0eb350cedd497c84373f17ad2b0b662cb72"
EXCLUDED = {".git", "target", "artifacts", "reports", ".deps", "__pycache__", "verification", "runtime", ".cad-interop"}

def fingerprint():
    sdk = ROOT / ".deps" / "makepad"
    if ROOT.is_symlink() or ROOT.is_junction() or sdk.is_symlink() or sdk.is_junction():
        raise RuntimeError("A physical source checkout and SDK are required")
    revision = subprocess.check_output(["git", "-C", str(sdk), "rev-parse", "HEAD"], text=True).strip()
    if revision != SDK_REVISION:
        raise RuntimeError("SDK differs from the pinned public revision; review compatibility first")
    dirty = subprocess.check_output(["git", "-C", str(sdk), "status", "--porcelain", "--untracked-files=all"], text=True).strip()
    if dirty:
        raise RuntimeError("SDK contains tracked changes; refusing a clean public-source identity")
    rows = []
    for folder, dirs, names in os.walk(ROOT, followlinks=False):
        dirs[:] = [name for name in dirs if name not in EXCLUDED]
        for name in dirs:
            path = Path(folder)/name
            if path.is_symlink() or path.is_junction():
                raise RuntimeError(f"Reparse source directory refused: {path.relative_to(ROOT)}")
        for name in names:
            path = Path(folder)/name
            if path.is_symlink() or path.is_junction():
                raise RuntimeError(f"Reparse source file refused: {path.relative_to(ROOT)}")
            if path.suffix not in {".rs", ".toml", ".ptx", ".py", ".ps1", ".json", ".md", ".txt", ".ttf", ".otf"} and name not in {"Cargo.lock", "LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", ".gitignore"}:
                continue
            raw = path.read_bytes()
            rows.append({"path":path.relative_to(ROOT).as_posix(), "bytes":len(raw), "sha256":hashlib.sha256(raw).hexdigest()})
    rows.sort(key=lambda row: row["path"])
    tree = subprocess.check_output(["git", "-C", str(sdk), "rev-parse", "HEAD^{tree}"], text=True).strip()
    payload = {"schema":"ai-revit-cad-public-source-v3", "scope":"Application Rust/manifests/PTX/Python/PowerShell, JSON fixtures, documentation, admitted TTF/OTF font bytes, license notices and lock; exact clean SDK Git revision/tree. No compiler/registry-cache/OS SDK tracing or binary reproducibility claim.", "makepad_revision":revision, "makepad_tree":tree, "files":rows}
    raw = (json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=False)+"\n").encode("utf-8")
    return hashlib.sha256(raw).hexdigest(), raw

if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, help="optional new local manifest file; not for committing")
    args=parser.parse_args()
    digest, raw=fingerprint()
    if args.manifest:
        with args.manifest.open("xb") as output:
            output.write(raw)
    print(digest)
