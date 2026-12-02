"""Build native fixtures and run the ignored C ABI integration tests."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from fixtures import prepare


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


if __name__ == "__main__":
    main()
