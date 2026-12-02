"""Run with python3 -m unittest discover -s tools/android-harness -v."""
import hashlib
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

    def test_optional_glibc_entries_and_json_environment(self):
        native = stage.generate_plan("aarch64-linux-android")
        plan = stage.generate_plan("aarch64-linux-android", glibc=True)
        self.assertEqual(plan[:-2], native)
        self.assertEqual([entry["name"] for entry in plan[-2:]], ["glibc/offline", "glibc/native"])
        self.assertEqual(plan[-2]["args"], ["--ignored", "--nocapture", "--test-threads=1"])
        self.assertEqual(plan[-1]["args"], ["runtime_tier_matrix_numeric_audio", "--ignored", "--nocapture", "--test-threads=1"])
        for entry in plan[-2:]:
            self.assertEqual(entry["exe"], "libtest_" + entry["name"].split("/")[1] + ".so")
            self.assertEqual(entry["timeoutSeconds"], 300)
            self.assertEqual(entry["env"]["VST_AUDIO_RUNTIME"], "glibc")
            self.assertEqual(json.loads(entry["env"]["VST_AUDIO_RUNTIME_WORKER"]), stage.GLIBC_COMMAND)
            self.assertEqual(entry["env"]["VST_AUDIO_WORKER"], stage.ENV["VST_AUDIO_WORKER"])
            for key, value in stage.GLIBC_FIXTURES.items():
                self.assertEqual(entry["env"][key], value)
        with self.assertRaisesRegex(ValueError, "only aarch64"):
            stage.generate_plan("x86_64-linux-android", glibc=True)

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


class GlibcStagingTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix=".stage-test-", dir=stage.HERE)
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.source = self.root / "input"
        self.libs = self.root / "out/jniLibs/arm64-v8a"
        self.assets = self.root / "out/assets"
        self.pins = {"glibc_deb": {"members": {}}, "libgcc_s": {}}
        files = {"native/libvst_rtld.so", "files/worker", "files/lib/libc.so.6",
                 "files/lib/libgcc_s.so.1", *("files/" + p for p in stage.GLIBC_MODULES)}
        for relative in files:
            data = bytearray(1024)
            data[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", data, 18, 183)
            struct.pack_into("<Q", data, 32, 64)
            struct.pack_into("<HH", data, 54, 56, 1)
            struct.pack_into("<I", data, 64, 1)
            struct.pack_into("<Q", data, 112, 0x10000)
            if relative == "files/worker":
                struct.pack_into("<H", data, 56, 2)
                struct.pack_into("<I", data, 120, 3)
                struct.pack_into("<Q", data, 128, 256)
                interpreter = b"/lib/ld-linux-aarch64.so.1\0"
                struct.pack_into("<Q", data, 152, len(interpreter))
                data[256:256 + len(interpreter)] = interpreter
            if relative in stage.GLIBC_PATCHES:
                at, original, hardened, member = stage.GLIBC_PATCHES[relative]
                data.extend(bytes(at + 8 - len(data)))
                data[at:at + 4] = original.to_bytes(4, "little")
                self.pins["glibc_deb"]["members"][member] = hashlib.sha256(data).hexdigest()
                data[at:at + 4] = hardened.to_bytes(4, "little")
            elif relative == "files/lib/libgcc_s.so.1":
                self.pins["libgcc_s"]["member_sha256"] = hashlib.sha256(data).hexdigest()
            path = self.source / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        pin_file = self.root / "tools/android-glibc/pins.json"
        pin_file.parent.mkdir(parents=True)
        pin_file.write_text(json.dumps(self.pins))
        self.addCleanup(patch.stopall)
        patch.object(stage, "ROOT", self.root).start()

    def stage(self):
        return stage.stage_glibc(self.source, self.libs, self.assets, "aarch64-linux-android")

    def test_only_fixture_copies_are_stripped(self):
        originals = {p.relative_to(self.source).as_posix(): p.read_bytes()
                     for p in self.source.rglob("*") if p.is_file()}
        def strip_copy(command, check):
            self.assertEqual(command[:2], ["llvm-strip", "-s"])
            self.assertTrue(check)
            destination = Path(command[2])
            destination.write_bytes(destination.read_bytes() + b"stripped copy")
        with patch.object(stage.subprocess, "run", side_effect=strip_copy) as strip:
            self.stage()
        self.assertEqual(strip.call_count, 2)
        for relative, data in originals.items():
            self.assertEqual((self.source / relative).read_bytes(), data)
            native = relative.startswith("native/")
            dest = self.libs / "libvst_rtld.so" if native else self.assets / "glibc" / relative.removeprefix("files/")
            fixture = relative.removeprefix("files/") in stage.GLIBC_MODULES
            self.assertEqual(dest.read_bytes(), data + b"stripped copy" if fixture else data)
            self.assertEqual(dest.stat().st_mode & 0o777, 0o500 if native else 0o400)

    def test_all_three_pins_and_hardening_are_checked(self):
        for relative in [*stage.GLIBC_PATCHES, "files/lib/libgcc_s.so.1"]:
            with self.subTest(relative=relative):
                path = self.source / relative
                stage.verify_glibc_member(path, relative, self.pins)
                original = path.read_bytes()
                path.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    stage.verify_glibc_member(path, relative, self.pins)
                path.write_bytes(original)
        relative = "native/libvst_rtld.so"
        path = self.source / relative
        data = bytearray(path.read_bytes())
        at, original, _, _ = stage.GLIBC_PATCHES[relative]
        data[at:at + 4] = original.to_bytes(4, "little")
        path.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "hardening"):
            stage.verify_glibc_member(path, relative, self.pins)

    def test_wrong_architecture_is_refused(self):
        with self.assertRaisesRegex(ValueError, "only aarch64"):
            stage.stage_glibc(self.source, self.libs, self.assets, "x86_64-linux-android")
        path = self.source / "files/Advanced.vst3/Contents/aarch64-linux/Advanced.so"
        data = bytearray(path.read_bytes())
        struct.pack_into("<H", data, 18, 62)
        path.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "architecture"):
            self.stage()

    def test_extra_missing_and_symlink_members_are_refused(self):
        extra = self.source / "files/lib/unapproved.so"
        extra.write_bytes(b"not approved")
        with self.assertRaisesRegex(ValueError, "layout mismatch"):
            self.stage()
        extra.unlink()
        worker = self.source / "files/worker"
        original = worker.read_bytes()
        worker.unlink()
        with self.assertRaisesRegex(ValueError, "layout mismatch"):
            self.stage()
        worker.symlink_to(self.source / "files/lib/libc.so.6")
        with self.assertRaisesRegex(ValueError, "symlinks"):
            self.stage()
        worker.unlink()
        worker.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
