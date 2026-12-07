"""Unit tests for scripts/prepare-slint-translate.py."""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT_PATH = Path(__file__).resolve().with_name("prepare-slint-translate.py")
SPEC = importlib.util.spec_from_file_location("prepare_slint_translate", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
prepare_slint_translate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(prepare_slint_translate)


class PrepareSlintTranslateTests(unittest.TestCase):
    def test_smoke_test_rejects_embedded_model_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "translate"
            bundle.mkdir()
            worker = bundle / "clippy-translate-worker"
            worker.write_bytes(b"worker")
            (bundle / "model.bin").write_bytes(b"forbidden-model")
            with self.assertRaises(ValueError):
                prepare_slint_translate.smoke_test(bundle, "clippy-translate-worker")

    def test_smoke_test_accepts_model_not_installed_protocol_reply(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "translate"
            bundle.mkdir()
            worker = bundle / "clippy-translate-worker"
            worker.write_bytes(b"worker")
            fake_proc = mock.Mock(
                stdout=json.dumps({
                    "id": 1,
                    "ok": False,
                    "code": "model_not_installed",
                    "error": "missing",
                })
                + "\n"
            )
            with mock.patch.object(
                prepare_slint_translate.subprocess,
                "run",
                return_value=fake_proc,
            ) as run_mock:
                prepare_slint_translate.smoke_test(bundle, "clippy-translate-worker")
            run_mock.assert_called_once()

    def test_stage_windows_crt_runs_pe_closure_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bundle = root / "bundle"
            bundle.mkdir()
            dll = root / "vcruntime140.dll"
            dll.write_bytes(b"fake-crt")
            manifest_path = root / "crt.json"
            manifest_path.write_text(
                json.dumps({
                    "sourceSha": "deadbeef",
                    "files": [
                        {
                            "name": "vcruntime140.dll",
                            "stagedPath": str(dll),
                            "sha256": prepare_slint_translate.sha256(dll),
                        }
                    ],
                }),
                encoding="utf-8",
            )

            def fake_run(cmd, **kwargs):
                if cmd[:2] == ["git", "rev-parse"]:
                    return mock.Mock(stdout="deadbeef\n")
                return mock.Mock(stdout="")

            with mock.patch.object(
                prepare_slint_translate.subprocess,
                "run",
                side_effect=fake_run,
            ) as run_mock:
                prepare_slint_translate.stage_windows_crt(bundle, manifest_path)

            self.assertEqual((bundle / "vcruntime140.dll").read_bytes(), b"fake-crt")
            self.assertEqual(
                run_mock.call_args_list[-1][0][0],
                [
                    "node",
                    str(prepare_slint_translate.ROOT / "scripts/verify-slint-translate-pe.mjs"),
                    str(bundle),
                ],
            )


if __name__ == "__main__":
    unittest.main()
