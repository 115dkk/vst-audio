"""Build native fixtures and run the ignored C ABI integration tests."""
import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from fixtures import prepare, target_directory, target_platform


def check_header():
    translation_unit = '#include "vst_audio.h"\n'
    checks = []
    for command, standard, language, label in (
        ("cc", "c99", "c", "C99"),
        ("c++", "c++17", "c++", "C++17"),
    ):
        compiler = shutil.which(command)
        if compiler is None:
            checks.append(f"{label} skipped")
            continue
        subprocess.run(
            [
                compiler,
                f"-std={standard}",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-fsyntax-only",
                "-x",
                language,
                "-I",
                str(HERE / "include"),
                "-",
            ],
            cwd=ROOT,
            input=translation_unit,
            text=True,
            check=True,
        )
        checks.append(f"{label} ran")
    print(f"header syntax checks: {', '.join(checks)}")


def build_sigpipe_probe(target=None):
    target = target or os.environ.get("CARGO_BUILD_TARGET")
    if target_platform(target) not in ("linux", "android"):
        print("SIGPIPE probe skipped: process/syscall observation requires "
              "Linux or Android /proc")
        return None
    compiler = os.environ.get("CC_" + target.replace("-", "_")) if target else None
    compiler = shlex.split(compiler or os.environ.get("CC", "cc"))
    # This crate is a workspace of its own: without CARGO_TARGET_DIR its
    # library is under bindings/ffi/target, not under the root's target.
    directory = target_directory(target, HERE) / "debug"
    executable = directory / "ffi-sigpipe"
    subprocess.run(
        [
            *compiler,
            "-std=c99",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pedantic",
            "-I",
            str(HERE / "include"),
            str(HERE / "tests" / "sigpipe.c"),
            "-L",
            str(directory / "deps"),
            "-Wl,-rpath," + str(directory / "deps"),
            "-lvst_audio_ffi",
            "-pthread",
            "-o",
            str(executable),
        ],
        cwd=ROOT,
        check=True,
    )
    return executable


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--target")
    target = parser.parse_args().target
    check_header()
    worker, vst2, vst3 = prepare(target)
    environment = dict(
        os.environ,
        VST_AUDIO_WORKER=str(worker),
        VST_AUDIO_TEST_VST2=str(vst2),
        VST_AUDIO_TEST_VST3=str(vst3),
    )
    subprocess.run(
        [
            "cargo",
            "test",
            *(["--target", target] if target else []),
            "--locked",
            "--manifest-path",
            HERE / "Cargo.toml",
            "--",
            # The fixture tests are marked ignored; the header drift tests are
            # not, and this is the only place the gate runs this crate's tests.
            "--include-ignored",
            "--test-threads=1",
        ],
        cwd=ROOT,
        env=environment,
        check=True,
    )
    probe = build_sigpipe_probe(target)
    if probe is not None:
        subprocess.run([str(probe)], cwd=ROOT, env=environment, check=True, timeout=180)


if __name__ == "__main__":
    main()
