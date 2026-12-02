# Extended verification

The native matrix runs a repeated recovery test for each format. It varies
callback lengths through 1, 7, 37, 83, 129 and 256 samples, injects four worker
crashes, and requires four complete generation changes while a second plugin
continues producing numerically correct samples. At least 400 healthy callbacks
per format must pass, and at least 90% of measured healthy-peer callbacks must be
processed rather than use fallback. A separate native test runs real-time-paced
480-frame callbacks over a 128-frame quantum after warm-up, requires at least 95%
processed callbacks with numeric output, and verifies that 481 frames are refused
without disturbing following calls. The callback allocator guard covers both
instances, including endpoint handover and retirement. The wall-clock deadline
bounds hangs; hosted scheduling latency is not a hardware audio benchmark.

`python3 tools/fuzz_tests.py` runs two coverage-guided libFuzzer targets for
120 seconds each, using cargo-fuzz 0.13.2 and nightly-2026-10-20:

- `control`: framed control parsing, streaming reads, canonical re-encoding and
  VST3 state-envelope bounds.
- `ring`: mutated shared-memory headers and event packets, including mutation
  after geometry validation, with safe atomic storage.

Crashing public-input cases are retained under `fuzz/artifacts`; reports record
the actual execution count. Fuzzing time is configurable with
`VST_AUDIO_FUZZ_SECONDS`. A bounded successful run is evidence for those inputs,
not a proof that all possible malformed inputs are safe.

`python3 tools/asan_tests.py` builds the worker, fixture libraries and native
tests with AddressSanitizer and leak detection on Linux. The sanitizer runtime
is exported from the worker so instrumented `dlopen` plugins resolve the same
runtime. Normal native tests, crash/hang scenarios, editor operations, f64/MIDI,
recovery and stress all execute with instrumentation. Any sanitizer finding
fails the job, including a finding from a worker whose death the isolation test
otherwise expected. `VST_AUDIO_ASAN_TARGET` selects the sanitizer Cargo target
directory when present; the default is `target/asan`. External plugin binaries
are not sanitizer artifacts.

Setting `VST_AUDIO_TRACE` to any value enables worker control tracing on stderr;
its value is not parsed, so `VST_AUDIO_TRACE=0` also enables tracing. Tracing is
for diagnostics and can be combined with native or sanitizer runs.

Both lanes run on every CI push and pull request. The regular four-target jobs
continue to compile and execute with the consumer's stable Rust toolchain.

## Android application-sandbox harness

`tools/android-harness` packages the existing Android integration executables
into a debug APK (`dev.vstaudio.harness`, minSdk 30, targetSdk/compileSdk 36).
Unlike the targetSdk-28 Termux runs, this tests execution from the APK's extracted
`nativeLibraryDir` under a modern application's SELinux/seccomp restrictions.
VST2 fixtures stay there; VST3 bundles are freshly extracted into app files to
test loading a user-imported native plugin. It does not request the optional
vst-audio desktop sandbox, audio hardware, network or storage permissions.

Build the worker, both fixture libraries, fixture bundles and integration tests
for the desired Rust target first, using the project's Android build setup.
Staging does **not** invoke Cargo or build missing files. Select
`x86_64-linux-android` for an x86_64 emulator or `aarch64-linux-android` for an
arm64 phone; the staged target also sets Gradle's only ABI filter. From the
checkout root (replace the example Cargo output directory):

```sh
CARGO_TARGET_DIR=/path/to/cargo-target python3 tools/android-harness/stage.py \
  --target aarch64-linux-android
python3 -m unittest discover -s tools/android-harness -v
cd tools/android-harness
./gradlew --no-daemon :app:testDebugUnitTest :app:assembleDebug
```

`--profile debug` is the default; `--profile release` selects release Cargo
outputs but still produces a debug APK. The stager follows `tools/fixtures.py`'s
`CARGO_TARGET_DIR` convention, selects each suite's newest hashed executable,
retries files modified during copying, checks Android ELF architecture and
16 KiB LOAD alignment, and removes the completion marker on failure. Payload,
plan, ABI marker and build outputs are gitignored. An unstaged build fails with
a staging instruction. Stage and Gradle must not run concurrently.

