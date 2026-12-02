#!/usr/bin/env python3
"""Build and measure planned foreign-runtime workers from Android/Termux.

Builds run in the repository's Ubuntu proot. Android test executables run
natively from Termux because proot changes process and descriptor behavior.
This is a measuring tool: test and build failures are reported, but its exit
status remains zero after valid argument parsing.
"""

import argparse
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
CONTAINER_ROOT = (
    Path(os.environ.get("PREFIX", "/data/data/com.termux/files/usr"))
    / "var/lib/proot-distro/containers/ubuntu/rootfs"
)


def container_target_directory() -> Path:
    configured = os.environ.get("CARGO_TARGET_DIR")
    if configured:
        directory = Path(configured)
        return directory if directory.is_absolute() else ROOT / directory
    return Path("/root/cargo-target") / ROOT.name


def termux_path(container_path: Path) -> Path:
    if container_path.is_relative_to("/data/data") or container_path.is_relative_to("/sdcard"):
        return container_path
    return CONTAINER_ROOT / container_path.relative_to("/")


CONTAINER_TARGET = container_target_directory()
TERMUX_TARGET = termux_path(CONTAINER_TARGET)
FALLBACK_TOTAL = 9


def arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tier", required=True, choices=("glibc", "windows"))
    parser.add_argument("--host-target", required=True)
    parser.add_argument(
        "--worker-command",
        help="JSON array containing the program followed by prefix arguments",
    )
    options = parser.parse_args()
    if "android" not in options.host_target:
        parser.error("--host-target must be an Android target")
    if options.worker_command is not None:
        try:
            command = json.loads(options.worker_command)
        except json.JSONDecodeError as error:
            parser.error(f"--worker-command is not valid JSON: {error}")
        if (
            not isinstance(command, list)
            or not command
            or not all(isinstance(value, str) for value in command)
            or not command[0]
        ):
            parser.error("--worker-command must be a nonempty JSON string array")
        options.worker_command = command
    return options


def ubuntu_runner() -> Path:
    configured = os.environ.get("VST_AUDIO_UBUNTU_RUN")
    runner = Path(configured) if configured else Path.home() / ".local/bin/ubuntu-run"
    if not runner.is_file():
        raise RuntimeError(f"Ubuntu runner is missing: {runner}")
    return runner


def android_exports() -> str:
    ndk_root = os.environ.get("ANDROID_NDK_ROOT")
    if ndk_root is None:
        ndks = sorted((Path.home() / "qt-android/sdk/ndk").glob("*"))
        if not ndks:
            raise RuntimeError("Android NDK is missing under ~/qt-android/sdk/ndk")
        ndk_root = str(ndks[-1])
    binary = Path(ndk_root) / "toolchains/llvm/prebuilt/linux-x86_64/bin"
    compiler = binary / "aarch64-linux-android30-clang"
    if not compiler.is_file():
        raise RuntimeError(f"Android NDK compiler is missing: {compiler}")
    exports = {
        "ANDROID_NDK_ROOT": ndk_root,
        "ANDROID_NDK_HOME": ndk_root,
        "CC_aarch64_linux_android": str(compiler),
        "CXX_aarch64_linux_android": str(compiler) + "++",
        "AR_aarch64_linux_android": str(binary / "llvm-ar"),
        "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER": str(compiler),
        "CARGO_TARGET_DIR": str(CONTAINER_TARGET),
        "TMPDIR": "/tmp",
    }
    return " ".join(f"export {key}={shlex.quote(value)};" for key, value in exports.items())


def container(command: list[str], *, capture: bool = False) -> subprocess.CompletedProcess[str]:
    shell = (
        f"cd {shlex.quote(str(ROOT))} && {android_exports()} "
        + shlex.join(command)
    )
    return subprocess.run(
        [str(ubuntu_runner()), "bash", "-c", shell],
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.PIPE if capture else None,
        check=False,
    )


