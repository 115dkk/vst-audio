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
import subprocess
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
# Suites the runner must refuse to start, with the reason. None today: processes
# and runtime used ps, kill and /bin/sleep until they were made self-contained.
BLOCKED: dict[str, str] = {}
ANDROID_ABSENT = {"parameter_edit_overflow_keeps_latest_value_and_reports_refresh",
                  "resize_reaches_application_floating_and_embedded"}
ENV = {"VST_AUDIO_WORKER": "${NATIVE}/libvst_audio_worker.so",
       "VST_AUDIO_ADVANCED_VST2": "${NATIVE}/libvst_audio_test_advanced.so",
       "VST_AUDIO_ADVANCED_VST3": "${FILES}/Advanced.vst3",
       "VST_AUDIO_TEST_VST2": "${NATIVE}/libvst_audio_testplugin.so",
       "VST_AUDIO_TEST_VST3": "${FILES}/Matrix.vst3",
       "TMPDIR": "${TMP}", "TMP": "${TMP}", "TEMP": "${TMP}"}


GLIBC_COMMAND = ["${NATIVE}/libvst_rtld.so", "--inhibit-cache", "--library-path",
                 "${FILES}/glibc/lib", "${FILES}/glibc/worker"]
GLIBC_FIXTURES = {
    "VST_AUDIO_TEST_VST2": "${FILES}/glibc/Matrix.vst3/Contents/aarch64-linux/Matrix.so",
    "VST_AUDIO_TEST_VST3": "${FILES}/glibc/Matrix.vst3",
    "VST_AUDIO_ADVANCED_VST2": "${FILES}/glibc/Advanced.vst3/Contents/aarch64-linux/Advanced.so",
    "VST_AUDIO_ADVANCED_VST3": "${FILES}/glibc/Advanced.vst3",
}
# tools/android-glibc/stage.py's exact build-time hardening edits. Verify the
# approved original member digest after reversing ONLY this edit in memory;
# publish the already hardened input unchanged, never the reconstructed image.
GLIBC_PATCHES = {
    "native/libvst_rtld.so": (0x1f498, 0x540009e1, 0x1400004f, "ld-linux-aarch64.so.1"),
    "files/lib/libc.so.6": (0xf1240, 0x54000ac1, 0x14000056, "libc.so.6"),
}
GLIBC_MODULES = ("Matrix.vst3/Contents/aarch64-linux/Matrix.so",
                 "Advanced.vst3/Contents/aarch64-linux/Advanced.so")


def generate_plan(target, source=None, glibc=False):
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
    if glibc:
        if target != "aarch64-linux-android":
            raise ValueError("the pinned glibc payload supports only aarch64-linux-android")
        # Match tools/runtime_tier_tests.py: the complete offline suite and only
        # the native runtime-tier numeric tests, using the same matrix module
        # for both VST2 and VST3. Keep bionic VST_AUDIO_WORKER for Host::new.
        env = dict(ENV, **GLIBC_FIXTURES, VST_AUDIO_RUNTIME="glibc",
                   VST_AUDIO_RUNTIME_WORKER=json.dumps(GLIBC_COMMAND))
        for suite, filters in (("offline", []), ("native", ["runtime_tier_matrix_numeric_audio"])):
            plan.append({"name": f"glibc/{suite}", "exe": f"libtest_{suite}.so",
                         "args": filters + ["--ignored", "--nocapture", "--test-threads=1"],
                         "env": dict(env), "timeoutSeconds": 300})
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


def check_elf(path, machine, executable=False, interpreter=b"/system/bin/linker64"):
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
                if stream.read(length).rstrip(b"\0") != interpreter:
                    raise ValueError(f"unexpected ELF interpreter: {path}")
        if not loads or (executable and not interp):
            raise ValueError(f"missing LOAD or executable interpreter: {path}")


def newest_executable(directory, suite):
    candidates = [p for p in directory.glob(f"{suite}-*")
                  if re.fullmatch(re.escape(suite) + r"-[0-9a-f]+", p.name)
                  and p.is_file() and os.access(p, os.X_OK)]
    if not candidates:
        raise FileNotFoundError(f"no built integration executable for {suite} in {directory}")
    return max(candidates, key=lambda p: p.stat().st_mtime_ns)


