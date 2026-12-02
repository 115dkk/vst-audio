# aarch64 glibc audio worker for Android (experiment)

The Android host starts the GNU dynamic linker as its child, not a shell,
runner, or supervisor. The linker maps the glibc worker and transfers control
to it **in the same process**. The bionic host never loads glibc or the plugin.
The APK has one executable input, `native/libvst_rtld.so`. The worker, its
libraries and the two test modules are separate, read-only, non-executable
files. No network, root, proot or package installation is needed at runtime.

## Reproduce in Termux

Run these commands in the worktree root. The tier harness uses Ubuntu only to
build the programs; it runs the Android tests outside Ubuntu. `stage.py` uses
Python 3.11+, `dpkg-deb` and `llvm-strip`. `archive` below is the absolute path
to the downloaded `.deb`. Download into a new empty directory, not into the
checkout. Do not run package scripts. The staging tool reads only two verified
regular members and copies the verified `libgcc_s` from the Ubuntu rootfs.

```sh
python3 tools/runtime_tier_tests.py --tier glibc --host-target aarch64-linux-android
curl -fL https://packages-cf.termux.dev/apt/termux-glibc/pool/stable/g/glibc/glibc_2.44_aarch64.deb -o "$archive"
worker_command=$(python3 -I tools/android-glibc/stage.py "$archive")
find target/android-glibc/files -type f -exec chmod a-x {} +
python3 tools/runtime_tier_tests.py --tier glibc --host-target aarch64-linux-android --worker-command "$worker_command"
```

The first command builds the worker and fixtures; on this phone its direct
spawn fails with `ENOENT` because the ELF interpreter does not exist. Staging
strips symbols from a **copy** of that worker. Repeat staging after rebuilding
the worker. The harness refreshes the plugin modules each time. For a consumer
build, `stage.py --worker <glibc PIE> --output <build-directory> <deb>` lays
out the runtime without any fixtures. Use an extracted native library in the
APK's actual `nativeLibraryDir`; use the actual private files directory for the
other paths. Supply absolute paths in the `WorkerCommand` prefix. Ship and
verify the fixed trusted code with the APK; do not download executable code at
runtime. Android recommends loading only the binary code embedded in the APK.
The private copies in this experiment are read-only and are not executables
passed to `execve`.

## Payload and provenance

Uncompressed byte counts from the debug-profile measurement, after stripping
the worker. `pins.json` identifies the archives, source recipe and member
hashes. No third-party binaries are checked in.

| Relative to `target/android-glibc` | Mode | Bytes | Source |
| --- | --- | ---: | --- |
| `native/libvst_rtld.so` | 0500 | 242,560 | Termux glibc 2.44 `ld-linux-aarch64.so.1`, with the error retry removed as below |
| `files/lib/libc.so.6` | 0400 | 2,368,240 | Same Termux package and change |
| `files/lib/libgcc_s.so.1` | 0400 | 133,696 | Ubuntu arm64 `libgcc-s1` 14.2.0-4ubuntu2~24.04.1, unchanged |
| `files/worker` | 0400 | 4,461,824 | This workspace's `vst-audio-worker`, `aarch64-unknown-linux-gnu` |
| `files/Matrix.vst3/Contents/aarch64-linux/Matrix.so` | 0400 | 35,481,456 | Workspace matrix test fixture; this same module exports both VST2 and VST3 |
| `files/Advanced.vst3/Contents/aarch64-linux/Advanced.so` | 0400 | 31,584,264 | Workspace advanced test fixture |

The four-file worker payload is **7,206,320 bytes**. The debug test fixtures
add 67,065,720 bytes; neither is part of the consumer worker payload.

* GNU libc and the dynamic linker are LGPL (upstream library generally
  LGPL-2.1-or-later with per-file notices); the [Termux recipe](https://github.com/termux-pacman/glibc-packages/tree/c2b00b9e5c58d87f548b1793149d389f48bf9bc5/gpkg/glibc)
  labels the whole package `GPL-3.0, LGPL-3.0`, and the packaging repository
  has an MIT licence. Use the pinned upstream source and all recipe patches,
  not a pristine GNU tarball alone, for corresponding source. Include the
  notices, licence texts, recipe and the change below when redistributing;
  supply corresponding source in accordance with the licences. No part of
  glibc is linked statically into the worker. The loader/libc pair can be
  replaced at package build time without relinking the worker.
* `libgcc_s` is GCC runtime code, GPL-3.0-or-later with the GCC Runtime
  Library Exception 3.1 and per-file notices. See Ubuntu's
  `usr/share/doc/gcc-14-base/copyright` in the pinned package's distribution.
* The worker and test fixtures have the workspace's MIT OR Apache-2.0 terms,
  with the additional ABI notices in the workspace `NOTICE` (BSD-3-Clause,
  ISC) and the licences of the dependencies selected by `Cargo.lock`. This
  experiment stages test inputs, not a distributor's licence/source bundle.

### Why the two build-time edits?

The Termux NPTL changes omit the unsupported syscall probes; we keep those
changes. The package also has an unrelated `mprotect.c` workaround: on a
particular `EACCES` it tries a new anonymous executable mapping. That has no
place in this payload. `stage.py` makes **new output files**, changing one
AArch64 conditional branch in each of the two pinned ELF images. The branch
now **always returns the kernel error** instead of entering the retry. The
syscall, errno store, ABI and success return are unchanged. Neither file is
mapped during this operation. Nothing edits executable memory on the phone
at runtime. Do not reuse these offsets with a new package: the tool rejects
both archive and member digest mismatches. A source rebuild should simply
omit the recipe's `mprotect.c` override and keep glibc's ordinary implementation.
The ELF build IDs are the vendor's, not hashes of the hardened files.

| Image | Disassembly after staging | SHA-256 of staged file |
| --- | --- | --- |
| rtld | `1f498: b 0x1f5d4` (existing error return) | `4d69d167410930bd592829656d9f4d69a8aba37cb96678f94e359829b4def60c` |
| libc | `f1240: b 0xf1398` (existing error return) | `4f702ebc2035343eb78e99f7ed41bf9bd08798a17aa118234109e000fa71e8af` |

## Compatibility limits

`--inhibit-cache --library-path <files>/lib <files>/worker` suffices. No
`--argv0`, shell, `LD_PRELOAD`, C++ runtime, `libm`, NSS modules, locale archive,
X11 server or gconv data was needed for these fixtures. The worker's nominal
`/lib/ld-linux-aarch64.so.1` resolves to the already running loader. The
loader still has a compiled-in Termux default search directory; `--library-path`
is **not** a filesystem sandbox. Verify `--list` and the dependency closure of
additional plugins. Do not inherit externally supplied `LD_*` / `GLIBC_LD_*`
settings. Plugins that require other libraries, issue a forbidden syscall,
request text relocations or need a desktop editor are not covered. The Android
app's seccomp and SELinux policies remain in force. The loader is not an
additional security boundary between hostile plugins and the app's private data.

The nine numeric/audio and lifecycle tests ran on a 4 KiB-page Android 17
arm64 phone, **in Termux's targetSdk-28 domain**. All six staged ELFs had
separate RX and RW segments at `0x10000` alignment and no `TEXTREL`. This does
not certify a targetSdk-36 APK, store policy, or 16 KiB device execution.
Verify the APK installer path, private read-only mappings, SELinux domain and
worker supervision in that APK before claiming product support.
