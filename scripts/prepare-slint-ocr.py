#!/usr/bin/env python3
"""构建机准备离线 OCR 资源，安装后的应用直接运行原生 worker。"""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_BUNDLE = ROOT / "target/packager/slint-ocr"
def default_cache_dir():
    if override := os.environ.get("CLIPPY_OCR_CACHE_DIR"):
        return Path(override)
    if runner_temp := os.environ.get("RUNNER_TEMP"):
        # 放到 RUST_CACHE 托管的 target/ 之外，避免不完整的 git/submodule 缓存污染源码树。
        return Path(runner_temp) / "clippy-slint-ocr-cache"
    return ROOT / "target/packager/slint-ocr-cache"


DEFAULT_CACHE = default_cache_dir()
MODEL_PINS = ROOT / "crates/clippy-ocr-protocol/models.json"
ORT_VERSION = "1.24.2"
ORT_SOURCE = "058787ceead760166e3c50a0a4cba8a833a6f53f"
MAX_ASSET = 64 * 1024 * 1024
RUST_TARGETS = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-msvc",
    "macos-aarch64": "aarch64-apple-darwin",
    "macos-x64": "x86_64-apple-darwin",
}
RUST_OCR_LICENSES = {
    "oar-ocr": ("LICENSE",),
    "ort": ("LICENSE-APACHE", "LICENSE-MIT"),
    "ort-sys": ("LICENSE-APACHE", "LICENSE-MIT"),
}
PADDLE_LICENSE = (
    "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/2661c7c0ef5c613e8f93c6e93b2e052399f0f854/LICENSE",
    "3840c5c0c61c294264d2dd77b8777be6ddd90121ef4e0e64abcd22edea581d6e",
)
MACOS_PROTOC = (
    "https://github.com/protocolbuffers/protobuf/releases/download/v21.12/protoc-21.12-osx-universal_binary.zip",
    "1acab3d1f774d120d5a38bccb78fd379d35226b254dc258978bc45593478ca4c",
)
WHEELS = {
    "linux-x64": (
        "https://files.pythonhosted.org/packages/0d/74/a1913b3a0fc2f27fe1751e9545745a3f35fd7833e3438a4208b4e215778f/onnxruntime-1.24.2-cp314-cp314-manylinux_2_27_x86_64.manylinux_2_28_x86_64.whl",
        "2658b3ce6cb33bdeddfcd74c6da509510310717611220cf2106e6c401febabe5",
        {"libonnxruntime.so.1.24.2": "libonnxruntime.so",
         "libonnxruntime_providers_shared.so": "libonnxruntime_providers_shared.so"},
    ),
    "windows-x64": (
        "https://files.pythonhosted.org/packages/0a/bd/fca80d282bca9848b2c8e101c764432dd61a0e9d2377d1c8b3bab13235d0/onnxruntime-1.24.2-cp314-cp314-win_amd64.whl",
        "45b4f68ffec95b2cc0dc96b2b413f69ace9a80a0e5400023c5ac61f73a7a3fdf",
        {"onnxruntime.dll": "onnxruntime.dll",
         "onnxruntime_providers_shared.dll": "onnxruntime_providers_shared.dll"},
    ),
}


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def fetch(cache, url, expected, *, retry_stale_redirect=False):
    asset = cache / expected
    if not asset.exists():
        with tempfile.TemporaryDirectory(dir=cache) as download:
            partial = Path(download) / "asset"
            try:
                response = urllib.request.urlopen(url, timeout=45)
            except urllib.error.HTTPError as error:
                if error.code != 618 or not retry_stale_redirect:
                    raise
                # 重新请求 GitHub Release 的临时下载地址，随后仍校验同一个归档摘要。
                error.close()
                print("GitHub returned HTTP 618. Requesting a fresh release download URL.", file=sys.stderr)
                response = urllib.request.urlopen(f"{url}?clippy-retry={time.time_ns()}", timeout=45)
            with response, partial.open("wb") as output:
                remaining = MAX_ASSET
                while chunk := response.read(1024 * 1024):
                    remaining -= len(chunk)
                    if remaining < 0:
                        raise ValueError(f"OCR download exceeds the asset limit: {url}")
                    output.write(chunk)
            if sha256(partial) != expected:
                raise ValueError(f"OCR download checksum mismatch: {url}")
            partial.replace(asset)
    if asset.stat().st_size > MAX_ASSET or sha256(asset) != expected:
        raise ValueError(f"Cached OCR asset checksum mismatch: {asset}")
    return asset


