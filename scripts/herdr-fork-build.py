#!/usr/bin/env python3
"""Build the pinned keitora-herdr fork into a sidecar folder for the GPUI app's bundle.

    python scripts/herdr-fork-build.py [--fork <keitora-herdr checkout or URL>] [--out <dir>]
        [--jobs 4] [--zig <zig of the pinned version>]

--fork defaults to the pin's `repo` (the fork's clone URL; one value to change when it moves).

It runs on Windows (x64) and macOS (Apple silicon). Everything is pinned in
scripts/herdr-fork.json: the fork commit (and the build id and version derived from it), Zig
0.16.0 per host (archive URL + sha256) and, for Windows, the ConPTY runtime (NuGet package +
per-file sha256). The script:

1. fetches the fork's pinned commit into <out>/work/src (the given checkout is only read);
2. uses the given pinned Zig, or downloads and verifies this host's into <out>/work/zig;
3. builds `cargo build --release --locked` with HERDR_BUILD_CHANNEL/HERDR_BUILD_ID set and every
   other HERDR_*/KEITORA_PERF_* variable removed (on macOS for 12.0, as the app);
4. writes the sidecar in install layout:
     <out>/sidecar/herdr/keitora-herdr.exe            (macOS: keitora-herdr, and no conpty/)
     <out>/sidecar/herdr/conpty/{conpty.dll, x64/OpenConsole.exe, arm64/OpenConsole.exe, herdr-conpty.json}
     <out>/sidecar/licenses/keitora-herdr/{LICENSE, NOTICE, THIRD-PARTY.md, third-party/...}
     <out>/sidecar/build-info.json
5. checks `keitora-herdr --version` prints the pinned version (no server is started).

The default <out> is <repo>/target/keitora-herdr/<build id>. Nothing is written anywhere else,
and an output folder inside a herdr or Keitora home is refused.
"""

from __future__ import annotations

import argparse
import functools
import hashlib
import io
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PIN = REPO / "scripts" / "herdr-fork.json"
EXE = "keitora-herdr.exe" if os.name == "nt" else "keitora-herdr"
# The hosts the fork is built on, and each one's target (its third-party licenses are listed
# for that target). macOS builds for 12.0, the version GPUI's Metal library needs.
TRIPLES = {"windows-x86_64": "x86_64-pc-windows-msvc", "macos-aarch64": "aarch64-apple-darwin"}
MACOS_DEPLOYMENT_TARGET = "12.0"


@functools.cache
def host() -> str:
    """This machine as the pin names hosts."""
    if os.name == "nt":
        return "windows-x86_64"
    if sys.platform == "darwin" and platform.machine() == "arm64":
        return "macos-aarch64"
    fail(f"no pinned Zig and no bundled build for {sys.platform} {platform.machine()}")
LICENSE_GLOBS = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "UNLICENSE*")


def step(msg: str) -> None:
    print(f"==> {msg}", flush=True)


def fail(msg: str) -> "NoReturn":  # type: ignore[name-defined]
    raise SystemExit(f"herdr-fork-build: {msg}")


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_pin(path: Path = PIN) -> dict:
    pin = json.loads(path.read_text(encoding="utf-8"))
    commit = pin["commit"]
    if len(commit) != 40 or any(c not in "0123456789abcdef" for c in commit):
        fail(f"pin: commit must be 40 lowercase hex characters, got {commit!r}")
    if pin["build_id"] != commit[:12]:
        fail("pin: build_id must be the commit's first 12 characters")
    want = f"{pin['base_version']}-{pin['build_channel']}.{pin['build_id']}"
    if pin["version"] != want:
        fail(f"pin: version must be {want!r}")
    return pin


def refuse_live_home(out: Path) -> None:
    """The output must never sit in a herdr or Keitora home, or the proof-of-concept build area."""
    home = Path.home()
    forbidden = [home / ".herdr", home / ".keitora"]
    for var in ("KEITORA_HOME",):
        if os.environ.get(var):
            forbidden.append(Path(os.environ[var]))
    for var, sub in (("APPDATA", "keitora"), ("LOCALAPPDATA", "keitora-gpui-poc")):
        if os.environ.get(var):
            forbidden.append(Path(os.environ[var]) / sub)
    resolved = out.resolve()
    for f in forbidden:
        try:
            resolved.relative_to(f.resolve())
        except ValueError:
            continue
        fail(f"refusing to write into {f}")


