import json
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile


ASSETS = {
    "keel-linux-aarch64": "linux",
    "keel-linux-x86_64": "linux",
    "keel-macos-arm64": "darwin",
    "keel-macos-x86_64": "darwin",
    "keel-windows-x86_64.exe": "win32",
}


def check_bundle(directory, asset, platform, version):
    entry = "server/keel.exe" if platform == "win32" else "server/keel"
    with ZipFile(directory / (asset.removesuffix(".exe") + ".mcpb")) as bundle:
        assert bundle.namelist() == ["manifest.json", entry]
        assert all(member.date_time == (1980, 1, 1, 0, 0, 0) for member in bundle.infolist())
        assert bundle.read(entry) == (directory / asset).read_bytes()
        executable = bundle.getinfo(entry)
        assert executable.create_system == 3 and executable.external_attr >> 16 == 0o100755
        manifest = json.loads(bundle.read("manifest.json"))
    assert manifest["manifest_version"] == "0.3" and manifest["version"] == version
    assert manifest["name"] == "keel" and manifest["display_name"] == "Keel"
    assert manifest["author"]["name"] and manifest["description"]
    assert manifest["compatibility"]["platforms"] == [platform]
    assert list(manifest["user_config"]) == ["repository"]
    picker = manifest["user_config"]["repository"]
    assert picker["type"] == "directory" and picker["required"] is True
    assert picker["title"] and picker["description"]
    assert "default" not in picker and not picker.get("multiple")
    assert manifest["server"] == {
        "type": "binary",
        "entry_point": entry,
        "mcp_config": {
            "command": "${__dirname}/" + entry,
            "args": ["desktop", "serve", "--repo", "${user_config.repository}"],
        },
    }


def main(native):
    assert ASSETS[native] == sys.platform
    binary = Path("target/release/keel").with_suffix(Path(native).suffix)
    version = json.loads(Path("package.json").read_text(encoding="utf-8"))["version"]
    plan = runpy.run_path(".github/pack-desktop.py")["release_plan"]
    reduced = {name: platform for name, platform in ASSETS.items() if name != "keel-macos-arm64"}
    assert plan("4.11.1") == {"native": list(reduced), "macos": ["x86_64"]}
    assert plan("4.11.2") == {"native": list(ASSETS), "macos": ["arm64", "x86_64"]}
    expected = reduced if version == "4.11.1" else ASSETS
    with tempfile.TemporaryDirectory(dir=binary.parent) as temporary:
        directory = Path(temporary)
        command = [sys.executable, "-I", ".github/pack-desktop.py"]
        assert json.loads(subprocess.check_output([*command, directory, "--plan"])) == plan(version)
        missing = "keel-macos-x86_64"
        for asset in expected:
            if asset != missing:
                (directory / asset).write_bytes(binary.read_bytes() if asset == native else asset.encode())
        result = subprocess.run([*command, directory], capture_output=True)
        assert result.returncode != 0 and b"keel-macos-x86_64" in result.stderr
        assert not list(directory.glob("*.mcpb"))
        (directory / missing).write_bytes(binary.read_bytes() if native == missing else b"fixture")
        subprocess.run([*command, directory, "--tag", f"v{version}"], check=True)
        assert len(list(directory.glob("*.mcpb"))) == len(expected)
        for asset, platform in expected.items():
            check_bundle(directory, asset, platform, version)
        single = directory / "single"
        subprocess.run([*command, single, "--asset", native, "--binary", binary], check=True)
        name = Path(native).with_suffix(".mcpb")
        assert (single / name).read_bytes() == (directory / name).read_bytes()


if __name__ == "__main__":
    main(sys.argv[1])
