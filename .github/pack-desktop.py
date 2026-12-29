import argparse
import json
import re
import stat
import tempfile
import tomllib
from pathlib import Path
from zipfile import ZipFile, ZipInfo


ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "keel-linux-aarch64": "linux",
    "keel-linux-x86_64": "linux",
    "keel-macos-arm64": "darwin",
    "keel-macos-x86_64": "darwin",
    "keel-windows-x86_64.exe": "win32",
}


def project_version(tag):
    version = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))["version"]
    cargo = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    if version != cargo["version"] or (tag is not None and tag != f"v{version}"):
        raise SystemExit(f"Version mismatch: tag={tag}, Cargo={cargo['version']}, npm={version}")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", version):
        raise SystemExit(f"Invalid release version: {version}")
    return version


def release_plan(version):
    assets = list(PLATFORMS)
    if version == "4.11.1":
        assets.remove("keel-macos-arm64")
    return {
        "native": assets,
        "macos": [asset.removeprefix("keel-macos-") for asset in assets if asset.startswith("keel-macos-")],
    }


def manifest(version, platform, entry):
    return {
        "manifest_version": "0.3",
        "name": "keel",
        "display_name": "Keel",
        "version": version,
        "description": "Search code, read project memory, manage tasks and run checks in one repository.",
        "author": {"name": "pdxxxx"},
        "compatibility": {"platforms": [platform]},
        "tools_generated": True,
        "user_config": {
            "repository": {
                "type": "directory",
                "title": "Repository",
                "description": "Select the root directory of an existing Git repository or Keel project.",
                "required": True,
            }
        },
        "server": {
            "type": "binary",
            "entry_point": entry,
            "mcp_config": {
                "command": "${__dirname}/" + entry,
                "args": ["desktop", "serve", "--repo", "${user_config.repository}"],
            },
        },
    }


def member(name, mode):
    info = ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    info.create_system = 3
    info.external_attr = (stat.S_IFREG | mode) << 16
    return info


def pack(destination, binary, platform, version):
    entry = "server/keel.exe" if platform == "win32" else "server/keel"
    metadata = manifest(version, platform, entry)
    payload = binary.read_bytes()
    with ZipFile(destination, "x") as bundle:
        bundle.writestr(member("manifest.json", 0o644), json.dumps(metadata, indent=2) + "\n")
        bundle.writestr(member(entry, 0o755), payload)
    with ZipFile(destination) as bundle:
        if bundle.namelist() != ["manifest.json", entry]:
            raise SystemExit(f"Invalid bundle layout: {destination}")
        if json.loads(bundle.read("manifest.json")) != metadata:
            raise SystemExit(f"Invalid bundle manifest: {destination}")
        mode = bundle.getinfo(entry).external_attr >> 16
        if mode != (stat.S_IFREG | 0o755) or bundle.read(entry) != payload:
            raise SystemExit(f"Invalid bundled executable: {destination}")


def main():
    parser = argparse.ArgumentParser(
        description="Pack all native assets for this Keel release, or one --asset.",
        epilog="Example: python .github/pack-desktop.py release-assets "
        "--asset keel-windows-x86_64.exe --binary target/release/keel.exe",
    )
    parser.add_argument("directory", type=Path, help="Native asset directory and destination for .mcpb files")
    parser.add_argument("--tag", help="Require this release tag to match Cargo and npm")
    parser.add_argument("--plan", action="store_true", help="Print the release targets as JSON without packing")
    parser.add_argument("--asset", choices=PLATFORMS, help="Package only this release asset")
    parser.add_argument("--binary", type=Path, help="Use a local build instead of DIRECTORY/ASSET")
    args = parser.parse_args()
    if args.binary and not args.asset:
        parser.error("--binary requires --asset")
    if args.directory.is_symlink():
        parser.error(f"Refusing a symlink as the asset directory: {args.directory}")
    version = project_version(args.tag)
    plan = release_plan(version)
    if args.plan:
        if args.asset:
            parser.error("--plan cannot be combined with --asset")
        print(json.dumps(plan, separators=(",", ":")))
        return
    assets = [args.asset] if args.asset else plan["native"]
    sources = {asset: args.binary or args.directory / asset for asset in assets}
    for binary in sources.values():
        if binary.is_symlink() or not binary.is_file() or not binary.stat().st_size:
            parser.error(f"Expected a nonempty native executable: {binary}")

    args.directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.directory) as staging:
        outputs = []
        for asset, binary in sources.items():
            output = args.directory / Path(asset).with_suffix(".mcpb")
            if output.is_symlink() or (output.exists() and output.samefile(binary)):
                parser.error(f"Unsafe output path: {output}")
            pack(Path(staging) / output.name, binary, PLATFORMS[asset], version)
            outputs.append(output)
        for output in outputs:
            (Path(staging) / output.name).replace(output)
            print(output)


if __name__ == "__main__":
    main()
