# Architecture: application proxy and isolated workers

Status: accepted design for 0.1.0, 2026-10-20.

## Boundaries

The application owns the safe `Host`, controller and realtime audio endpoint.
It never loads plugin binaries, including while scanning. A disposable scanner
or one dedicated worker per instance loads foreign code. Native editor windows
and their event loop belong to the worker's main thread. Plugin processing runs
on its audio thread following the format's threading contract. Independent
application supervision detects process death, startup/control deadlines and
audio stalls, without waiting on the control writer.

The target dependency boundary is:

- `vst-audio`: safe application API and supervision.
- `vst-audio-protocol`: bounded codec, identities, protocol negotiation and state machines.
- `vst-audio-ring`: portable atomic audio ring algorithms.
- `vst-audio-transport-sys`: OS processes, IPC, mapping and wakeup ownership.
- `vst-audio-worker-sys`: foreign ABI, dynamic modules and native editor windows.
- `vst-audio-worker-runtime`: worker lifecycle, main/audio coordination.
- `vst-audio-worker`: packaged worker executable.

The application dependency graph is checked by `tools/check_boundary.py`.
It cannot depend on the worker runtime, foreign loader or GUI frameworks.

## GUI contract

No Tauri, egui, iced, GTK, Qt or Slint types appear in the public contract.
Requests are nonblocking and identified by session/generation/request IDs.
Events are polled or delivered to an application-owned event loop adapter.
Opening, showing, hiding, resizing, focusing and closing an editor are control
requests. Focus is a request to the OS, not a guarantee of focus stealing.
`OpenEditor` creates a floating window in the worker process. `OpenEditorIn`
accepts a framework-independent `ParentWindow` integer handle and creates a
worker-owned child inside the application's HWND (Windows) or X11 window (on
the worker's display). The plugin and its view remain entirely in the worker;
no plugin code is loaded into the application. There is one editor per worker:
changing parent or switching between floating and embedded closes the old view
before attaching the new one. Closing either editor leaves audio processing
alive. Worker death invalidates its editors.

`EditorStatus.embedded` identifies this mode. Size negotiation, visibility,
focus requests and bounded capture use the same contract in both modes. The
application sizes its placeholder from the reported width and height. Destroying
the parent destroys the child and emits `EditorClosed`. Hiding the parent
(minimizing, switching views) leaves the editor open; it reappears with the
parent. Handles must remain valid while opening, and applications must continue
pumping their native message loop.

**Windows cross-process parent/child windows attach their input queues. A hung
worker can therefore stall application input. Independent supervision must
terminate the hung worker to release that coupling.** This is crash containment,
not input isolation. Mixed-DPI hosting is a property of the parent at creation;
changing `SetThreadDpiHostingBehavior` in the worker cannot retrofit the application's
parent. The worker creates each editor window inside a thread DPI scope that it
restores afterwards: per-monitor-v2, or unaware with GDI scaling for a stretched
floating editor. A child whose awareness differs from the application's parent
is created with mixed hosting for that call only; the parent's own hosting
policy stays the application's. These functions are looked up at run time, so
older Windows releases open editors at scale 1. Real mixed-DPI multi-monitor
setups still require native testing.
A sandboxed worker may be denied access to a higher-integrity parent by Windows;
that creation failure is an explicit request failure, with the native error
retained in worker diagnostics, never a floating-window fallback.

A raw NSView or wl_surface pointer cannot cross process boundaries. macOS
embedding explicitly returns unsupported because an NSView belongs to its
own process; native Wayland embedding is outside this contract. Floating editors
and a caller-rendered parameter UI remain the portable alternatives.

### Linux floating editor backends

`Configuration::linux_editor` and `ProcessingOptions::linux_editor` preserve a
`LinuxEditor` choice across recovery. `EditorStatus.platform` reports the actual
backend. Other operating systems ignore the Linux choice. Embedded X11 windows
always use the session `DISPLAY`, regardless of that choice.

Two routes are implemented: native VST 3 Wayland and the session X display
(Xorg or desktop XWayland). `Auto` tries a supporting VST 3 view on Wayland and
then the session X display. `Wayland` rejects VST 2/unsupported views; `X11` never
exposes a Wayland host. `EditorScaling::Stretch` skips native Wayland so that the
compositor scales the desktop XWayland window. A private rootful Xwayland per
editor was considered and not implemented: plugins connect to `DISPLAY`
themselves, and an X server cannot be stopped under a plugin's connection
(`docs/support.md` has the details). Both public backend enums are non-exhaustive.
`Auto` also retries a fresh view on X11 after Wayland setup or attachment fails;
explicit `Wayland` never falls back.

