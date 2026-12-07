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


if __name__ == "__main__":
    unittest.main()