def clean_env(pin: dict, zig_dir: Path, work: Path) -> dict:
    env = {
        k: v
        for k, v in os.environ.items()
        if not (k.upper().startswith("HERDR_") or k.upper().startswith("KEITORA_PERF_"))
    }
    env["HERDR_BUILD_CHANNEL"] = pin["build_channel"]
    env["HERDR_BUILD_ID"] = pin["build_id"]
    env["CARGO_TARGET_DIR"] = str(work / "target")
    env["ZIG_GLOBAL_CACHE_DIR"] = str(work / "zig-cache")
    env["PATH"] = str(zig_dir) + os.pathsep + env.get("PATH", "")
    # libghostty-vt's build script looks for `zig` on PATH, or takes ZIG.
    env["ZIG"] = str(zig_dir / ("zig.exe" if os.name == "nt" else "zig"))
    if host() == "macos-aarch64":
        env["MACOSX_DEPLOYMENT_TARGET"] = MACOS_DEPLOYMENT_TARGET
    return env


def fetch(url: str, want_sha: str) -> bytes:
    step(f"download {url}")
    with urllib.request.urlopen(url, timeout=120) as r:  # noqa: S310 (pinned https URL)
        data = r.read()
    got = sha256(data)
    if got != want_sha.lower():
        fail(f"{url}: sha256 {got}, want {want_sha}")
    return data


def get_zig(pin: dict, given: str | None, work: Path) -> Path:
    zig = {"version": pin["zig"]["version"], **pin["zig"]["hosts"][host()]}
    if given:
        exe = Path(given)
        version = subprocess.run([str(exe), "version"], capture_output=True, text=True).stdout.strip()
        if version != zig["version"]:
            fail(f"--zig is {version!r}, want {zig['version']!r}")
        return exe.parent
    root = work / "zig"
    exe = root / zig["dir"] / ("zig.exe" if os.name == "nt" else "zig")
    if not exe.exists():
        data = fetch(zig["url"], zig["sha256"])
        if zig["url"].endswith(".zip"):
            zipfile.ZipFile(io.BytesIO(data)).extractall(root)
        else:
            with tarfile.open(fileobj=io.BytesIO(data), mode="r:xz") as tar:
                # The "data" filter (no links out, no devices) where this Python has it.
                if hasattr(tarfile, "data_filter"):
                    tar.extractall(root, filter="data")
                else:
                    tar.extractall(root)  # noqa: S202 (a pinned, hash-checked archive)
    return exe.parent


NOT_HOSTED = (
    "the keitora-herdr fork is not hosted: set `repo` in scripts/herdr-fork.json to its clone "
    "URL (a public repository), or pass --fork <a checkout holding the pinned commit>"
)


def fork_source(given: str | None, pin: dict) -> str:
    """Where the fork is cloned from: --fork, else the pin's `repo`."""
    source = (given or pin.get("repo") or "").strip()
    if not source:
        fail(NOT_HOSTED)
    return source


def checkout(fork: str, commit: str, src: Path) -> None:
    if not src.exists():
        step(f"fetch {commit} from {fork} -> {src}")
        subprocess.run(["git", "init", "--quiet", str(src)], check=True)
    # Only the pinned commit, never the history (a reused work folder fetches it too).
    fetched = subprocess.run(["git", "-C", str(src), "fetch", "--quiet", "--depth", "1", fork, commit])
    if fetched.returncode != 0:
        fail(
            f"could not fetch {commit} from {fork}: is it reachable without a token, "
            "and is the pin's commit pushed there?"
        )
    subprocess.run(["git", "-C", str(src), "checkout", "--quiet", "--detach", commit], check=True)
    head = subprocess.run(
        ["git", "-C", str(src), "rev-parse", "HEAD"], capture_output=True, text=True, check=True
    ).stdout.strip()
    if head != commit:
        fail(f"checked out {head}, want {commit}")


def stage_conpty(pin: dict, src: Path, herdr_dir: Path) -> None:
    meta = json.loads((src / pin["conpty"]["metadata"]).read_text(encoding="utf-8"))
    package = meta["package"]
    if package["sha256"] != pin["conpty"]["package_sha256"]:
        fail("the fork's ConPTY metadata no longer matches the pin")
    bundle = meta["bundles"]["x86_64"]
    nupkg = zipfile.ZipFile(io.BytesIO(fetch(package["url"], package["sha256"])))
    for item in bundle["files"]:
        data = nupkg.read(item["source"])
        if sha256(data) != item["sha256"]:
            fail(f"{item['source']}: hash mismatch")
        dest = herdr_dir / item["destination"]
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
    (herdr_dir / "conpty" / "herdr-conpty.json").write_bytes(marker(meta, "x86_64"))


