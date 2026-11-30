"""Write a source-bound portrait DWG after native Save As and independent reopen."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile


MAX_DWG_BYTES = 8 * 1024 * 1024
MAX_GRID_BYTES = 16 * 1024
MAX_REPORT_BYTES = 128 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def local_path(path, allow_absent=False):
    prefix = "\\\\?\\"
    if path.drive.startswith(prefix):
        require(re.fullmatch(r"[A-Za-z]:", path.drive[len(prefix):])
                and all(not part.endswith((".", " ")) for part in path.parts[1:]),
                "Only normalized local drive paths are supported.")
        path = Path(str(path)[len(prefix):])
    require(path.is_absolute() and re.fullmatch(r"[A-Za-z]:", path.drive),
            "An absolute local Windows path is required.")
    require(".." not in path.parts, "Parent traversal is not allowed.")
    for item in (*reversed(path.parents), path):
        try:
            attributes = item.lstat()
        except FileNotFoundError:
            if allow_absent and item == path:
                break
            raise
        require(not stat.S_ISLNK(attributes.st_mode) and not
                (getattr(attributes, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT),
                "Reparse points are outside the portrait writer.")
    return path.resolve()


def read_bounded(path, limit):
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(0 < len(data) <= limit, f"Unexpected size of {path.name}.")
    return data


def hash_bytes(data):
    return hashlib.sha256(data).hexdigest()


def hash_path(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def pinned_path(path, expected_hash):
    path = local_path(Path(path))
    require(isinstance(expected_hash, str) and re.fullmatch(r"[0-9a-fA-F]{64}", expected_hash)
            and path.is_file() and hash_path(path) == expected_hash.lower(),
            f"Pin mismatch: {path.name}.")
    return path


def load_runtime():
    path = pinned_path(os.environ["AI_CAD_DWG_PORTRAIT_RUNTIME"],
                       os.environ["AI_CAD_DWG_PORTRAIT_RUNTIME_SHA256"])
    config = json.loads(read_bounded(path, 16 * 1024))
    require(config["schema"] == 1, "Unexpected portrait writer runtime schema.")
    core = pinned_path(config["core"], config["core_sha256"])
    plugin = pinned_path(config["plugin"], config["plugin_sha256"])
    profile = local_path(Path(config["profile"]))
    require(core.name.lower() == "accoreconsole.exe" and plugin.suffix.lower() == ".dll"
            and profile.is_dir() and profile.parent == path.parent
            and re.fullmatch(r"AICADPORTRAIT_[a-f0-9]{32}", config["profile_key"]),
            "The portrait writer requires an isolated Autodesk 2022 installation profile.")
    return core, plugin, profile, config["profile_key"]


def grid_at(path):
    rows = json.loads(read_bounded(path, MAX_GRID_BYTES))
    require(isinstance(rows, list) and len(rows) == 7
            and all(isinstance(row, list) and len(row) == 5
                    and all(isinstance(cell, str) and len(cell.encode("utf-8")) <= 512 for cell in row)
                    for row in rows), "A literal 7 × 5 grid is required.")
    return rows


def signature_assets(parent):
    root = local_path(parent / "Подписи")
    paths = sorted(root.glob("*.dwg"))
    require(len(paths) == 4, "The portrait package needs four relative signature DWGs.")
    return {path.name: read_bounded(local_path(path), MAX_DWG_BYTES) for path in paths}


def native_run(runtime, directory, source, target, table_handle, payload, mode):
    core, plugin, profile, profile_key = runtime
    # NETLOAD resolves the copied plugin through the dedicated profile. Restore its
    # prior trusted path immediately and leave SECURELOAD enabled.
    script = directory / f"{mode}.scr"
    script.write_text(
        '(progn (setq pc_path (getvar "TRUSTEDPATHS") pc_sec (getvar "SECURELOAD")) '
        '(if (and (= pc_path "") (> pc_sec 0)) (progn '
        '(setvar "TRUSTEDPATHS" (getenv "AI_CAD_PORTRAIT_WORK")) '
        '(vl-cmdf "_.NETLOAD" (getenv "AI_CAD_PORTRAIT_PLUGIN")))) (princ))\n'
        '(progn (setvar "TRUSTEDPATHS" pc_path) '
        '(if (and (= (getvar "TRUSTEDPATHS") pc_path) (= (getvar "SECURELOAD") pc_sec) (> pc_sec 0)) '
        '(princ "\\nAICADPORTRAITTABLE|TRUST_RESTORED\\n")) (princ))\n'
        f"AICADPORTRAITTABLE{mode.upper()}\n",
        encoding="ascii",
    )
    observation = directory / f"{mode}.json"
    input_hash = hash_path(source)
    environment = dict(os.environ, AI_CAD_PORTRAIT_INPUT=str(source),
                       AI_CAD_PORTRAIT_INPUT_SHA256=input_hash,
                       AI_CAD_PORTRAIT_TABLE=table_handle,
                       AI_CAD_PORTRAIT_OUTPUT=str(target),
                       AI_CAD_PORTRAIT_CELLS=str(payload),
                       AI_CAD_PORTRAIT_OBSERVATION=str(observation),
                       AI_CAD_PORTRAIT_WORK=directory.as_posix(),
                       AI_CAD_PORTRAIT_PLUGIN=plugin.as_posix())
    logfile = directory / f"{mode}.log"
    with logfile.open("xb") as stream:
        process = subprocess.Popen([str(core), "/i", str(source), "/s", str(script), "/readonly",
                                    "/isolate", profile_key, str(profile)],
                                   cwd=directory, env=environment, stdout=stream, stderr=subprocess.STDOUT,
                                   creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            code = process.wait(timeout=60)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise
    raw = read_bounded(logfile, MAX_REPORT_BYTES)
    encoding = "utf-16-le" if b"\x00" in raw[:256] else "utf-8"
    lines = raw.decode(encoding, errors="replace").splitlines()
    marks = [line.strip() for line in lines if "AICADPORTRAITTABLE|" in line]
    diagnostics = [line.strip() for line in lines if re.search(r"error|ошибка|неверное", line, re.I)]
    require(code == 0 and "AICADPORTRAITTABLE|TRUST_RESTORED" in marks and observation.is_file(),
            f"Autodesk {mode} failed (exit {code}): {' / '.join(marks + diagnostics)[-500:]}")
    result = json.loads(read_bounded(observation, MAX_REPORT_BYTES))
    require(result["input_sha256"] == input_hash and hash_path(source) == input_hash
            and result["table_handle"] == table_handle and result["space_handle"] == "1491"
            and result["status"] == {"edit": "saved", "read": "read"}[mode],
            f"Autodesk {mode} receipt is not bound to this package.")
    result["pid"] = process.pid
    return result


def write_portrait(args):
    require(os.name == "nt", "The native portrait writer requires Windows.")
    require(args.layout == "1491" and args.table in {"1890", "1894"}, "Unqualified portrait layout or table.")
    source = local_path(args.input)
    output = local_path(args.output, allow_absent=True)
    require(source.suffix.lower() == ".dwg" and output.suffix.lower() == ".dwg" and not output.exists(),
            "Save As requires a new DWG path.")
    require(output.parent == source.parent or
            (output.parent.parent == source.parent and
             re.fullmatch(r"\.ai-cad-table-[0-9]+-[0-9]+", output.parent.name)),
            "The destination must retain the source signature package.")
    source_bytes = read_bounded(source, MAX_DWG_BYTES)
    require(source_bytes.startswith(b"AC1032") and hash_bytes(source_bytes) == args.source_sha256,
            "The input bytes changed or are outside the supported DWG version.")
    cells = grid_at(local_path(args.cells))
    assets = signature_assets(source.parent)
    runtime = load_runtime()
    core, plugin, profile, profile_key = runtime
    scratch_root = profile.parent
    require(scratch_root.drive.casefold() == output.drive.casefold(),
            "The isolated Autodesk runtime and DWG destination must be on the same volume.")
    lock = profile / "portrait-writer.lock"
    try:
        lease = lock.open("xb")
    except FileExistsError as error:
        raise ValueError("An isolated portrait writer is already active or needs recovery.") from error
    try:
        # Keep Autodesk's private working paths short even when Explorer
        # stages the final verified output inside a deeply nested project.
        with tempfile.TemporaryDirectory(prefix="nx-a4-", dir=scratch_root) as temp:
            directory = Path(temp)
            private_signatures = directory / "Подписи"
            private_signatures.mkdir()
            for name, data in assets.items():
                (private_signatures / name).write_bytes(data)
            private_plugin = directory / "PortraitTable.dll"
            shutil.copyfile(plugin, private_plugin)
            require(hash_path(private_plugin) == hash_path(plugin), "Plugin copy changed.")
            runtime = core, private_plugin, profile, profile_key
            private_input = directory / "source.dwg"
            private_output = directory / "verified.dwg"
            private_grid = directory / "grid.json"
            private_input.write_bytes(source_bytes)
            private_grid.write_text(json.dumps(cells, ensure_ascii=False), encoding="utf-8")
            edited = native_run(runtime, directory, private_input, private_output, args.table, private_grid, "edit")
            reopened = native_run(runtime, directory, private_output, private_output, args.table, private_grid, "read")
            differences = [(row, column) for row in range(7) for column in range(5)
                           if edited["before"][row][column] != cells[row][column]]
            require(edited["pid"] != reopened["pid"] and len(differences) == 1
                    and edited["cells"] == reopened["cells"] == cells
                    and edited["geometry"] == reopened["geometry"],
                    "The reopened portrait DWG did not retain its cells or unchanged content.")
            require(hash_path(source) == args.source_sha256 and signature_assets(source.parent) == assets,
                    "The input DWG or signature bundle changed before publication.")
            result = read_bounded(private_output, MAX_DWG_BYTES)
            require(result.startswith(b"AC1032"), "The result is not an AC1032 DWG.")
            os.rename(private_output, output)  # Windows refuses an existing destination.
            return {"status": "verified", "input_sha256": args.source_sha256, "output_sha256": hash_bytes(result),
                    "space_handle": args.layout, "table_handle": args.table, "cells": cells,
                    "changed_cell": differences[0], "edit_pid": edited["pid"], "read_pid": reopened["pid"],
                    "geometry_sha256": hash_bytes(json.dumps(edited["geometry"], ensure_ascii=False).encode("utf-8")),
                    "preserved_geometry_facts": len(edited["geometry"])}
    finally:
        lease.close()
        lock.unlink()


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("input", "output", "cells"):
        parser.add_argument("--" + name, type=Path, required=True)
    for name in ("layout", "table", "source-sha256"):
        parser.add_argument("--" + name, required=True)
    try:
        print(json.dumps(write_portrait(parser.parse_args()), ensure_ascii=False))
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(cli())
