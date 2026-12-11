"""Unit tests for scripts/prepare-slint-ocr.py cache & macOS ORT recovery."""

import argparse
import hashlib
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT_PATH = Path(__file__).resolve().with_name("prepare-slint-ocr.py")
SPEC = importlib.util.spec_from_file_location("prepare_slint_ocr", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
prepare_slint_ocr = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(prepare_slint_ocr)


class PrepareSlintOcrTests(unittest.TestCase):
    def test_default_cache_dir_prefers_override_then_runner_temp(self):
        with mock.patch.dict(
            os.environ,
            {"CLIPPY_OCR_CACHE_DIR": "/custom/ocr-cache", "RUNNER_TEMP": "/runner/tmp"},
            clear=False,
        ):
            self.assertEqual(prepare_slint_ocr.default_cache_dir(), Path("/custom/ocr-cache"))

        with mock.patch.dict(
            os.environ,
            {"CLIPPY_OCR_CACHE_DIR": "", "RUNNER_TEMP": "/runner/tmp"},
            clear=False,
        ):
            self.assertEqual(
                prepare_slint_ocr.default_cache_dir(),
                Path("/runner/tmp/clippy-slint-ocr-cache"),
            )

        with mock.patch.dict(
            os.environ,
            {"CLIPPY_OCR_CACHE_DIR": "", "RUNNER_TEMP": ""},
            clear=False,
        ):
            self.assertEqual(
                prepare_slint_ocr.default_cache_dir(),
                prepare_slint_ocr.ROOT / "target/packager/slint-ocr-cache",
            )

    def test_broken_submodule_gitfile_triggers_clean_reclone(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / f"onnxruntime-{prepare_slint_ocr.ORT_SOURCE}"
            (source / ".git").mkdir(parents=True)
            (source / "VERSION_NUMBER").write_text("1.24.2\n", encoding="utf-8")
            onnx_dir = source / "cmake/external/onnx"
            onnx_dir.mkdir(parents=True)
            # 模拟 Swatinem/rust-cache 恢复后残留的失效 gitfile。
            broken_gitfile = onnx_dir / ".git"
            broken_gitfile.write_text("gitdir: ../../.git/modules/cmake/external/onnx\n", encoding="utf-8")

            self.assertFalse(prepare_slint_ocr.is_healthy_macos_ort_source(source))

            commands = []

            def fake_run(*args, **kwargs):
                self.assertFalse(
                    broken_gitfile.exists(),
                    "corrupt cached onnxruntime source must be removed before git init",
                )
                commands.append(args)
                if args[:3] == ("git", "-C", str(source)) and args[3] == "rev-parse":
                    return mock.Mock(stdout=prepare_slint_ocr.ORT_SOURCE + "\n")
                return mock.Mock(stdout="")

            with mock.patch.object(prepare_slint_ocr, "run", side_effect=fake_run):
                prepare_slint_ocr.ensure_macos_ort_source(source)

            self.assertEqual(commands[0][:2], ("git", "init"))
            self.assertEqual(commands[-1][3:], ("submodule", "update", "--init", "--depth", "1", "--", "cmake/external/onnx"))

    def test_build_macos_ort_reuses_verified_prebuilt_without_git_or_cmake(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cache = root / "cache"
            bundle = root / "bundle"
            bundle.mkdir()
            prebuilt = cache / f"ort-prebuilt-{prepare_slint_ocr.ORT_SOURCE}-arm64-macos11.0"
            prebuilt.mkdir(parents=True)
            (prebuilt / "libonnxruntime.dylib").write_bytes(b"fake-dylib-bytes")
            (prebuilt / "ONNXRuntime-LICENSE").write_text("MIT License\n", encoding="utf-8")
            (prebuilt / "ONNXRuntime-ThirdPartyNotices.txt").write_text("Notices\n", encoding="utf-8")

            with (
                mock.patch.object(prepare_slint_ocr, "verify_macos_binary") as verify_mock,
                mock.patch.object(prepare_slint_ocr, "ensure_macos_ort_source") as ensure_mock,
                mock.patch.object(prepare_slint_ocr, "run") as run_mock,
            ):
                metadata = prepare_slint_ocr.build_macos_ort(cache, "arm64", bundle)

            self.assertEqual(
                metadata,
                {"commit": prepare_slint_ocr.ORT_SOURCE, "deploymentTarget": "11.0"},
            )
            verify_mock.assert_called_once_with(prebuilt / "libonnxruntime.dylib", "arm64", (11, 0))
            ensure_mock.assert_not_called()
            run_mock.assert_not_called()
            self.assertEqual((bundle / "libonnxruntime.dylib").read_bytes(), b"fake-dylib-bytes")
            self.assertEqual((bundle / "licenses/ONNXRuntime-LICENSE").read_text(encoding="utf-8"), "MIT License\n")
            self.assertEqual(
                (bundle / "licenses/ONNXRuntime-ThirdPartyNotices.txt").read_text(encoding="utf-8"),
                "Notices\n",
            )

    def test_verify_bundle_handles_runtime_only_and_with_models_modes(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "ocr"
            (bundle / "licenses").mkdir(parents=True)
            system = "linux-x64"
            worker = bundle / "clippy-ocr-worker"
            worker.write_bytes(b"worker")
            (bundle / "libonnxruntime.so").write_bytes(b"ort")
            (bundle / "libonnxruntime_providers_shared.so").write_bytes(b"shared")
            for lic in (
                "ONNXRuntime-LICENSE",
                "ONNXRuntime-ThirdPartyNotices.txt",
                "PaddleOCR-Apache-2.0.txt",
                "PaddleOCR-model-sources.json",
                "oar-ocr-LICENSE",
                "ort-LICENSE-APACHE",
                "ort-LICENSE-MIT",
                "ort-sys-LICENSE-APACHE",
                "ort-sys-LICENSE-MIT",
            ):
                (bundle / "licenses" / lic).write_text("license\n", encoding="utf-8")

            def write_manifest(models_included):
                manifest = {
                    "schema": 1,
                    "platform": system,
                    "modelsIncluded": models_included,
                    "runtime": {"version": prepare_slint_ocr.ORT_VERSION},
                    "files": prepare_slint_ocr.assets_in(bundle),
                }
                (bundle / "OCR-BUNDLE.json").write_text(
                    json.dumps(manifest), encoding="utf-8"
                )

            write_manifest(False)
            with mock.patch.object(prepare_slint_ocr, "host_platform", return_value=system):
                prepare_slint_ocr.verify_bundle(bundle)

                # runtime-only bundle must reject embedded models
                (bundle / "models").mkdir()
                (bundle / "models/pp-ocrv6_small_det.onnx").write_bytes(b"stray")
                write_manifest(False)
                with self.assertRaises(ValueError):
                    prepare_slint_ocr.verify_bundle(bundle)

                # modelsIncluded=true rejects missing/mismatched models
                write_manifest(True)
                with self.assertRaises(ValueError):
                    prepare_slint_ocr.verify_bundle(bundle)

                # with_models succeeds only when pinned digests match
                pins = json.loads(prepare_slint_ocr.MODEL_PINS.read_text(encoding="utf-8"))
                fake_pins = [
                    [name, url, hashlib.sha256(name.encode()).hexdigest()]
                    for name, url, _ in pins
                ]
                for name, _, _ in fake_pins:
                    (bundle / "models" / name).write_bytes(name.encode())
                write_manifest(True)
                with mock.patch.object(
                    prepare_slint_ocr,
                    "MODEL_PINS",
                    bundle / "pins.json",
                ):
                    (bundle / "pins.json").write_text(json.dumps(fake_pins), encoding="utf-8")
                    # pins.json outside assets inventory
                    temp_pins = Path(tmp) / "pins.json"
                    temp_pins.write_text(json.dumps(fake_pins), encoding="utf-8")
                    (bundle / "pins.json").unlink()
                    write_manifest(True)
                    with mock.patch.object(prepare_slint_ocr, "MODEL_PINS", temp_pins):
                        prepare_slint_ocr.verify_bundle(bundle)

    def test_smoke_test_requires_runtime_init_before_missing_model_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "ocr"
            bundle.mkdir()
            (bundle / "clippy-ocr-worker").write_bytes(b"worker")

            def encode_reply(payload):
                raw = json.dumps(payload).encode("utf-8")
                return len(raw).to_bytes(4, "little") + raw

            ok_reply = encode_reply({
                "id": 1,
                "result": {"Err": "Cannot read OCR model document-orientation.onnx: No such file"},
            })
            with mock.patch.object(prepare_slint_ocr, "run", return_value=mock.Mock(stdout=ok_reply)):
                prepare_slint_ocr.smoke_test(bundle, "clippy-ocr-worker")

            bad_reply = encode_reply({
                "id": 1,
                "result": {"Err": "Failed to load libonnxruntime.so"},
            })
            with mock.patch.object(prepare_slint_ocr, "run", return_value=mock.Mock(stdout=bad_reply)):
                with self.assertRaises(ValueError):
                    prepare_slint_ocr.smoke_test(bundle, "clippy-ocr-worker")

    def test_prepare_creates_staged_licenses_dir_for_runtime_only_and_with_models(self):
        for with_models in (False, True):
            with self.subTest(with_models=with_models), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                worker = root / "clippy-ocr-worker"
                worker.write_bytes(b"worker-bin")
                cache = root / "cache"
                bundle = root / "out" / "slint-ocr"
                dummy_asset = root / "dummy-asset"
                dummy_asset.write_text("dummy-content\n", encoding="utf-8")

                args = argparse.Namespace(
                    worker=worker,
                    bundle=bundle,
                    cache=cache,
                    windows_crt=None,
                    macos_worker_target="11.0",
                    with_models=with_models,
                )

                with (
                    mock.patch.object(prepare_slint_ocr, "host_platform", return_value="linux-x64"),
                    mock.patch.object(prepare_slint_ocr, "fetch", return_value=dummy_asset),
                    mock.patch.object(prepare_slint_ocr, "stage_rust_ocr_licenses"),
                    mock.patch.object(prepare_slint_ocr, "stage_runtime", return_value={"archiveSha256": "0" * 64}),
                    mock.patch.object(prepare_slint_ocr, "run"),
                    mock.patch.object(prepare_slint_ocr, "smoke_test"),
                    mock.patch.object(prepare_slint_ocr, "verify_bundle"),
                ):
                    prepare_slint_ocr.prepare(args)

                self.assertTrue((bundle / "clippy-ocr-worker").is_file())
                self.assertTrue((bundle / "licenses/PaddleOCR-Apache-2.0.txt").is_file())
                self.assertTrue((bundle / "OCR-BUNDLE.json").is_file())
                self.assertEqual((bundle / "models").is_dir(), with_models)


if __name__ == "__main__":
    unittest.main()
