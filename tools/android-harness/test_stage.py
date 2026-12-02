"""Run with python3 -m unittest discover -s tools/android-harness -v."""
import json
import os
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import stage


class PlanTests(unittest.TestCase):
    def test_plan_order_arguments_modes_and_android_exclusions(self):
        plan = stage.generate_plan("aarch64-linux-android")
        self.assertEqual(len(plan), 22)
        self.assertEqual([entry["exe"] for entry in plan[:8]], [
            f"libtest_{s}.so" for s in ("offline", "native", "processes", "load_task",
                                      "latency", "supervision", "runtime", "application")])
        self.assertEqual(plan[0]["args"], ["--ignored", "--nocapture", "--test-threads=1"])
        self.assertEqual(plan[1]["args"], ["--ignored", "--test-threads=1", "--skip", "third_party_vst3"])
        self.assertEqual(plan[7]["args"], ["--ignored", "--test-threads=1", "--skip",
            "audio_thread_automate_is_reported_without_allocating", "--skip",
            "parameter_edit_overflow_keeps_latest_value_and_reports_refresh"])
        self.assertEqual(plan[8]["env"]["VST_AUDIO_TEST_AUDIO_AUTOMATE"], "1")
        self.assertEqual(plan[-2]["env"]["VST_AUDIO_TEST_SHELL_CHILDREN"], "1024")
        self.assertEqual(plan[-1]["env"]["VST_AUDIO_TEST_SHELL_CHILDREN"], "1025")
        modes = {k for entry in plan for k in entry["env"] if k not in stage.ENV}
        self.assertEqual(modes, {"VST_AUDIO_TEST_AUDIO_AUTOMATE", "VST_AUDIO_TEST_CONFIGURE_LATENCY",
            "VST_AUDIO_TEST_SHELL", "VST_AUDIO_TEST_NO_CHUNKS", "VST_AUDIO_TEST_OPEN_COUNTS",
            "VST_AUDIO_TEST_NARROW_ARRANGEMENT", "VST_AUDIO_TEST_SHELL_CHILDREN"})
        self.assertFalse(any(s in str([e["name"] for e in plan]) for s in stage.ANDROID_ABSENT))
        self.assertEqual(len({e["name"] for e in plan}), len(plan))

    def test_environment_has_no_build_machine_input(self):
        with patch.dict(os.environ, {"VST_AUDIO_TEST_SPAWN_HELPER": "/bad", "LD_PRELOAD": "/bad"}):
            plan = stage.generate_plan("aarch64-linux-android")
        for entry in plan:
            for key, value in stage.ENV.items():
                self.assertEqual(entry["env"][key], value)
            self.assertNotIn("LD_PRELOAD", entry["env"])
            self.assertNotIn("VST_AUDIO_TEST_SPAWN_HELPER", entry["env"])
            self.assertEqual(entry["timeoutSeconds"], 300)

    def test_x86_plan_matches_arm_and_target_directory(self):
        self.assertEqual(stage.generate_plan("aarch64-linux-android"), stage.generate_plan("x86_64-linux-android"))
        self.assertEqual(stage.TARGETS["x86_64-linux-android"][0], "x86_64")
        with patch.dict(os.environ, {"CARGO_TARGET_DIR": "/example/cargo"}):
            self.assertEqual(stage.target_directory("x86_64-linux-android"), Path("/example/cargo/x86_64-linux-android"))
        with self.assertRaises(ValueError):
            stage.generate_plan("x86_64-unknown-linux-gnu")

    def test_newest_executable_ignores_metadata(self):
        with tempfile.TemporaryDirectory(prefix=".stage-test-", dir=stage.HERE) as directory:
            directory = Path(directory)
            for name, mtime in [("native-a1", 1), ("native-b2", 2), ("native-c3.d", 3)]:
                file = directory / name
                file.write_bytes(b"ELF")
                file.chmod(0o755)
                os.utime(file, (mtime, mtime))
            self.assertEqual(stage.newest_executable(directory, "native").name, "native-b2")
            with self.assertRaises(FileNotFoundError):
                stage.newest_executable(directory, "absent")

    def test_copy_retries_changed_source(self):
        with tempfile.TemporaryDirectory(prefix=".stage-test-", dir=stage.HERE) as directory:
            source, destination = Path(directory) / "source", Path(directory) / "out"
            source.write_bytes(b"complete")
            real_copy = stage.shutil.copyfile
            count = 0
            def rewriting_copy(src, dst):
                nonlocal count
                count += 1
                real_copy(src, dst)
                if count == 1:
                    source.write_bytes(b"new complete")
            with patch.object(stage.shutil, "copyfile", side_effect=rewriting_copy), patch.object(stage.time, "sleep"):
                stage.copy_stable(source, destination)
            self.assertEqual(count, 2)
            self.assertEqual(destination.read_bytes(), b"new complete")

    def test_elf_checks_machine_interpreter_and_alignment(self):
        with tempfile.TemporaryDirectory(prefix=".stage-test-", dir=stage.HERE) as directory:
            file = Path(directory) / "elf"
            data = bytearray(256)
            data[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", data, 18, 183)
            struct.pack_into("<Q", data, 32, 64)
            struct.pack_into("<HH", data, 54, 56, 1)
            struct.pack_into("<I", data, 64, 1)
            struct.pack_into("<Q", data, 112, 0x4000)
            file.write_bytes(data)
            stage.check_elf(file, 183)
            with self.assertRaises(ValueError):
                stage.check_elf(file, 62)
            with self.assertRaises(ValueError):
                stage.check_elf(file, 183, executable=True)
            struct.pack_into("<Q", data, 112, 0x1000)
            file.write_bytes(data)
            with self.assertRaises(ValueError):
                stage.check_elf(file, 183)


if __name__ == "__main__":
    unittest.main()
