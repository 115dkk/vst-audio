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

To include the experimental glibc tier, first prepare the fixed runtime with
[`tools/android-glibc`](../tools/android-glibc/README.md) and its two glibc fixture
bundles, then add the build-time `--glibc` option. The input directory must hold
`native/libvst_rtld.so` and `files/{worker,lib/libc.so.6,lib/libgcc_s.so.1}` plus
`files/Matrix.vst3` and `files/Advanced.vst3`. Only the pinned arm64 runtime is
supported; an x86_64 target or mismatched ELF architecture is rejected.

```sh
CARGO_TARGET_DIR=/path/to/cargo-target python3 -I tools/android-harness/stage.py \
  --target aarch64-linux-android --glibc /path/to/android-glibc
```

The stager verifies all three third-party members against
`tools/android-glibc/pins.json`. For the loader and libc it requires the exact
permission-retry hardening from that tool, reverses that one instruction only
in memory, then checks the original pinned member digest. It copies the
hardened inputs unchanged. Only copies of the two workspace fixture modules
are stripped with `llvm-strip -s`; worker, loader, libc and libgcc remain
byte-identical. Unexpected files and symlinks are rejected. See the glibc tool's
README for provenance, licences and corresponding-source requirements; this
local measurement APK is not a completed distributor licence/source bundle.

The APK extracts the glibc assets into `${FILES}/glibc` as mode 0400 files,
including the worker and fixture modules. Only `libvst_rtld.so`, installed in
`nativeLibraryDir`, is executed. It maps the worker in its own process with
`--inhibit-cache --library-path <private-glibc-lib> <private-worker>`; it is not
a shell or an arbitrary command facility. The packed JSON-valued
`VST_AUDIO_RUNTIME_WORKER` is validated against that exact five-element command
before substitution. Paths containing a quote, backslash or control character
are rejected so they cannot alter the JSON. No `LD_*` environment is inherited.

When refreshing Cargo outputs, confirm the staged `libtest_native.so` lists
both `runtime_tier_matrix_numeric_audio` tests and `libtest_offline.so` lists
`runtime_tier_realtime_factor_10_seconds` with `--list --ignored` on a matching
Android host. Listing does not execute the tests. Old executables may otherwise
omit this coverage; the runner rejects a zero-test result and a glibc offline
success without a timing measurement.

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
with `HARNESS PASSED n/N` followed by `HARNESS GLIBC PASSED n/N`. Counts are
**plan invocations**, not individual Rust tests: without glibc the denominators
are 22 and 0; with glibc they are 24 and 2. `glibc/offline` runs seven Rust tests,
including the ten-second render, and `glibc/native` runs the two
`runtime_tier_matrix_numeric_audio` tests. Their environment sets
`VST_AUDIO_RUNTIME=glibc`, the fixed JSON loader command, and all fixture paths
to the glibc bundles (the Matrix module is also the VST2 fixture).

For the glibc offline entry, `HARNESS GLIBC REALTIME_FACTOR <value>` is the
reported `RUNTIME_TIER_PROCESS_SECONDS` divided by 10, not the invocation's
wall-clock duration. A lower value means faster rendering; it is not a
realtime scheduling or hardware latency measurement. Missing timing is reported
as `n/a` and prevents an otherwise successful offline entry from passing.
Instrumentation also returns `glibcSummary`, `glibcPassed`, `glibcPassedCount`
and `glibcTotal`, allowing a separate tier gate. `glibcPassed=true` and
`glibcSummary=HARNESS GLIBC PASSED 2/2` indicate that both glibc invocations
passed, even while the two blocked native entries keep the whole plan failed.
A glibc denominator of zero means the tier was not staged, never a passing tier.

Whole-plan success requires `N > 0`, `n == N`, the final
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

The launcher activity's Run button runs the same plan and exports the full
report through `MediaStore.Downloads`, replacing this installation's previous
`vst-audio-harness-report.txt` without a storage permission. Keep the activity
visible during the run; it keeps the screen on. No foreground service or
wake-lock permission is used.

The plan derives arguments, skips and fixture modes from `tools/native_tests.py`.
Its base plan contains 22 invocations over 14 integration suites; `--glibc`
appends `glibc/offline` and `glibc/native` after them. Two separate editor-only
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
The glibc addition has passed Python staging/pin/architecture checks, JVM
JSON substitution/validation and result/measurement tests, and the signed arm64
APK build. The staged native executable lists both runtime-tier numeric tests;
the offline executable lists all seven tests including the ten-second render.
The four non-fixture glibc files match their inputs byte for byte; all six glibc
ELFs have 0x10000 LOAD alignment after fixture stripping. The separate Termux
experiment reported 9/9 Rust tests and a realtime factor of 0.089; that was in
Termux's targetSdk-28 domain, not this application.

**Not verified:** the glibc APK has not been installed or run in the application
sandbox. Its execution of the extracted loader, executable mappings of mode-0400
private worker/libraries, glibc syscalls under the app seccomp filter, SELinux
access and supervision must be measured there. The loader's compiled-in Termux
search directory is not available to this app; the packed dependency closure
must suffice without it. A 16 KiB-page device is still untested. Procfs-based
timeout cleanup (no entry timed out in the earlier native run), the Run button
and MediaStore export, the x86_64 payload and emulator execution also remain
unverified. The two blocked suites are unfinished work, not passing coverage.