def require_foreign_toolchain(target: str) -> None:
    installed = container(["rustup", "target", "list", "--installed"], capture=True)
    if installed.returncode != 0:
        raise RuntimeError(first_failure(installed, "could not query installed Rust targets"))
    if target not in installed.stdout.splitlines():
        raise RuntimeError(f"Rust target {target} is not installed in the container")
    if "windows-gnu" in target:
        linker = container(["bash", "-c", "command -v x86_64-w64-mingw32-gcc"], capture=True)
        if linker.returncode != 0 or not linker.stdout.strip():
            raise RuntimeError("MinGW linker x86_64-w64-mingw32-gcc is missing in the container")


def first_failure(result: subprocess.CompletedProcess[str], fallback: str) -> str:
    lines = (result.stderr + "\n" + result.stdout).splitlines()
    preferred = [
        line.strip()
        for line in lines
        if "error:" in line.lower() or "not installed" in line.lower() or "missing" in line.lower()
    ]
    candidates = preferred or [line.strip() for line in lines if line.strip()]
    return candidates[-1] if candidates else fallback


def target_paths(tier: str) -> tuple[str, str, str, str, str]:
    if tier == "glibc":
        return (
            "aarch64-unknown-linux-gnu",
            "aarch64-linux",
            "vst-audio-worker",
            "libvst_audio_testplugin.so",
            "libvst_audio_test_advanced.so",
        )
    return (
        "x86_64-pc-windows-gnu",
        "x86_64-win",
        "vst-audio-worker.exe",
        "vst_audio_testplugin.dll",
        "vst_audio_test_advanced.dll",
    )


def build_foreign(tier: str) -> tuple[Path, Path, Path, Path]:
    target, folder, worker_name, fixture_name, advanced_name = target_paths(tier)
    require_foreign_toolchain(target)
    result = container(
        [
            "cargo",
            "build",
            "--locked",
            "--target",
            target,
            "-p",
            "vst-audio-worker",
            "-p",
            "vst-audio-testplugin",
            "-p",
            "vst-audio-test-advanced",
        ],
        capture=True,
    )
    if result.returncode != 0:
        raise RuntimeError(first_failure(result, f"foreign {tier} worker or fixture did not build"))
    output = TERMUX_TARGET / target / "debug"
    worker = output / worker_name
    fixture = output / fixture_name
    advanced = output / advanced_name
    missing = [path for path in (worker, fixture, advanced) if not path.is_file()]
    if missing:
        raise RuntimeError("foreign build omitted " + ", ".join(map(str, missing)))
    # The glibc test models APK nativeLibraryDir and filesDir. Do not load a
    # plugin from an executable Cargo artifact outside the staged filesDir.
    layout = (ROOT / "target/android-glibc/files" if tier == "glibc"
              else output / "runtime-tier-fixtures" / tier)
    matrix = layout / "Matrix.vst3"
    matrix_binary = matrix / "Contents" / folder / ("Matrix.vst3" if tier == "windows" else "Matrix.so")
    advanced_bundle = layout / "Advanced.vst3"
    advanced_binary = advanced_bundle / "Contents" / folder / (
        "Advanced.vst3" if tier == "windows" else "Advanced.so"
    )
    matrix_binary.parent.mkdir(parents=True, exist_ok=True)
    advanced_binary.parent.mkdir(parents=True, exist_ok=True)
    if tier == "glibc":
        from fixtures import copy_fresh
        for source, binary in ((fixture, matrix_binary), (advanced, advanced_binary)):
            copy_fresh(source, binary)  # replace even a previously read-only fixture
            binary.chmod(0o400)
        # The matrix module exports both VST entry points.
        return worker, matrix_binary, matrix, advanced_bundle
    shutil.copyfile(fixture, matrix_binary)
    shutil.copyfile(advanced, advanced_binary)
    return worker, fixture, matrix, advanced_bundle