def host_platform():
    machine = platform.machine().lower()
    if sys.platform == "darwin":
        return {"arm64": "macos-aarch64", "x86_64": "macos-x64"}[machine]
    if machine in ("x86_64", "amd64"):
        return {"linux": "linux-x64", "win32": "windows-x64"}[sys.platform]
    raise ValueError(f"Unsupported OCR package architecture: {sys.platform}/{machine}")


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def smoke_test(bundle, executable):
    width, height = 192, 64
    image = struct.pack("<4sQII", b"OCR1", 1, width, height) + b"\xff" * (width * height * 4)
    has_models = (bundle / "models").is_dir() and any((bundle / "models").iterdir())
    if has_models:
        process = run(str(bundle / executable), str(bundle), input=image, capture_output=True, timeout=60,
                      env={**os.environ, "ORT_DISABLE_TELEMETRY": "1"})
        (size,) = struct.unpack_from("<I", process.stdout)
        empty = {"lines": [], "document_orientation": None}
        if size != len(process.stdout) - 4 or json.loads(process.stdout[4:]) != {"id": 1, "result": {"Ok": empty}}:
            raise ValueError(f"OCR bundle did not initialize or handle an empty image: {process.stdout[4:]!r}")
        return

    with tempfile.TemporaryDirectory() as empty_models:
        process = run(str(bundle / executable), str(bundle), "--models-dir", empty_models,
                      input=image, capture_output=True, timeout=60,
                      env={**os.environ, "ORT_DISABLE_TELEMETRY": "1"})
    (size,) = struct.unpack_from("<I", process.stdout)
    payload = json.loads(process.stdout[4:])
    err = payload.get("result", {}).get("Err")
    if (
        size != len(process.stdout) - 4
        or payload.get("id") != 1
        or not isinstance(err, str)
        or "Cannot read OCR model" not in err
    ):
        raise ValueError(f"Runtime-only OCR bundle failed worker protocol smoke check: {process.stdout[4:]!r}")


def verify_macos_binary(path, arch, maximum):
    if run("lipo", "-archs", str(path), capture_output=True, text=True).stdout.split() != [arch]:
        raise ValueError(f"Wrong macOS OCR architecture: {path}")
    commands = run("otool", "-l", str(path), capture_output=True, text=True).stdout
    minimums = re.findall(r"(?m)^\s*minos\s+(\d+\.\d+(?:\.\d+)?)\s*$", commands)
    if len(minimums) != 1 or tuple(map(int, minimums[0].split(".")[:2])) > maximum:
        raise ValueError(f"{path} exceeds macOS {maximum[0]}.{maximum[1]}: {minimums}")


def stage_macos_protoc(cache):
    source = cache / f"macos-protoc-{MACOS_PROTOC[1]}"
    executable = source / "bin" / "protoc"
    with zipfile.ZipFile(fetch(cache, *MACOS_PROTOC, retry_stale_redirect=True)) as archive:
        compiler = archive.read("bin/protoc")
    if os.access(executable, os.X_OK) and executable.read_bytes() == compiler:
        return source
    executable.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=executable.parent) as temporary:
        staged = Path(temporary) / "protoc"
        staged.write_bytes(compiler)
        staged.chmod(0o755)
        staged.replace(executable)
    return source


def is_healthy_macos_ort_source(source: Path) -> bool:
    onnx_dir = source / "cmake/external/onnx"
    if not (source / "VERSION_NUMBER").is_file() or not (source / ".git").exists():
        return False
    if not (onnx_dir / ".git").exists():
        return False
    head = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "HEAD"],
        capture_output=True, text=True, check=False,
    )
    if head.returncode != 0 or head.stdout.strip() != ORT_SOURCE:
        return False
    submodule = subprocess.run(
        ["git", "-C", str(onnx_dir), "rev-parse", "--is-inside-work-tree"],
        capture_output=True, text=True, check=False,
    )
    return submodule.returncode == 0 and submodule.stdout.strip() == "true"


