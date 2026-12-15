"""Package one release executable with its platform and architecture in the ZIP name."""

import os
from pathlib import Path
import re
import stat
import tomllib
from zipfile import ZIP_DEFLATED, ZipFile


def main():
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if not re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+", version):
        raise ValueError(f"Unexpected release version: {version}")
    tag = os.environ["WHYZ_TAG"]
    if tag and tag.removeprefix("v") != version:
        raise ValueError(f"Tag {tag} does not match Cargo version {version}")
    platform = os.environ["WHYZ_PLATFORM"]
    names = {"linux-x86_64": "whyz", "windows-x86_64": "whyz.exe", "macos-arm64": "whyz"}
    member = names[platform]
    binary = Path(os.environ["WHYZ_BINARY"])
    if binary.name != member or not binary.is_file() or binary.stat().st_size == 0:
        raise ValueError(f"Missing or invalid release binary: {binary}")
    if platform != "windows-x86_64" and not binary.stat().st_mode & stat.S_IXUSR:
        raise ValueError(f"Binary is not executable: {binary}")

    out = Path("release-files") / f"whyz-{version}-{platform}.zip"
    out.parent.mkdir(exist_ok=True)
    with ZipFile(out, "w", compression=ZIP_DEFLATED, compresslevel=6) as zipped:
        zipped.write(binary, arcname=member)
    with ZipFile(out) as zipped:
        if zipped.namelist() != [member] or zipped.testzip() is not None:
            raise ValueError(f"Invalid release ZIP: {out}")
        if platform != "windows-x86_64" and not (zipped.getinfo(member).external_attr >> 16) & stat.S_IXUSR:
            raise ValueError(f"Lost executable permission: {out}")
    print(out)


if __name__ == "__main__":
    main()