VST 2 cannot render natively to Wayland: Linux `effEditOpen` receives an X11
window ID, and existing plugin binaries call X11 themselves. Substituting a
Wayland pointer cannot change that ABI. A private X server must also arrange
for the plugin's own X connection to target that server, not merely change the
parent window ID. Changing process-global `DISPLAY` after worker threads have
started is not a safe solution. A pre-load display-routing/launch boundary is
needed before that route can be considered implemented.

For native Wayland the worker **is** the host UI. It opens one connection to
the session compositor and supplies its `wl_display*` through
`IHostApplication::createInstance(IWaylandHost)` or direct `queryInterface`. The worker's parent surface,
view subsurface and popup parents therefore belong to one real connection.
There is no nested compositor or request-delegating server. This differs from
an SDK EditorHost whose UI and plugin have separate connections. Direct
`queryInterface(IWaylandHost)` returns the same host identity as `createInstance`,
with an owned reference; X11-only workers expose neither route.
The connection normally remains retained through module/controller teardown;
balanced open/close calls are counted. Failed setup and lost connections release
it after view teardown, so the next open reconnects.

Linux-only `wayland-client` uses the libwayland system backend with runtime
`dlopen`. The backend creates an internal event queue and assigns its own
proxies to it; plugin proxies use the default queue or a guest/private queue.
On each main-thread iteration, IRunLoop descriptor handlers run first, then
the host dispatches its inner queue and flushes. Without a registered plugin
handler for the display fd, the host polls nonblocking, prepares/reads only
when readable, and dispatches pending default-queue events too. The host never
reads behind a registered handler that may already have drained the socket.

The xdg-shell parent uses shm background buffers, ping/pong, optional server
decoration and optional activation requests. Parent-buffer scale follows
preferred-buffer-scale or the largest entered-output scale; logical view size
is kept separate from physical buffer size. Optional view content scale is
passed before attachment and on subsequent scale changes. The VST 3.8 Wayland
header defines no additional DPI coordinate convention. Capture fails explicitly:
Wayland clients cannot read desktop pixels. Wayland cross-process embedding is
not supported. Without the decoration protocol (notably GNOME), windows have no
host-drawn title bar. Initial mapping waits up to five seconds for a fresh
configure and acknowledges it before attaching a buffer. Wayland Hide calls
`removed()`, releases the plugin view/frame, and destroys the entire parent
`wl_surface`, xdg roles, decoration and shm buffers. The editor stays open but
hidden, preserving its last size/accepted scale and the host display connection.
Show creates a fresh view and top-level through the initial mapping procedure,
restores size and scale, and attaches it. Failed recreation closes the editor
and emits `EditorClosed`; repeated Hide/Show in the corresponding state is a no-op.
Hidden Resize only records the next size (constraints are checked on recreation);
Focus is a no-op without a surface, Capture remains unsupported, and Scale fails
while no view exists. Parameters and plugin state remain in the controller.

This avoids Weston 13's missing configure when remapping a null-buffer-unmapped
xdg top-level. Reusing an old configure would violate xdg-shell. Recreating only
the xdg roles on the same surface is also unsuitable: a live plugin view may
retain the old pointers from `IWaylandFrame::getParentSurface`/`getParentToplevel`.
Destroying the view first avoids leaving those pointers stale. X11 continues to
unmap/map the same window and view. Background buffers are reused only after
release, with at most two live buffers per visible Wayland editor.
Initial surface synchronization precedes view attachment and content-scale setup;
rejected content scales leave the last accepted scale unchanged.

### Independent editor input tests

The unpublished `vst-audio-test-window` helper injects OS mouse input in parent
client coordinates (XTest on X11, SendInput with foreground and worker-PID
hit-test checks on Windows). Tests embed independently built plugins and observe
public host events, parameter/state requests, captured pixels and processed
samples. No foreign UI function is invoked by the test. This is test machinery,
not a new application input API or realtime path.

An explicitly selected, default-off `__test-drop-editor-edits` worker-sys feature
is reserved for mutation testing; it drops only the VST 3 performEdit processor
queue write, retaining notifications. It must never be enabled for distribution.
The boundary gate rejects workspace feature/dependency activation, and the
mutant is built in a separate external target directory. An early failure is
not evidence that the audio assertion detects the mutation. The host supplies
bounded `IMessage` and `IAttributeList` objects, so the independent VST 3
Parameters, SendNote and EQ paths exercise UI-to-controller-to-processor delivery.
The mutant is accepted as detected only when that delivery reaches the EQ sound
assertion and fails there.