def ensure_macos_ort_source(source: Path) -> None:
    if is_healthy_macos_ort_source(source):
        return
    if source.is_symlink():
        source.unlink()
    elif source.exists():
        shutil.rmtree(source)
    source.mkdir(parents=True, exist_ok=True)
    run("git", "init", "--quiet", str(source))
    # 原仓库当前不可访问，镜像必须交付微软发行记录中的同一提交。
    run("git", "-C", str(source), "fetch", "--depth", "1", "https://github.com/ROCm/onnxruntime.git", ORT_SOURCE)
    run("git", "-C", str(source), "checkout", "--quiet", "--detach", "FETCH_HEAD")
    if run("git", "-C", str(source), "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip() != ORT_SOURCE:
        raise ValueError("Cached ONNX Runtime source revision mismatch")
    run("git", "-C", str(source), "submodule", "update", "--init", "--depth", "1", "--", "cmake/external/onnx")


def copy_prebuilt_macos_ort(prebuilt: Path, bundle: Path) -> None:
    (bundle / "licenses").mkdir(parents=True, exist_ok=True)
    shutil.copyfile(prebuilt / "libonnxruntime.dylib", bundle / "libonnxruntime.dylib")
    for name in ("ONNXRuntime-LICENSE", "ONNXRuntime-ThirdPartyNotices.txt"):
        shutil.copyfile(prebuilt / name, bundle / "licenses" / name)


def build_macos_ort(cache, arch, bundle):
    # 上游二进制的部署目标是 14.0，源码构建保留两个架构的 11.0 合同。
    prebuilt = cache / f"ort-prebuilt-{ORT_SOURCE}-{arch}-macos11.0"
    prebuilt_files = (
        prebuilt / "libonnxruntime.dylib",
        prebuilt / "ONNXRuntime-LICENSE",
        prebuilt / "ONNXRuntime-ThirdPartyNotices.txt",
    )
    if all(path.is_file() for path in prebuilt_files):
        try:
            verify_macos_binary(prebuilt_files[0], arch, (11, 0))
            copy_prebuilt_macos_ort(prebuilt, bundle)
            return {"commit": ORT_SOURCE, "deploymentTarget": "11.0"}
        except (ValueError, subprocess.CalledProcessError):
            shutil.rmtree(prebuilt)

    source = cache / f"onnxruntime-{ORT_SOURCE}"
    ensure_macos_ort_source(source)
    protoc_source = stage_macos_protoc(cache)
    build = cache / f"ort-{ORT_SOURCE}-{arch}"
    if build.is_symlink():
        build.unlink()
    elif build.exists() and not (build / "CMakeCache.txt").is_file():
        shutil.rmtree(build)
    compiler_flags = []
    if arch == "x86_64":
        # 部分 AVX2 源未包含配置头，补充定义与生成头文件中的空宏保持一致。
        flags = f"{os.environ.get('CXXFLAGS', '')} -DHAS_ARRAY_BOUNDS=".strip()
        compiler_flags.append(f"-DCMAKE_CXX_FLAGS={flags}")
    run("cmake", "-S", str(source / "cmake"), "-B", str(build),
        "-DCMAKE_BUILD_TYPE=Release", f"-DCMAKE_OSX_ARCHITECTURES={arch}",
        "-DCMAKE_OSX_DEPLOYMENT_TARGET=11.0", f"-DPython_EXECUTABLE={sys.executable}",
        f"-DFETCHCONTENT_SOURCE_DIR_PROTOC_BINARY={protoc_source}",
        "-Donnxruntime_BUILD_SHARED_LIB=ON", "-Donnxruntime_BUILD_UNIT_TESTS=OFF", *compiler_flags)
    run("cmake", "--build", str(build), "--target", "onnxruntime", "--parallel", "3")
    dylib = build / "libonnxruntime.dylib"
    verify_macos_binary(dylib, arch, (11, 0))
    prebuilt.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=prebuilt.parent) as temporary:
        staged = Path(temporary) / "prebuilt"
        staged.mkdir()
        shutil.copyfile(dylib, staged / "libonnxruntime.dylib")
        for name in ("LICENSE", "ThirdPartyNotices.txt"):
            shutil.copyfile(source / name, staged / ("ONNXRuntime-" + name))
        if prebuilt.exists():
            shutil.rmtree(prebuilt)
        staged.replace(prebuilt)
    copy_prebuilt_macos_ort(prebuilt, bundle)
    return {"commit": ORT_SOURCE, "deploymentTarget": "11.0"}


