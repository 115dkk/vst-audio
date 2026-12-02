#!/usr/bin/env python3
"""Pack the existing Android Cargo outputs; never invoke Cargo or a test binary."""
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGETS = {"aarch64-linux-android": ("arm64-v8a", 183, "aarch64-android"),
           "x86_64-linux-android": ("x86_64", 62, "x86_64-android")}
# The native integration suites listed in docs/support.md, not workspace unit
# tests, worker-sys tests, C ABI tests, editor or optional desktop sandbox tests.
SUITES = {"offline", "native", "processes", "load_task", "latency", "supervision",
          "runtime", "application", "features", "long_callbacks", "stress",
          "scheduling", "vst3_hardening", "vst2_hardening"}
BLOCKED = {
    "processes": "uses ps, /system/bin/kill and a fixture executing /bin/sleep",
    "runtime": "uses external kill; a missing kill even produces a false pass",
}
ANDROID_ABSENT = {"parameter_edit_overflow_keeps_latest_value_and_reports_refresh",
                  "resize_reaches_application_floating_and_embedded"}
ENV = {"VST_AUDIO_WORKER": "${NATIVE}/libvst_audio_worker.so",
       "VST_AUDIO_ADVANCED_VST2": "${NATIVE}/libvst_audio_test_advanced.so",
       "VST_AUDIO_ADVANCED_VST3": "${FILES}/Advanced.vst3",
       "VST_AUDIO_TEST_VST2": "${NATIVE}/libvst_audio_testplugin.so",
       "VST_AUDIO_TEST_VST3": "${FILES}/Matrix.vst3",
       "TMPDIR": "${TMP}", "TMP": "${TMP}", "TEMP": "${TMP}"}


def generate_plan(target, source=None):
    """Evaluate only native_tests.py's invocation block, with a recording run.

    The source is trusted checkout code, not APK input. No imports, Cargo,
    fixture preparation, image conversion or inherited host environment run.
    Unknown new script constructs fail rather than silently change coverage.
    """
    if target not in TARGETS:
        raise ValueError(f"unsupported Android target: {target}")
    source = source or ROOT / "tools/native_tests.py"
    tree = ast.parse(source.read_text(), filename=str(source))
    calls = []
    nodes = []
    recording = False
    for node in tree.body:
        if isinstance(node, ast.Expr) and isinstance(node.value, ast.Call) and \
                isinstance(node.value.func, ast.Name) and node.value.func.id == "run":
            recording = True
        if recording and isinstance(node, (ast.Import, ast.ImportFrom)):
            break  # editor capture conversion follows the invocation block
        if recording:
            nodes.append(node)
    if not nodes:
        raise ValueError("native_tests.py has no invocation block")
    scope = {"__builtins__": {"dict": dict, "str": str, "print": lambda *a: None},
             "TARGET": target, "env": dict(ENV),
             "run": lambda *args, env=None: calls.append((args, dict(env)))}
    exec(compile(ast.Module(body=nodes, type_ignores=[]), str(source), "exec"), scope)
    plan = []
    for command, env in calls:
        if command[:2] != ("cargo", "test") or command[command.index("-p") + 1] != "vst-audio":
            continue
        suite_index = command.index("--test") + 1
        suite = command[suite_index]
        if suite not in SUITES:
            raise ValueError(f"unaudited Android suite: {suite}")
        separator = command.index("--")
        filters = list(command[suite_index + 1:separator])
        if any(value in ANDROID_ABSENT for value in filters):
            continue  # these entire tests are cfg(not(target_os = "android"))
        args = filters + list(command[separator + 1:])
        modes = {key: value for key, value in env.items() if key not in ENV}
        name = suite + ("/" + filters[0] if filters else "")
        if modes:
            name += "/" + ",".join(f"{key}={value}" for key, value in modes.items())
        plan.append({"name": name, "exe": f"libtest_{suite}.so", "args": args,
                     "env": env, "timeoutSeconds": 300})
    if {entry["exe"] for entry in plan} != {f"libtest_{s}.so" for s in SUITES}:
        raise ValueError("Android suite coverage changed; audit native_tests.py")
    return plan


def target_directory(target):
    # Match tools/fixtures.py: CARGO_TARGET_DIR, otherwise workspace/target.
    return Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / target