def build_android_tests(target: str) -> tuple[Path, Path, Path]:
    worker = container(
        ["cargo", "build", "--locked", "--target", target, "-p", "vst-audio-worker"],
        capture=True,
    )
    if worker.returncode != 0:
        raise RuntimeError(first_failure(worker, "Android worker did not build"))
    tests = container(
        [
            "cargo",
            "test",
            "--locked",
            "--target",
            target,
            "-p",
            "vst-audio",
            "--test",
            "offline",
            "--test",
            "native",
            "--no-run",
            "--message-format=json",
        ],
        capture=True,
    )
    if tests.returncode != 0:
        raise RuntimeError(first_failure(tests, "Android host-side tests did not build"))
    executables: dict[str, Path] = {}
    for line in tests.stdout.splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") != "compiler-artifact" or not message.get("executable"):
            continue
        target_name = message.get("target", {}).get("name")
        if target_name in ("offline", "native"):
            path = Path(message["executable"])
            try:
                relative = path.relative_to(CONTAINER_TARGET)
            except ValueError:
                raise RuntimeError(f"unexpected container test path: {path}") from None
            executables[target_name] = TERMUX_TARGET / relative
    missing = [name for name in ("offline", "native") if name not in executables]
    if missing:
        raise RuntimeError("Cargo did not report Android test executables: " + ", ".join(missing))
    android_worker = TERMUX_TARGET / target / "debug/vst-audio-worker"
    if not android_worker.is_file():
        raise RuntimeError(f"Android worker is missing: {android_worker}")
    return android_worker, executables["offline"], executables["native"]


def listed_count(binary: Path, test_filter: str | None) -> int:
    command = [str(binary)]
    if test_filter:
        command.append(test_filter)
    command.extend(["--ignored", "--list"])
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if result.returncode != 0:
        return 0
    return sum(line.rstrip().endswith(": test") for line in result.stdout.splitlines())


def run_test(binary: Path, environment: dict[str, str], test_filter: str | None) -> tuple[int, int, str, float | None]:
    command = [str(binary)]
    if test_filter:
        command.append(test_filter)
    command.extend(["--ignored", "--nocapture", "--test-threads=1"])
    result = subprocess.run(
        command,
        env=environment,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    sys.stdout.write(result.stdout)
    summaries = re.findall(r"test result: .*?([0-9]+) passed; ([0-9]+) failed;", result.stdout)
    passed = sum(int(match[0]) for match in summaries)
    failed = sum(int(match[1]) for match in summaries)
    factor = None
    measured = re.search(r"RUNTIME_TIER_PROCESS_SECONDS ([0-9]+(?:\.[0-9]+)?)", result.stdout)
    if measured:
        factor = float(measured.group(1)) / 10.0
    reason = ""
    if result.returncode != 0:
        for line in result.stdout.splitlines():
            if "spawn worker:" in line or "plugin needs a " in line or "panicked at" in line:
                reason = line.strip()
                if "spawn worker:" in line or "plugin needs a " in line:
                    break
        if not reason:
            reason = f"{binary.name} exited with status {result.returncode}"
    return passed, failed, reason, factor


def measure(options: argparse.Namespace) -> tuple[int, int, float | None, str]:
    worker, fixture, vst3, advanced = build_foreign(options.tier)
    android_worker, offline, native = build_android_tests(options.host_target)
    command = options.worker_command or [str(worker)]
    environment = dict(
        os.environ,
        VST_AUDIO_WORKER=str(android_worker),
        VST_AUDIO_TEST_VST2=str(fixture),
        VST_AUDIO_TEST_VST3=str(vst3),
        VST_AUDIO_ADVANCED_VST3=str(advanced),
        VST_AUDIO_RUNTIME=options.tier,
        VST_AUDIO_RUNTIME_WORKER=json.dumps(command),
    )
    offline_total = listed_count(offline, None)
    native_filter = "runtime_tier_matrix_numeric_audio"
    native_total = listed_count(native, native_filter)
    total = offline_total + native_total
    if total == 0:
        total = FALLBACK_TOTAL
    passed = 0
    reasons = []
    factor = None
    for binary, test_filter in ((offline, None), (native, native_filter)):
        run_passed, _failed, reason, measured = run_test(binary, environment, test_filter)
        passed += run_passed
        if reason:
            reasons.append(reason)
        if measured is not None:
            factor = measured
    return passed, total, factor, reasons[0] if reasons else ""


def main() -> int:
    options = arguments()
    try:
        passed, total, factor, reason = measure(options)
    except Exception as error:  # measurement failures are data, not a gate
        passed, total, factor, reason = 0, FALLBACK_TOTAL, None, str(error)
    if reason:
        print("FAILURE " + " ".join(reason.split()))
    print(f"PASSED {passed}/{total}")
    print("REALTIME_FACTOR n/a" if factor is None else f"REALTIME_FACTOR {factor:.9f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