def verify_glibc_member(path, relative, pins):
    data = path.read_bytes()
    if relative in GLIBC_PATCHES:
        at, original, hardened, member = GLIBC_PATCHES[relative]
        if data[at:at + 4] != hardened.to_bytes(4, "little"):
            raise ValueError(f"{relative}: missing pinned permission-retry hardening")
        data = data[:at] + original.to_bytes(4, "little") + data[at + 4:]
        expected = pins["glibc_deb"]["members"][member]
    elif relative == "files/lib/libgcc_s.so.1":
        expected = pins["libgcc_s"]["member_sha256"]
    else:
        raise ValueError(f"not a pinned member: {relative}")
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"{relative}: unexpected SHA-256; refusing glibc payload")


def stage_glibc(source, libs, assets, target):
    if target != "aarch64-linux-android":
        raise ValueError("the pinned glibc payload supports only aarch64-linux-android")
    source = Path(source)
    expected = {"native/libvst_rtld.so", "files/worker", "files/lib/libc.so.6",
                "files/lib/libgcc_s.so.1", *("files/" + p for p in GLIBC_MODULES)}
    found = set()
    for path in source.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"glibc payload symlinks are not supported: {path}")
        if path.is_file():
            found.add(path.relative_to(source).as_posix())
    if found != expected:
        raise ValueError(f"glibc layout mismatch: missing={sorted(expected - found)}, extra={sorted(found - expected)}")
    pins = json.loads((ROOT / "tools/android-glibc/pins.json").read_text())
    for relative in sorted(expected):
        native = relative == "native/libvst_rtld.so"
        destination = libs / "libvst_rtld.so" if native else assets / "glibc" / relative.removeprefix("files/")
        copy_stable(source / relative, destination)
        # libc's nominal interpreter is not executed; it is mapped by our rtld.
        interpreter = (b"/data/data/com.termux/files/usr/glibc/lib/ld-linux-aarch64.so.1"
                       if relative == "files/lib/libc.so.6" else b"/lib/ld-linux-aarch64.so.1")
        check_elf(destination, TARGETS[target][1], relative == "files/worker", interpreter)
        if relative in GLIBC_PATCHES or relative == "files/lib/libgcc_s.so.1":
            verify_glibc_member(destination, relative, pins)
        if relative.removeprefix("files/") in GLIBC_MODULES:
            # Strip only a staged copy of our two fixture modules. The pinned
            # loader, libraries and pre-stripped worker stay byte-identical.
            subprocess.run(["llvm-strip", "-s", str(destination)], check=True)
            check_elf(destination, TARGETS[target][1], interpreter=interpreter)
        destination.chmod(0o500 if native else 0o400)


def stage(target, profile="debug", glibc=None):
    abi, machine, folder = TARGETS[target]
    directory = target_directory(target) / profile
    main = HERE / "app/src/main"
    # Remove the completion marker first: a failed stage must never build a stale APK.
    marker = HERE / "staged.properties"
    marker.unlink(missing_ok=True)
    plan = generate_plan(target, glibc=glibc is not None)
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
        if glibc is not None:
            stage_glibc(glibc, libs, assets, target)
        (assets / "plan.json").write_text(json.dumps(plan, indent=2) + "\n")
        # These directories are generated outputs only, never source files.
        for name in ("jniLibs", "assets"):
            destination = main / name
            if destination.exists():
                shutil.rmtree(destination)
            shutil.move(str(temporary / name), destination)
        marker.write_text(f"abi={abi}\ntarget={target}\nprofile={profile}\nglibc={str(glibc is not None).lower()}\n")
    print(f"Staged {len(plan)} invocations / {len(SUITES)} suites for {target} ({abi})")
    for suite, reason in BLOCKED.items():
        print(f"BLOCKED at run time: {suite}: {reason}")
    for entry in plan:
        print(entry["name"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--profile", default="debug", choices=("debug", "release"))
    parser.add_argument("--glibc", type=Path, help="verified android-glibc staging directory with both fixture bundles")
    options = parser.parse_args()
    stage(options.target, options.profile, options.glibc)