def signature(path):
    s = path.stat()
    return s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def copy_stable(source, destination):
    """Concurrent Cargo rebuilds must not leave torn files in an APK."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    for attempt in range(5):
        try:
            before = signature(source)
            shutil.copyfile(source, destination)
            with destination.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").digest()
            with source.open("rb") as stream:
                same = hashlib.file_digest(stream, "sha256").digest() == digest
            if before == signature(source) and same and destination.stat().st_size:
                return
        except (FileNotFoundError, OSError):
            if attempt == 4:
                raise
        time.sleep(0.1 * (attempt + 1))
    raise RuntimeError(f"payload still changing after five copies: {source}")


def check_elf(path, machine, executable=False):
    with path.open("rb") as stream:
        header = stream.read(64)
        if len(header) != 64 or header[:6] != b"\x7fELF\x02\x01":
            raise ValueError(f"not a little-endian ELF64 payload: {path}")
        if struct.unpack_from("<H", header, 18)[0] != machine:
            raise ValueError(f"ELF architecture does not match --target: {path}")
        offset = struct.unpack_from("<Q", header, 32)[0]
        size, count = struct.unpack_from("<HH", header, 54)
        interp = False
        loads = 0
        for i in range(count):
            stream.seek(offset + i * size)
            p = stream.read(56)
            if len(p) != 56:
                raise ValueError(f"truncated program header: {path}")
            kind = struct.unpack_from("<I", p)[0]
            if kind == 1:
                loads += 1
                alignment = struct.unpack_from("<Q", p, 48)[0]
                if alignment < 0x4000:
                    raise ValueError(f"LOAD alignment below 16 KiB: {path}")
            if kind == 3:
                interp = True
                at, length = struct.unpack_from("<Q", p, 8)[0], struct.unpack_from("<Q", p, 32)[0]
                stream.seek(at)
                if stream.read(length).rstrip(b"\0") != b"/system/bin/linker64":
                    raise ValueError(f"not an Android executable interpreter: {path}")
        if not loads or (executable and not interp):
            raise ValueError(f"missing LOAD or executable interpreter: {path}")


def newest_executable(directory, suite):
    candidates = [p for p in directory.glob(f"{suite}-*")
                  if re.fullmatch(re.escape(suite) + r"-[0-9a-f]+", p.name)
                  and p.is_file() and os.access(p, os.X_OK)]
    if not candidates:
        raise FileNotFoundError(f"no built integration executable for {suite} in {directory}")
    return max(candidates, key=lambda p: p.stat().st_mtime_ns)


def stage(target, profile="debug"):
    abi, machine, folder = TARGETS[target]
    directory = target_directory(target) / profile
    plan = generate_plan(target)
    main = HERE / "app/src/main"
    # Remove the completion marker first: a failed stage must never build a stale APK.
    marker = HERE / "staged.properties"
    marker.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix=".stage-", dir=HERE) as temporary:
        temporary = Path(temporary)
        libs = temporary / "jniLibs" / abi
        for name, source in {
            "libvst_audio_worker.so": directory / "vst-audio-worker",
            "libvst_audio_testplugin.so": directory / "libvst_audio_testplugin.so",
            "libvst_audio_test_advanced.so": directory / "libvst_audio_test_advanced.so",
            **{f"libtest_{suite}.so": newest_executable(directory / "deps", suite)
               for suite in sorted(SUITES)},
        }.items():
            destination = libs / name
            copy_stable(source, destination)
            check_elf(destination, machine, name.startswith("libtest_") or name == "libvst_audio_worker.so")
            destination.chmod(0o755)
        assets = temporary / "assets"
        for bundle in ("Matrix", "Advanced"):
            source = directory / "native-fixtures" / f"{bundle}.vst3"
            expected = source / "Contents" / folder / f"{bundle}.so"
            if not expected.is_file():
                raise FileNotFoundError(f"missing Android fixture bundle: {expected}")
            for path in sorted(source.rglob("*")):
                if path.is_symlink():
                    raise ValueError(f"fixture symlink is not supported: {path}")
                if path.is_file():
                    dest = assets / "fixtures" / source.name / path.relative_to(source)
                    copy_stable(path, dest)
                    if dest.suffix == ".so":
                        check_elf(dest, machine)
        (assets / "plan.json").write_text(json.dumps(plan, indent=2) + "\n")
        # These directories are generated outputs only, never source files.
        for name in ("jniLibs", "assets"):
            destination = main / name
            if destination.exists():
                shutil.rmtree(destination)
            shutil.move(str(temporary / name), destination)
        marker.write_text(f"abi={abi}\ntarget={target}\nprofile={profile}\n")
    print(f"Staged {len(plan)} invocations / {len(SUITES)} suites for {target} ({abi})")
    for suite, reason in BLOCKED.items():
        print(f"BLOCKED at run time: {suite}: {reason}")
    for entry in plan:
        print(entry["name"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--profile", default="debug", choices=("debug", "release"))
    options = parser.parse_args()
    stage(options.target, options.profile)
