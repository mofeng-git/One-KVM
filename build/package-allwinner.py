"""Copy the ARM64 runtime libraries from the selected Cargo build into a DEB or Docker image."""
import json
from pathlib import Path
import shutil
import sys

release, destination = map(Path, sys.argv[1:])
with (release / "arm64-build.jsonl").open() as messages:
    for line in messages:
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if (message.get("reason") != "build-script-executed"
                or "dylib=vencoder" not in message.get("linked_libs", [])):
            continue
        out_dir = Path(message["out_dir"])
        # Cross mounts the host Cargo target directory at /target.
        if out_dir.is_relative_to("/target"):
            out_dir = release.parents[1] / out_dir.relative_to("/target")
        shutil.copytree(out_dir / "allwinner", destination, dirs_exist_ok=True)
        break
    else:
        raise SystemExit("Allwinner VE libraries missing from the ARM64 build")
