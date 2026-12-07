#!/usr/bin/env python3
"""准备仅包含可执行运行时（零模型文件）的离线翻译 worker 资源目录。"""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BUNDLE = ROOT / "target/packager/slint-translate"


def host_platform():
    machine = platform.machine().lower()
    if sys.platform == "darwin":
        return {"arm64": "macos-aarch64", "x86_64": "macos-x64"}[machine]
    if machine in ("x86_64", "amd64"):
        return {"linux": "linux-x64", "win32": "windows-x64"}[sys.platform]
    raise ValueError(f"Unsupported translate package architecture: {sys.platform}/{machine}")


def worker_name(system):
    return "clippy-translate-worker.exe" if system == "windows-x64" else "clippy-translate-worker"


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_macos_binary(path, arch, maximum):
    lipo = subprocess.run(["lipo", "-archs", str(path)], check=True, capture_output=True, text=True)
    if lipo.stdout.split() != [arch]:
        raise ValueError(f"Wrong macOS translate worker architecture: {path}")
    otool = subprocess.run(["otool", "-l", str(path)], check=True, capture_output=True, text=True)
    minimums = re.findall(r"(?m)^\s*minos\s+(\d+\.\d+(?:\.\d+)?)\s*$", otool.stdout)
    if len(minimums) != 1 or tuple(map(int, minimums[0].split(".")[:2])) > maximum:
        raise ValueError(f"{path} exceeds macOS {maximum[0]}.{maximum[1]}: {minimums}")


def smoke_test(bundle, executable):
    binary = bundle / executable
    if not binary.is_file():
        raise ValueError(f"Translate worker executable is missing: {binary}")
    for child in bundle.rglob("*"):
        if child.suffix in (".argosmodel", ".onnx") or child.name == "model.bin":
            raise ValueError(f"Translate resource bundle must not contain model files: {child}")
    with tempfile.TemporaryDirectory() as empty_models:
        payload = (
            '{"type":"translate","id":1,"source":"en","target":"zh","text":"Hello"}\n'
            '{"type":"shutdown"}\n'
        )
        process = subprocess.run(
            [str(binary), "--models-dir", empty_models, "--idle-timeout-secs", "5"],
            input=payload,
            capture_output=True,
            text=True,
            timeout=30,
            check=True,
        )
    line = process.stdout.strip().splitlines()[0] if process.stdout.strip() else ""
    reply = json.loads(line)
    if reply.get("id") != 1 or reply.get("ok") is not False or reply.get("code") != "model_not_installed":
        raise ValueError(f"Unexpected translate worker smoke reply: {line!r}")


def stage_windows_crt(bundle, windows_crt):
    manifest = json.loads(windows_crt.read_text(encoding="utf-8-sig"))
    source = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout.strip()
    if manifest["sourceSha"] != source:
        raise ValueError("Windows CRT manifest does not match the source SHA")
    for entry in manifest["files"]:
        name = entry["name"]
        staged = Path(entry["stagedPath"])
        if not re.fullmatch(r"[a-z0-9_]+\.dll", name) or sha256(staged) != entry["sha256"]:
            raise ValueError(f"Invalid staged Windows CRT file: {name}")
        shutil.copyfile(staged, bundle / name)
    subprocess.run(["node", str(ROOT / "scripts/verify-slint-translate-pe.mjs"), str(bundle)], check=True)


def prepare(args):
    system = host_platform()
    if system == "windows-x64" and args.windows_crt is None:
        raise ValueError("Windows translate packaging requires --windows-crt manifest")
    bundle = args.bundle.absolute()
    bundle.parent.mkdir(parents=True, exist_ok=True)
    executable = worker_name(system)

    with tempfile.TemporaryDirectory(dir=bundle.parent) as temporary:
        stage = Path(temporary) / "staged"
        stage.mkdir(parents=True)
        shutil.copy2(args.worker, stage / executable)
        if system == "windows-x64":
            stage_windows_crt(stage, args.windows_crt)
        elif system.startswith("macos-"):
            arch = "arm64" if system == "macos-aarch64" else "x86_64"
            maximum = tuple(map(int, args.macos_worker_target.split(".")))
            verify_macos_binary(stage / executable, arch, maximum)
        smoke_test(stage, executable)

        previous = Path(temporary) / "previous"
        if bundle.exists():
            bundle.replace(previous)
        try:
            stage.replace(bundle)
        except OSError:
            if previous.exists():
                previous.replace(bundle)
            raise
    print(f"Translate worker bundle prepared and tested: {bundle}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path)
    parser.add_argument("--bundle", type=Path, default=DEFAULT_BUNDLE)
    parser.add_argument("--windows-crt", type=Path)
    parser.add_argument("--macos-worker-target", default="11.0", choices=("11.0", "12.3"))
    parser.add_argument("--smoke", action="store_true", help="smoke test an existing staged translate worker directory")
    args = parser.parse_args()
    if args.worker is not None:
        prepare(args)
    elif args.smoke:
        smoke_test(args.bundle.resolve(), worker_name(host_platform()))
        print(f"Translate worker verified in payload: {args.bundle}")
    else:
        parser.error("Expected --worker or --smoke")


if __name__ == "__main__":
    main()