def stage_runtime(cache, system, bundle, windows_crt):
    if system.startswith("macos-"):
        return build_macos_ort(cache, "arm64" if system == "macos-aarch64" else "x86_64", bundle)
    url, checksum, libraries = WHEELS[system]
    with zipfile.ZipFile(fetch(cache, url, checksum)) as archive:
        entries = {"capi/" + source: target for source, target in libraries.items()}
        for name in ("LICENSE", "ThirdPartyNotices.txt"):
            entries[name] = "licenses/ONNXRuntime-" + name
        for source, target in entries.items():
            member = archive.getinfo("onnxruntime/" + source)
            if not 0 < member.file_size <= MAX_ASSET:
                raise ValueError(f"Invalid ONNX Runtime archive member: {source}")
            with archive.open(member) as original, (bundle / target).open("wb") as output:
                shutil.copyfileobj(original, output)
    if system == "windows-x64":
        manifest = json.loads(windows_crt.read_text(encoding="utf-8-sig"))
        source = run("git", "rev-parse", "HEAD", cwd=ROOT, capture_output=True, text=True).stdout.strip()
        if manifest["sourceSha"] != source:
            raise ValueError("Windows CRT manifest does not match the source SHA")
        for entry in manifest["files"]:
            name = entry["name"]
            staged = Path(entry["stagedPath"])
            if not re.fullmatch(r"[a-z0-9_]+\.dll", name) or sha256(staged) != entry["sha256"]:
                raise ValueError(f"Invalid staged Windows CRT file: {name}")
            shutil.copyfile(staged, bundle / name)
        run("node", str(ROOT / "scripts/verify-slint-ocr-pe.mjs"), str(bundle))
    return {"archiveSha256": checksum}


def assets_in(path):
    return {p.relative_to(path).as_posix(): sha256(p) for p in sorted(path.rglob("*"))
            if p.is_file() and p != path / "OCR-BUNDLE.json"}


def stage_rust_ocr_licenses(bundle, system):
    output = run("cargo", "metadata", "--locked", "--format-version", "1",
                 "--manifest-path", str(ROOT / "apps/ocr-worker/Cargo.toml"),
                 "--filter-platform", RUST_TARGETS[system], capture_output=True).stdout
    for package in json.loads(output)["packages"]:
        name = package["name"]
        for license_file in RUST_OCR_LICENSES.get(name, ()):
            source = Path(package["manifest_path"]).with_name(license_file)
            shutil.copyfile(source, bundle / "licenses" / f"{name}-{license_file}")


def verify_bundle(bundle):
    info = json.loads((bundle / "OCR-BUNDLE.json").read_text(encoding="utf-8"))
    if info["schema"] != 1 or info["runtime"]["version"] != ORT_VERSION or info["platform"] != host_platform():
        raise ValueError("OCR bundle version or platform mismatch")
    staged = assets_in(bundle)
    expected_files = info["files"]
    changed = sorted(name for name in staged.keys() | expected_files.keys()
                     if staged.get(name) != expected_files.get(name))
    if changed:
        raise ValueError(f"OCR bundle files differ from the prepared inventory: {', '.join(changed)}")
    system = info["platform"]
    native_files = WHEELS[system][2].values() if system in WHEELS else ("libonnxruntime.dylib",)
    required = {worker_name(system), *native_files, "licenses/ONNXRuntime-LICENSE",
                "licenses/ONNXRuntime-ThirdPartyNotices.txt", "licenses/PaddleOCR-Apache-2.0.txt",
                "licenses/PaddleOCR-model-sources.json"}
    required.update(f"licenses/{name}-{license_file}" for name, files in RUST_OCR_LICENSES.items()
                    for license_file in files)
    if not required <= staged.keys():
        raise ValueError("OCR bundle is missing a worker, runtime library or license")
    models_included = bool(info.get("modelsIncluded", False))
    present_models = [name for name in staged if name.startswith("models/")]
    if models_included:
        for name, _, expected in json.loads(MODEL_PINS.read_text(encoding="utf-8")):
            if staged.get("models/" + name) != expected:
                raise ValueError(f"OCR bundle model mismatch: {name}")
    elif present_models:
        raise ValueError(f"Runtime-only OCR bundle must not embed models: {', '.join(present_models)}")