On X11, tests close the plugin editor before destroying their application parent.
VST 2 sends `EDIT_CLOSE`; VST 3 calls `removed()`, then `setFrame(null)`, while the
host child window remains alive. DPF unregisters its `IRunLoop` timer during
`removed()`, and the host rechecks timer registration before each callback. This
ordering matters because destroying an X parent also destroys its children; a
plugin that subsequently calls `XGetGeometry`, `XUnmapWindow`, or `XDestroyWindow`
would otherwise use stale resource IDs. Before loading a plugin, Linux workers preload `libX11.so.6` when it is installed
and register a dynamically resolved `XSetErrorHandler`. Preloading matters because
JUCE may load Xlib only when its editor opens, after the host must already have
replaced Xlib's process-terminating default protocol-error handler. The handler
reports once per event and returns without terminating the worker. It covers X
protocol errors, not Xlib I/O errors such as a lost server connection.

## Data planes

Control frames have explicit byte order, version, length, bounded payloads and
request IDs. Bulk state transfer must not starve lifecycle or watchdog traffic.
Queued work and notifications have bounded storage and explicit overflow.
The wire ABI never contains Rust object layout or process-local pointers.

On Unix, a write to a dead worker never raises SIGPIPE in the host process,
whatever SIGPIPE's process-wide disposition is. The library neither changes that
disposition nor installs a handler, and leaves no SIGPIPE pending on a thread it
does not own. Worker death is reported through the existing errors and events.
All control frames, including startup, state restore and shutdown, are written by
a library-owned thread that blocks SIGPIPE before its first write and keeps that
mask until it exits. A thread-directed pending SIGPIPE dies with that thread.
Failure to set the mask aborts the writer before it can write and is reported as
a transport error. Caller-thread ring wakeups already use `MSG_NOSIGNAL`; the
ring itself is shared memory. The host does not write to the worker's standard
streams (stdin/stdout are `/dev/null`, stderr is inherited).

The standalone C regression in `bindings/ffi/tests/sigpipe.c` resets SIGPIPE to
SIG_DFL, hangs a fixture's control thread, fills its input queue, and observes a
host thread blocked in `write(2)` through `/proc` before killing the worker. It
checks continued ABI calls, unchanged disposition/mask and no pending SIGPIPE on
the caller. The FFI test runner executes it on Linux/Android; its `/proc` process
and syscall observation is not available on macOS.

Realtime blocks use preallocated shared memory, sequence numbers, configuration
generations and sample positions. The application creates the mapping, and on
Linux seals its `memfd` so a worker holding the descriptor cannot resize it;
see the macOS limitation in `support.md`. `BlockLane` is the ring-only client;
`BlockEndpoint` adds instance recovery and reports a missed `k - depth` block for
caller fallback; `AudioEndpoint` adds variable callback batching, events,
transport and fallback. Each lane has 2, 4, 8 or 16 contiguous sample slots
selected by `Configuration::slots` (default the next power of two at or above
callback depth plus one). Sequence counters are modulo-2^32 serial numbers and
may wrap without reannouncing the ring. The parent trusts its own validated
geometry. See [ADR 0005](adr/0005-serial-sequences.md). Plugin processing
receives private scratch buffers,
never the shared mapping. Late outputs cannot be substituted for a different
sample interval. The callback does not allocate, block or perform synchronous
control I/O. `BlockEndpoint` reports `depth * quantum + plugin latency`; the
adapter reports `(depth + 1) * quantum + plugin latency`. See
[ADR 0004](adr/0004-block-endpoint.md).

`BlockEndpoint::process_wait` and `process_wait_f64` are separate non-realtime
calls for lossless offline rendering. They may sleep until the exact due block
completes, stop on timeout, worker shutdown or recovery, and never run on an
audio thread. A caller submits `depth` additional blocks, usually silence, to
receive the pipeline's final `depth` outputs. `render` and `render_f64` perform
that block loop for a planar buffer, append a requested silent tail and remove
both pipeline and reported plugin latency from the result. They allocate two
block buffers per call and are likewise control-thread-only. The existing
`process` calls remain non-waiting and realtime-safe.

Workers are not pinned to cores. Each worker's audio thread is scheduled by the
OS independently, so N instances can process on N cores; a worker inherits the
CPU affinity of the application thread that spawns it. For realtime processing
(not `offline`) that thread holds `vst_audio_transport_sys::runtime::RealtimeAudio`
for its lifetime: MMCSS "Pro Audio" on Windows, a time-constraint policy derived
from the quantum and sample rate on macOS, and low-priority `SCHED_FIFO` with
reset-on-fork on Linux. A refusal is not a startup error: the worker reports it
once on stderr and processes at normal priority. See `support.md` for the Linux
permission requirement and the planned rtkit and workgroup support.