def marker(meta: dict, architecture: str) -> bytes:
    """The fork packager's marker, byte for byte (`package_windows_conpty.py`'s `marker_data`)."""
    bundle = meta["bundles"][architecture]
    data = {
        "schema_version": 1,
        "package": meta["package"]["id"],
        "version": meta["package"]["version"],
        "architecture": architecture,
        "files": {item["destination"]: item["sha256"] for item in bundle["files"]},
    }
    return (json.dumps(data, indent=2, sort_keys=True) + "\n").encode()


def normal_dependencies(metadata: dict) -> list[dict]:
    """The packages the root links (normal dependencies, transitively), sorted by name."""
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    root = metadata["resolve"]["root"]
    seen: set[str] = set()
    todo = [root]
    while todo:
        node = nodes[todo.pop()]
        for dep in node.get("deps", []):
            if any(k.get("kind") is None for k in dep.get("dep_kinds", [])) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    packages = {p["id"]: p for p in metadata["packages"]}
    return sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def write_licenses(pin: dict, src: Path, env: dict, out: Path) -> None:
    lic = out / "licenses" / "keitora-herdr"
    third = lic / "third-party"
    third.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src / "LICENSE", lic / "LICENSE")
    shutil.copy2(src / "NOTICE", lic / "NOTICE")
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TRIPLES[host()]],
            cwd=src, env=env, capture_output=True, text=True, check=True,
        ).stdout
    )
    lines = ["# Third-party software in keitora-herdr", ""]
    for pkg in normal_dependencies(meta):
        folder = Path(pkg["manifest_path"]).parent
        files = sorted({p for g in LICENSE_GLOBS for p in folder.glob(g) if p.is_file()})
        name = f"{pkg['name']}-{pkg['version']}"
        lines.append(f"- {pkg['name']} {pkg['version']}: {pkg.get('license') or 'see files'}")
        if files:
            (third / name).mkdir(exist_ok=True)
            for f in files:
                shutil.copy2(f, third / name / f.name)
    for extra in pin["extra_notices"]:
        if host() not in extra.get("hosts", [host()]):
            continue
        name = extra["name"]
        lines.append(f"- {name}: {extra['license']}")
        (third / name).mkdir(exist_ok=True)
        for rel in extra["files"]:
            shutil.copy2(src / rel, third / name / Path(rel).name)
    (lic / "THIRD-PARTY.md").write_text("\n".join(lines) + "\n", encoding="utf-8")


def check_version(exe: Path, want: str) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith("HERDR_")}
        env.update({"XDG_CONFIG_HOME": tmp, "XDG_STATE_HOME": tmp})
        printed = subprocess.run([str(exe), "--version"], env=env, capture_output=True, text=True, timeout=30)
    if want not in printed.stdout:
        fail(f"{exe} --version printed {printed.stdout.strip()!r}, want {want!r}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--fork", help="a keitora-herdr checkout or URL (default: the pin's repo)")
    ap.add_argument("--out", help="output folder (default <repo>/target/keitora-herdr/<build id>)")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--zig", help="an existing zig executable of the pinned version")
    args = ap.parse_args()

    pin = load_pin()
    out = Path(args.out) if args.out else REPO / "target" / "keitora-herdr" / pin["build_id"]
    refuse_live_home(out)
    work, sidecar = out / "work", out / "sidecar"
    work.mkdir(parents=True, exist_ok=True)

    src = work / "src"
    checkout(fork_source(args.fork, pin), pin["commit"], src)
    env = clean_env(pin, get_zig(pin, args.zig, work), work)
    step(f"cargo build --release ({pin['version']})")
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "-j", str(args.jobs)], cwd=src, env=env, check=True
    )

    if sidecar.exists():
        shutil.rmtree(sidecar)
    herdr_dir = sidecar / "herdr"
    herdr_dir.mkdir(parents=True)
    exe = herdr_dir / EXE
    shutil.copy2(work / "target" / "release" / EXE, exe)
    if os.name == "nt":
        stage_conpty(pin, src, herdr_dir)
    check_version(exe, pin["version"])
    write_licenses(pin, src, env, sidecar)

    files = {
        p.relative_to(sidecar).as_posix(): sha256_file(p) for p in sorted(herdr_dir.rglob("*")) if p.is_file()
    }
    info = {
        "version": pin["version"],
        "build_id": pin["build_id"],
        "commit": pin["commit"],
        "protocol": pin["protocol"],
        "zig": pin["zig"]["version"],
        "files": files,
    }
    (sidecar / "build-info.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
    step(f"sidecar ready: {sidecar}")


if __name__ == "__main__":
    main()