def worker_name(system):
    return "clippy-ocr-worker.exe" if system == "windows-x64" else "clippy-ocr-worker"


def is_replaceable_bundle(bundle: Path) -> bool:
    if bundle.is_symlink() or not bundle.is_dir():
        return False
    if (bundle / "OCR-BUNDLE.json").is_file():
        return True
    return all(entry.is_dir() and not entry.is_symlink() for entry in bundle.rglob("*"))


def prepare(args):
    system = host_platform()
    if system == "windows-x64" and args.windows_crt is None:
        raise ValueError("Windows OCR packaging requires the staged CRT manifest")
    cache, bundle = args.cache.absolute(), args.bundle.absolute()
    cache.mkdir(parents=True, exist_ok=True)
    bundle.parent.mkdir(parents=True, exist_ok=True)
    executable = worker_name(system)
    with tempfile.TemporaryDirectory(dir=bundle.parent) as temporary:
        stage = Path(temporary) / "staged"
        (stage / "licenses").mkdir(parents=True, exist_ok=True)
        shutil.copy2(args.worker, stage / executable)
        if args.with_models:
            (stage / "models").mkdir(parents=True, exist_ok=True)
            for name, url, checksum in json.loads(MODEL_PINS.read_text(encoding="utf-8")):
                shutil.copyfile(fetch(cache, url, checksum), stage / "models" / name)
        shutil.copyfile(fetch(cache, *PADDLE_LICENSE), stage / "licenses/PaddleOCR-Apache-2.0.txt")
        shutil.copyfile(MODEL_PINS, stage / "licenses/PaddleOCR-model-sources.json")
        stage_rust_ocr_licenses(stage, system)
        runtime = stage_runtime(cache, system, stage, args.windows_crt)
        if system == "linux-x64":
            # 预设 linuxdeploy 的同目录 RUNPATH，使 deb 与 AppImage 的资源摘要一致。
            for name in (executable, "libonnxruntime_providers_shared.so"):
                run("patchelf", "--set-rpath", "$ORIGIN", str(stage / name))
        elif system.startswith("macos-"):
            arch = "arm64" if system == "macos-aarch64" else "x86_64"
            maximum = tuple(map(int, args.macos_worker_target.split(".")))
            verify_macos_binary(stage / executable, arch, maximum)
        smoke_test(stage, executable)
        info = {"schema": 1, "platform": system, "modelsIncluded": bool(args.with_models),
                "runtime": {"version": ORT_VERSION, **runtime}, "files": assets_in(stage)}
        (stage / "OCR-BUNDLE.json").write_text(json.dumps(info, indent=2) + "\n", encoding="utf-8")
        verify_bundle(stage)
        previous = Path(temporary) / "previous"
        if bundle.exists():
            if not is_replaceable_bundle(bundle):
                raise ValueError(f"Refusing to replace a directory that is not an OCR bundle: {bundle}")
            bundle.replace(previous)
        try:
            stage.replace(bundle)
        except OSError:
            if previous.exists():
                previous.replace(bundle)
            raise
    print(f"OCR bundle prepared and tested: {bundle}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path)
    parser.add_argument("--bundle", type=Path, default=DEFAULT_BUNDLE)
    parser.add_argument("--cache", type=Path, default=default_cache_dir())
    parser.add_argument("--windows-crt", type=Path)
    parser.add_argument("--macos-worker-target", default="11.0", choices=("11.0", "12.3"))
    parser.add_argument("--with-models", action="store_true", help="embed PP-OCRv6 models inside the staged bundle (CI fixture mode)")
    parser.add_argument("--smoke", action="store_true", help="run the worker in an extracted or signed installer payload")
    args = parser.parse_args()
    if args.worker is not None:
        prepare(args)
    elif args.smoke:
        smoke_test(args.bundle.resolve(), worker_name(host_platform()))
        print(f"OCR worker finished from installer payload: {args.bundle}")
    else:
        verify_bundle(args.bundle)


if __name__ == "__main__":
    main()