Optional environment variables (or Gradle `-P` properties) `HARNESS_KEYSTORE`,
`HARNESS_STORE_PASSWORD`, `HARNESS_KEY_PASSWORD` and `HARNESS_KEY_ALIAS` select a
local debug key; the alias defaults to `androiddebugkey`. Without a keystore
path AGP uses its normal debug key. No key or machine-specific path is included
in this project. There are no app/test framework dependencies beyond Kotlin's
standard library; the unit-test task invokes assertion-based JVM tests.

Install and run the instrumentation from a host with adb. No `-e` arguments are
needed or honored; the APK accepts no commands, paths, filters or environment
from callers.

```sh
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb shell am instrument -w dev.vstaudio.harness/.PlanInstrumentation > instrument.txt
adb shell run-as dev.vstaudio.harness cat files/vst-audio-harness-report.txt > report.txt
```

The runner reports each invocation with `sendStatus` and finishes its report
with `HARNESS PASSED n/N`. Success requires `N > 0`, `n == N`, the final
`INSTRUMENTATION_RESULT: passed=true` and `INSTRUMENTATION_CODE: -1`
(`Activity.RESULT_OK`). Android's `am instrument` shell exit status alone is
**not** a test result. For example, after the command above:

```sh
python3 - instrument.txt <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
summary = re.findall(r"^INSTRUMENTATION_RESULT: summary=HARNESS PASSED (\d+)/(\d+)\r?$", text, re.M)
ok = (len(summary) == 1 and int(summary[0][0]) > 0
      and summary[0][0] == summary[0][1]
      and re.search(r"^INSTRUMENTATION_RESULT: passed=true\r?$", text, re.M)
      and re.search(r"^INSTRUMENTATION_CODE: -1\r?$", text, re.M))
sys.exit(0 if ok else 1)
PY
```

The launcher activity's state/call wiring runs the same plan and exports the
full report through `MediaStore.Downloads`, replacing this installation's
previous `vst-audio-harness-report.txt` without a storage permission. **The
screen owner's Run button and monospace TextView still need to be connected in
`MainActivity.onCreate`/`render`; this APK currently has no usable button UI.**
Once connected, keep the activity visible and tap Run; its wiring keeps the
screen on during the run. No foreground service or wake-lock permission is used.

The plan derives arguments, skips and fixture modes from `tools/native_tests.py`.
It contains 22 invocations over 14 integration suites. Two separate editor-only
invocations compiled out on Android (the application edit flood and VST2 resize)
are omitted, as are worker-sys, embedding, desktop sandbox and third-party suites.
An exit code of zero with zero selected Rust tests is not counted as a pass.
`processes` and `runtime` remain in the denominator but are **blocked failures**,
not executed: they invoke external `ps`/`kill`, and the process fixture invokes
`/bin/sleep`. Running these would violate the APK-native-only execution contract;
`runtime` also falsely treats failure to launch `kill` as proof of worker death.
Rust-side replacements for those commands are required before 22/22 is possible.

Each invocation has a 300-second deadline. Output goes directly to a private
file; only the final 64 KiB is read into memory per entry. The complete report
streams these files and records exit values, timeout flags and durations.
Java's exit value does not distinguish a signal's conventional `128 + signal`
encoding from an explicit exit with that number. Cleanup tracks same-UID `/proc`
identities and APK executable names (including reparented workers), sends
SIGSTOP, rescans until the descendants are stopped, then sends SIGKILL and reaps
the direct Java child. It checks PID start times before signaling and never
executes a shell or a kill utility. Procfs or cleanup failures fail the run;
cleanup failures stop further invocations. This is for the fixed trusted test
payload, not containment of arbitrary hostile daemons. The APK opens no sockets.

**Verified:** Python plan/staging tests, JVM parsing/substitution/result tests,
the arm64 debug APK build, package metadata and payload entries, and 16 KiB ELF
LOAD alignment. On an SM-S948N (Android 17, SDK 37) the APK was installed over
adb and `am instrument` ran the plan: `HARNESS PASSED 20/22`, the two failures
being the blocked `processes` and `runtime` entries (2026-12-02). The first
device run found a defect the JVM tests could not: Android's ICU regular
expressions reject an unescaped closing brace that desktop Java accepts.
**Not verified:** procfs-based timeout cleanup (no entry timed out), the Run
button and MediaStore export, the x86_64 payload and emulator execution. The
two blocked suites are unfinished work, not passing coverage.