Native pointer/lifetime operations are audited in sys crates. For loading a
plugin, crash isolation does not make unknown native code memory-safe inside the
worker. Safe application APIs must not expose in-process loaders.

## Formats

The public model describes buses, f32/f64 precision, parameters and gestures,
sample-offset events, transport context, opaque state, latency and editor
capabilities. Tail length is not part of it yet; only the VST2 worker layer can
query it. VST2 indexes and VST3 parameter IDs retain their identity.
Unsupported features return explicit results; capabilities do not pretend the
formats have identical semantics. Bus activation is chosen by the application
selector after the plugin declares its buses; without one, every bus is active.
Reconfiguration invalidates old audio handles.

## Failure and recovery

Crashes and hangs are confined to one worker. Effects can use latency-aligned
bypass, silence or caller-provided fallback; instruments use silence. Recovery
creates a new process and session, restores the last successful state and
reconciles transport/notes. Past MIDI/automation is not blindly replayed.
`RecoveryPolicy::Watch` carries the low-level watch across processes: it retries
after 0.5, 2 and 8 seconds, retains two saved states for restore fallback, and
disables automatic recovery after three failures in ten minutes. A state that
differs from the newest only in ZIP modification times is the same state and does
not replace the fallback. Applications that compare or deduplicate states
should use `vst_audio_protocol::state::equivalent`.
`Configuration::sandbox` and `ProcessingOptions::sandbox` optionally select an
OS sandbox; `None` preserves plugin compatibility. `SandboxPolicy` denies
network access, execution of other programs and writes outside per-worker
temporary storage / explicit writable directories by default. Sandboxed scans
use `Host::scan_sandboxed`, since module loading itself executes foreign code.
Unix workers install restrictions after opening IPC and before spawning helper
threads or loading plugins; Windows installs the token and job restrictions at
process creation. A pre-load confirmation supplies `Started::sandbox`, and
setup failures return `StartError` without loading the plugin. Recovery retains
the policy and creates fresh temporary storage. The parent owns that storage
until the child is terminated and reaped. Resource limits and full desktop
session isolation remain outside this policy; see the platform exceptions in
`support.md`.

## Platforms and delivery

Windows uses owned handles, jobs, mappings and native windows. Linux uses Unix
IPC, mappings, process supervision and X11 initially, with Wayland negotiated
separately. Android tier 1 uses the Unix transport and bionic plugin binaries;
plugin editors are unsupported and sandbox requests fail closed. macOS uses
native IPC, bundles, AppKit on the main thread and a packaged worker app. The
same IPC state machine is used on all four.

The consumer packages a matching worker executable beside their application.
Plugin headers select a registered runtime- and architecture-specific worker
command when no native slice exists. A command can start the worker through a
dynamic loader or emulator, with prefix arguments and child-only environment
changes; recovery retains the complete command. Fixed-width IPC permits
cross-architecture execution where the launcher and OS support it. A launcher
must `exec` the worker, or keep the inherited descriptors and process group for
its whole lifetime, so death detection, deadlines and termination still supervise
the worker. Startup negotiates protocol/version without requiring matching
architectures.
Cargo dependencies alone do not install executables. Development ad-hoc signing
and production Developer ID signing/notarization are separate paths.

## VST 2 ABI and concurrency

Definitions originate in the pinned BSD-3-Clause Xaymar clean-room header named
in NOTICE, not Steinberg's VST 2 SDK. Three intentional ABI differences follow
the pinned ISC DPF wrapper: plugin-to-host events use opcode **8**, event pointers
are inline immediately after the event-list header, and callback integers use
pointer-width `isize`. DPF MIDI Through and native i686 interoperability are the
regression evidence for retaining those choices.

The main-thread wrapper and the unique audio processor share only immutable
copied entry pointers/metadata and atomic callback state. They never hold a Rust
reference to the foreign effect across a foreign call. Foreign plugins must
synchronize their own UI/DSP state, as required by the VST 2 concurrent-call
contract. Test fixtures likewise split UI-only and audio-only storage and use
atomic parameters. Admission is non-waiting on audio; only control waits for the
in-flight processing call.

| Calls | Close audio admission? |
|---|---|
| OPEN, CLOSE, SET_SAMPLE_RATE, SET_BLOCK_SIZE, MAINS_CHANGED | Yes |
| PROCESS_BEGIN/END, SET_SPEAKER_ARRANGEMENT, precision (77) | Yes |
| SET_CHUNK, SET_PROGRAM, post-lifecycle/header revalidation | Yes |
| Native editor pump, EDIT_OPEN/CLOSE/IDLE/GET_RECT | No |
| Parameter name/value/label queries and setParameter | No |
| GET_CHUNK, GET_PROGRAM, capability/category queries | No |

`ioChanged` atomically suspends new processing admission until the next control
pass re-reads input/output/parameter counts and latency. A latency-only change
emits `LatencyChanged` and resumes processing; a count change permanently rejects
processing and emits a restart-required Fault. The same check follows state,
configuration and resume. OPEN's final counts/flags become the execution snapshot.
The callback acknowledges that latency changes can be handled, **not** arbitrary
IO changes. `acceptIOChanges` is not advertised. A callback during an in-flight
foreign call cannot revoke that call; plugins must not start accessing an enlarged
buffer in the middle of that call.

Time records are initialized to stopped 48 kHz, 120 BPM, 4/4 before OPEN and reset
to the configured rate before rate/block callbacks. OPEN precedes Configure on
the wire, so it cannot know a future non-default sample rate. A sequence counter
around atomic fields gives coherent cross-thread snapshots. Its only writer is
the gated control thread before processing, then the audio thread; audio callback
reads cannot overlap another writer. Constant-initialized TLS identifies audio
(realtime 2/offline 4) versus other threads (1).

Host canDo returns 1 only for `sendVstEvents`, `sendVstMidiEvent`,
`receiveVstEvents`, `receiveVstMidiEvent`, `sendVstTimeInfo`, `sizeWindow`,
`startStopProcess`, `shellCategory`. All others, including `acceptIOChanges`,
`offline`, file selectors, `editFile`, `reportConnectionChanges` and
`sendVstMidiEventFlagIsRealtime`, return 0. Input strings are bounded to 128 bytes.
Events mean MIDI and bounded SysEx, not every historical VST event type.
`updateDisplay` remains a coarse `ParamsChanged` notification. Valid beginEdit,
automate and endEdit callbacks cross the protocol as bounded, ordered parameter
edit notifications; invalid or overflowed callbacks also produce `ParamsChanged`.

Shell enumeration is bounded to 1024 entries. A child class ID is `b"VST2"` +
its signed unique ID's four big-endian bytes + eight zero bytes. A non-shell
class uses the same encoding of its own unique ID, so a caller can match a
unique ID saved by another host; a module whose unique ID is zero reports the
all-zero class. Loading with the all-zero class or none still loads a non-shell
module's only class. Entry-time currentEffectID uses TLS even without an effect
pointer and answers the selected ID, as JUCE-based hosts do for any VST2 load;
the loaded effect's unique ID after OPEN must match it. The effect canDo helper
preserves yes/unknown/no, independently of category-based shell detection.

A layout identical to the loaded declaration is retained without renegotiation
(the app echoes this by default, and DPF Latency does not implement opcode 42).
Changed explicit mono (mask 4, speaker 0), stereo (mask 3, speakers 1/2), and 5.1
(mask 63, speakers 1..6) requests use effect opcode 42; an absent direction uses
an empty arrangement. Rejection fails setup. Other explicit masks fail with an
unavailable-layout error. Both masks zero retain the declared default without
requesting a new layout. Processing precision requires both its flag and pointer.

VST 2 chunks are opaque, including `SSV3` prefixes. The caller already selects
PluginFormat and class on Load, and recovery retains that descriptor; payload
sniffing cannot reliably establish format. Callers must associate exported state
with its original plugin/format. Non-chunk state is always `[program i32 LE,
parameters f32 LE...]`; zero-program plugins store zero and ignore that field on
restore. All normalized values are validated before modifying the plugin.

`sizeWindow` atomically publishes one packed width/height pair, only while an
editor is opening/open. UI-thread resize failures are diagnostic; status and
`EditorResized` (kind 31, request 0) use actual native dimensions. VST3 dimensions
are sampled on the control loop so `IPlugFrame::resizeView` also reaches the app,
without changing the frame implementation. Notifications coalesce, not a history
of intermediate sizes. A zero VST2 EDIT_OPEN reply is accepted only if a native
child HWND/X11 window/NSView exists. Post-open GET_RECT corrects initial size.
Host directory pointers last through CLOSE: UTF-8 on Unix and Windows ACP narrow
strings (unrepresentable Windows paths fail rather than return a wrong path).
The clean-room header specifies only `char*` on Windows, not an encoding;
ACP is the explicit legacy Windows policy, not a claim of universal UTF-8 support.
