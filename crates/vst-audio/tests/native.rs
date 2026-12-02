#![forbid(unsafe_code)]

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use vst_audio::{
    Configuration, ControlEvent, PluginDescriptor, PluginFormat, PluginProcess, Started,
};

#[path = "support/runtime_worker.rs"]
mod runtime_worker;
use vst_audio_protocol::{Action, HostWatch, Message, Received, StateHistory};
use vst_audio_ring::{Publish, SlotReader, SlotWriter, Wait, sequence_at_least};

/// Publishes `sequence` through the host's ring as the engine does: the
/// publisher on the region the host owns, waking it with its work event.
fn try_publish(
    started: &Started,
    sequence: u32,
    write: impl FnOnce(&mut SlotWriter<'_>),
) -> Publish {
    started.publisher.try_publish(
        started.region.region(),
        0,
        sequence,
        Some(&*started.work),
        write,
    )
}

fn completed(started: &Started) -> u32 {
    started.publisher.completed(started.region.region(), 0)
}

fn try_read(started: &Started, sequence: u32, read: impl FnOnce(SlotReader<'_>)) -> bool {
    started
        .publisher
        .try_read(started.region.region(), 0, sequence, read)
}

macro_rules! format_tests {
    ($module:ident, $format:expr, $environment:literal) => {
        mod $module {
            use super::*;
            fn state(mode: u8) -> Vec<u8> {
                if $format == PluginFormat::Vst3 {
                    vst_audio::state::encode(&[1, mode], &[1, mode]).unwrap()
                } else {
                    vec![1, mode]
                }
            }
            fn paths() -> (PathBuf, PathBuf) {
                (
                    std::env::var_os("VST_AUDIO_WORKER")
                        .expect("set VST_AUDIO_WORKER to vst-audio-worker.exe")
                        .into(),
                    std::env::var_os($environment)
                        .expect(concat!("set ", $environment, " to the test plugin"))
                        .into(),
                )
            }
            fn start(mode: u8) -> Started {
                let (exe, plugin) = paths();
                PluginProcess::start(&exe, &plugin, $format, None, 48000, Some(&state(mode)))
                    .expect("start test plugin")
            }
            fn start_at(mode: u8, sequence_origin: u32) -> Started {
                let (exe, plugin) = paths();
                PluginProcess::start_configured(
                    &exe,
                    &plugin,
                    $format,
                    None,
                    &vst_audio::ProcessingOptions {
                        sample_rate: 48_000,
                        quantum: 480,
                        sequence_origin,
                        ..Default::default()
                    },
                    Some(&state(mode)),
                )
                .expect("start test plugin")
            }
            fn publish(started: &Started, sequence: u32) {
                assert_eq!(
                    try_publish(started, sequence, |slot| {
                        for frame in 0..slot.frames() {
                            slot.write(0, frame, (frame as f32 * 0.17).sin() * 0.25);
                            slot.write(1, frame, (frame as f32 * 0.23).cos() * 0.25);
                        }
                    }),
                    Publish::Published
                );
            }
            fn complete(started: &Started, sequence: u32) {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !sequence_at_least(completed(started), sequence) {
                    assert!(
                        Instant::now() < deadline,
                        "host failed to complete sequence {sequence}"
                    );
                    started.done.wait(Duration::from_millis(10));
                }
            }
            fn response(started: &mut Started, request: u32) -> Message {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    assert!(Instant::now() < deadline, "control response timed out");
                    for event in started.control.poll(started.control.elapsed_ms()) {
                        if let ControlEvent::Message(frame) = event
                            && frame.request == request
                        {
                            return frame.message;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }

            fn verify_output(started: &Started, sequence: u32, first_sequence: u32) {
                assert!(try_read(started, sequence, |slot| {
                    for frame in 0..slot.frames() {
                        let previous = if frame >= 64 {
                            Some(frame - 64)
                        } else if sequence != first_sequence {
                            Some(slot.frames() + frame - 64)
                        } else {
                            None
                        };
                        let (left, right) = previous.map_or((0.0, 0.0), |index| {
                            (
                                (index as f32 * 0.17).sin() * 0.25,
                                (index as f32 * 0.23).cos() * 0.25,
                            )
                        });
                        let expected = [
                            left,
                            right,
                            0.5 * (left + right),
                            0.5 * (left + right),
                            0.5 * left,
                            0.5 * right,
                        ];
                        for (channel, expected) in expected.into_iter().enumerate() {
                            assert!((slot.read(channel, frame) - expected).abs() < 1e-6);
                        }
                    }
                }));
            }

            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn start_and_process_matrix_with_latency() {
                let started = start(0);
                assert_eq!(started.latency_frames, 64);
                assert_eq!(started.output_wave_bits, [1, 2, 4, 8, 16, 32]);
                for sequence in 1..=3 {
                    publish(&started, sequence);
                    complete(&started, sequence);
                    verify_output(&started, sequence, 1);
                }
            }

            // Measured by tools/runtime_tier_tests.py, which registers the tier's
            // worker through VST_AUDIO_RUNTIME; the other runs have no such worker.
            #[test]
            #[ignore = "runtime tier measuring fixture required"]
            fn runtime_tier_matrix_numeric_audio() {
                const FRAMES: usize = 3 * 480;
                if std::env::var_os("VST_AUDIO_RUNTIME").is_none() {
                    return;
                }
                let (_, plugin) = paths();
                let descriptor = PluginDescriptor::new(plugin, $format);
                let configuration = Configuration {
                    quantum: 480,
                    offline: true,
                    ..Configuration::default()
                };
                let mut instance = runtime_worker::host()
                    .spawn(&descriptor, &configuration, None)
                    .expect("start test plugin");
                let mut blocks = instance.take_blocks().unwrap();
                assert_eq!(blocks.plugin_latency_frames(), 64);
                let mut input = vec![0.0; 2 * FRAMES];
                for frame in 0..FRAMES {
                    input[frame] = (frame as f32 * 0.17).sin() * 0.25;
                    input[FRAMES + frame] = (frame as f32 * 0.23).cos() * 0.25;
                }
                let mut output = vec![0.0; 6 * FRAMES];
                blocks
                    .render(
                        &input,
                        FRAMES,
                        0,
                        &mut output,
                        Duration::from_secs(5),
                    )
                    .unwrap();
                for frame in 0..FRAMES {
                    let left = input[frame];
                    let right = input[FRAMES + frame];
                    let expected = [
                        left,
                        right,
                        0.5 * (left + right),
                        0.5 * (left + right),
                        0.5 * left,
                        0.5 * right,
                    ];
                    for (channel, expected) in expected.into_iter().enumerate() {
                        let actual = output[channel * FRAMES + frame];
                        assert!((actual - expected).abs() < 1e-6);
                    }
                }
            }

            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn real_worker_sequences_cross_u32_boundary() {
                let origin = u32::MAX - 100;
                let started = start_at(0, origin);
                assert_eq!(started.latency_frames, 64);
                assert_eq!(started.output_wave_bits, [1, 2, 4, 8, 16, 32]);
                let first_sequence = origin.wrapping_add(1);
                for distance in 1..=300 {
                    let sequence = origin.wrapping_add(distance);
                    publish(&started, sequence);
                    complete(&started, sequence);
                    verify_output(&started, sequence, first_sequence);
                }
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn state_round_trip() {
                let mut started = start(0);
                let set = started.control.set_state(&state(3)).unwrap();
                assert_eq!(response(&mut started, set), Message::Ack);
                let get = started.control.get_state().unwrap();
                assert_eq!(
                    response(&mut started, get),
                    Message::State { blob: state(3) }
                );
            }
            #[test]
            #[ignore = "native fixtures required"]
            #[cfg(target_os = "android")]
            fn editor_requests_are_explicitly_unsupported() {
                let mut started = start(0);
                let floating = started.control.open_editor().unwrap();
                assert!(matches!(
                    response(&mut started, floating),
                    Message::RequestError { text, .. }
                        if text == "plugin editors are not supported on Android"
                ));
                let embedded = started
                    .control
                    .open_editor_in(vst_audio::ParentWindow::X11 { window: 1 })
                    .unwrap();
                assert!(matches!(
                    response(&mut started, embedded),
                    Message::RequestError { text, .. }
                        if text == "plugin editors are not supported on Android"
                ));
                let capture = started
                    .control
                    .editor_action(vst_audio::EditorAction::Capture)
                    .unwrap();
                assert!(matches!(
                    response(&mut started, capture),
                    Message::RequestError { text, .. }
                        if text == "plugin editors are not supported on Android"
                ));
            }

            #[test]
            #[ignore = "native fixtures and display required"]
            #[cfg(any(windows, target_os = "linux"))]
            fn editor_scaling_policies() {
                #[cfg(target_os = "linux")]
                let _dpi = vst_audio_test_window::ResourceManager::set(Some("Xft.dpi: 192\n"));
                let mut started = start(0);
                let plugin_scale = if cfg!(target_os = "linux") { 2.0 } else { 1.0 };
                let plugin_size = if cfg!(target_os = "linux") {
                    (640, 400)
                } else {
                    (320, 200)
                };
                for (scaling, resolved, scale, size) in [
                    (
                        vst_audio::EditorScaling::Auto,
                        vst_audio::EditorScaling::Plugin,
                        plugin_scale,
                        plugin_size,
                    ),
                    (vst_audio::EditorScaling::Off, vst_audio::EditorScaling::Off, 1.0, (320, 200)),
                    (
                        vst_audio::EditorScaling::Plugin,
                        vst_audio::EditorScaling::Plugin,
                        plugin_scale,
                        plugin_size,
                    ),
                ] {
                    let request = started
                        .control
                        .open_editor_with(None, scaling)
                        .expect("open editor request");
                    assert_eq!(response(&mut started, request), Message::Ack);
                    let inspect = started
                        .control
                        .editor_action(vst_audio::EditorAction::Inspect)
                        .unwrap();
                    let Message::EditorStatus(status) = response(&mut started, inspect) else {
                        panic!("missing editor status")
                    };
                    assert_eq!(status.scaling, resolved);
                    assert_eq!(status.scale, scale);
                    assert_eq!((status.width, status.height), size);
                    #[cfg(target_os = "linux")]
                    {
                        let capture = started
                            .control
                            .editor_action(vst_audio::EditorAction::Capture)
                            .unwrap();
                        let Message::EditorImage(image) = response(&mut started, capture) else {
                            panic!("missing editor capture")
                        };
                        assert_eq!((image.width, image.height), size);
                        assert!(image
                            .rgba
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .all(|pixel| *pixel == [32, 64, 128, 255]));
                    }
                    #[cfg(windows)]
                    assert!(vst_audio_test_window::desktop::dpi_context(
                        started.control.pid(),
                        if resolved == vst_audio::EditorScaling::Stretch { -5 } else { -4 },
                    ));
                }
                let request = started
                    .control
                    .open_editor_with(None, vst_audio::EditorScaling::Stretch)
                    .unwrap();
                #[cfg(target_os = "linux")]
                assert!(matches!(
                    response(&mut started, request),
                    Message::RequestError { text, .. }
                        if text.starts_with("stretched editors need a floating window")
                ));
                #[cfg(windows)]
                {
                    assert_eq!(response(&mut started, request), Message::Ack);
                    let inspect = started
                        .control
                        .editor_action(vst_audio::EditorAction::Inspect)
                        .unwrap();
                    let Message::EditorStatus(status) = response(&mut started, inspect) else {
                        panic!("missing stretch status")
                    };
                    assert_eq!(status.scaling, vst_audio::EditorScaling::Stretch);
                    assert!(vst_audio_test_window::desktop::dpi_context(
                        started.control.pid(),
                        -5,
                    ));
                    let request = started
                        .control
                        .open_editor_with(None, vst_audio::EditorScaling::Auto)
                        .unwrap();
                    assert_eq!(response(&mut started, request), Message::Ack);
                    assert!(vst_audio_test_window::desktop::dpi_context(
                        started.control.pid(),
                        -4,
                    ));
                    vst_audio_test_window::desktop::change_dpi(
                        started.control.pid(),
                        192,
                        vst_audio_test_window::desktop::Rect {
                            left: 0,
                            top: 0,
                            right: 640,
                            bottom: 400,
                        },
                    );
                    std::thread::sleep(Duration::from_millis(50));
                    let inspect = started
                        .control
                        .editor_action(vst_audio::EditorAction::Inspect)
                        .unwrap();
                    let Message::EditorStatus(status) = response(&mut started, inspect) else {
                        panic!("missing changed DPI status")
                    };
                    assert_eq!(status.scaling, vst_audio::EditorScaling::Plugin);
                    assert_eq!((status.scale, status.width, status.height), (2.0, 640, 400));
                    let capture = started
                        .control
                        .editor_action(vst_audio::EditorAction::Capture)
                        .unwrap();
                    let Message::EditorImage(image) = response(&mut started, capture) else {
                        panic!("missing editor capture")
                    };
                    assert_eq!((image.width, image.height), (640, 400));
                }
            }

            #[test]
            #[ignore = "native fixtures and display required"]
            #[cfg(target_os = "linux")]
            fn scale_dropped_before_open_is_repeated() {
                if $format != PluginFormat::Vst2 {
                    return;
                }
                let _dpi = vst_audio_test_window::ResourceManager::set(Some("Xft.dpi: 192\n"));
                let mut started = start(20);
                let request = started
                    .control
                    .open_editor_with(None, vst_audio::EditorScaling::Auto)
                    .unwrap();
                assert_eq!(response(&mut started, request), Message::Ack);
                let inspect = started
                    .control
                    .editor_action(vst_audio::EditorAction::Inspect)
                    .unwrap();
                let Message::EditorStatus(status) = response(&mut started, inspect) else {
                    panic!("missing editor status")
                };
                assert_eq!(status.scaling, vst_audio::EditorScaling::Plugin);
                assert_eq!((status.scale, status.width, status.height), (2.0, 640, 400));
                let capture = started
                    .control
                    .editor_action(vst_audio::EditorAction::Capture)
                    .unwrap();
                let Message::EditorImage(image) = response(&mut started, capture) else {
                    panic!("missing editor capture")
                };
                assert_eq!((image.width, image.height), (640, 400));
                assert!(image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| *pixel == [32, 64, 128, 255]));
            }

            #[test]
            #[ignore = "native fixtures and display required"]
            #[cfg(not(target_os = "android"))] // Android workers do not host plugin editors.
            fn missing_display_dpi_uses_one() {
                #[cfg(target_os = "linux")]
                let _dpi = vst_audio_test_window::ResourceManager::set(None);
                let mut started = start(0);
                let request = started
                    .control
                    .open_editor_with(None, vst_audio::EditorScaling::Auto)
                    .unwrap();
                assert_eq!(response(&mut started, request), Message::Ack);
                let inspect = started
                    .control
                    .editor_action(vst_audio::EditorAction::Inspect)
                    .unwrap();
                let Message::EditorStatus(status) = response(&mut started, inspect) else {
                    panic!("missing editor status")
                };
                assert_eq!((status.scale, status.width, status.height), (1.0, 320, 200));
            }
            #[test]
            #[ignore = "native fixtures and display required"]
            #[cfg(not(target_os = "android"))] // Android workers do not host plugin editors.
            fn editor_round_trip() {
                let mut started = start(0);
                let request = started.control.open_editor().unwrap();
                assert_eq!(response(&mut started, request), Message::Ack);
                if $format == PluginFormat::Vst3 {
                    // The fixture's attach gesture edits Width to 0.5. Only the
                    // host parameter queue can deliver that edit to its processor.
                    publish(&started, 1);
                    complete(&started, 1);
                    assert!(try_read(&started, 1, |slot| {
                        let left = (36.0_f32 * 0.17).sin() * 0.25;
                        assert!((slot.read(4, 100) - 0.25 * left).abs() < 1e-6);
                    }));
                }
                // The window server must list the open editor first, so the
                // check after closing cannot pass vacuously on this machine.
                #[cfg(target_os = "macos")]
                {
                    let pid = started.control.pid();
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while vst_audio_test_window::macos::on_screen_windows(pid) == 0 {
                        assert!(
                            Instant::now() < deadline,
                            "the window server never listed the open editor window on screen \
                             for worker pid {pid}"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                started.control.close_editor().unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    assert!(Instant::now() < deadline, "EditorClosed not received");
                    if started
                        .control
                        .poll(started.control.elapsed_ms())
                        .into_iter()
                        .any(|event| {
                            matches!(
                                event,
                                ControlEvent::Message(vst_audio_protocol::Frame {
                                    message: Message::EditorClosed,
                                    ..
                                })
                            )
                        })
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                // AppKit in the worker can report the window hidden while it is
                // still drawn; only the window server's own list shows that.
                #[cfg(target_os = "macos")]
                {
                    let pid = started.control.pid();
                    let deadline = Instant::now() + Duration::from_secs(3);
                    loop {
                        let count = vst_audio_test_window::macos::on_screen_windows(pid);
                        if count == 0 {
                            break;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "the closed editor window is still on screen in the window server: \
                             {count} layer-0 window(s) for worker pid {pid}"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn crash_respawn_and_disable() {
                let mut watch = HostWatch::new(0);
                for (attempt, time) in [0, 501, 2502].into_iter().enumerate() {
                    let mut started = start(1);
                    watch.received(time, Received::Hello);
                    watch.received(time, Received::Loaded);
                    watch.received(time, Received::Configured);
                    publish(&started, 1);
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let code = loop {
                        assert!(Instant::now() < deadline, "crash process did not exit");
                        if let Some(code) = started.control.exit_code().unwrap() {
                            break code;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    assert_ne!(code, 0);
                    assert!(
                        started
                            .control
                            .poll(started.control.elapsed_ms())
                            .iter()
                            .any(|event| matches!(event, ControlEvent::Exited(_)))
                    );
                    let action = watch.process_exited(time + 1, code as i32);
                    if attempt == 2 {
                        assert!(matches!(action, Action::Disable { .. }));
                    } else {
                        assert_eq!(action, Action::EnterFallback);
                        assert_eq!(
                            watch.tick(if attempt == 0 { 501 } else { 2502 }),
                            Action::Spawn
                        );
                    }
                }
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn hung_process_is_killed() {
                let mut started = start(2);
                publish(&started, 1);
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    assert!(Instant::now() < deadline, "hang was not killed");
                    if started
                        .control
                        .poll(started.control.elapsed_ms())
                        .into_iter()
                        .any(|event| matches!(event, ControlEvent::Action(Action::Kill { .. })))
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn nan_is_preserved_for_app_sanitization() {
                let started = start(3);
                publish(&started, 1);
                complete(&started, 1);
                assert!(try_read(&started, 1, |slot| {
                    let sample = slot.read(2, 100);
                    assert!(sample.is_nan());
                    let sanitized = if sample.is_finite() { sample } else { 0.0 };
                    assert_eq!(sanitized, 0.0);
                }));
                assert!(started.region.region().last_error() > 0);
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn failed_restore_uses_previous_state() {
                let (exe, plugin) = paths();
                let mut history = StateHistory::new();
                history.save(state(0));
                history.save(state(4));
                assert!(
                    PluginProcess::start(
                        &exe,
                        &plugin,
                        $format,
                        None,
                        48000,
                        history.begin_restore()
                    )
                    .is_err()
                );
                let mut previous = PluginProcess::start(
                    &exe,
                    &plugin,
                    $format,
                    None,
                    48000,
                    history.crash_after_restore(),
                )
                .unwrap();
                let request = previous.control.get_state().unwrap();
                assert_eq!(
                    response(&mut previous, request),
                    Message::State { blob: state(0) }
                );
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn scan_returns_name_and_vendor() {
                let (exe, plugin) = paths();
                let classes = PluginProcess::scan(&exe, &plugin, $format).unwrap();
                assert_eq!(classes.len(), 1);
                assert_eq!(classes[0].name, "Test matrix");
                assert_eq!(classes[0].vendor, "Test fixtures");
            }
            #[test]
            #[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
            fn shutdown_exits_zero_without_respawn() {
                let mut started = start(0);
                started.control.shutdown().unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    assert!(Instant::now() < deadline, "shutdown timed out");
                    let events = started.control.poll(started.control.elapsed_ms());
                    assert!(
                        !events
                            .iter()
                            .any(|event| matches!(event, ControlEvent::NeedsRespawn))
                    );
                    if let Some(code) = started.control.exit_code().unwrap() {
                        assert_eq!(code, 0);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    };
}
format_tests!(vst2, PluginFormat::Vst2, "VST_AUDIO_TEST_VST2");
format_tests!(vst3, PluginFormat::Vst3, "VST_AUDIO_TEST_VST3");

#[test]
#[ignore = "native fixtures and display required"]
#[cfg(any(windows, target_os = "linux"))]
fn nonscaling_vst2_auto_resolves_off() {
    #[cfg(target_os = "linux")]
    let _dpi = vst_audio_test_window::ResourceManager::set(Some("Xft.dpi: 192\n"));
    let exe: PathBuf = std::env::var_os("VST_AUDIO_WORKER").expect("worker").into();
    let plugin: PathBuf = std::env::var_os("VST_AUDIO_TEST_VST2")
        .expect("fixture")
        .into();
    let mut started = PluginProcess::start(
        &exe,
        &plugin,
        PluginFormat::Vst2,
        None,
        48000,
        Some(&[1, 19]),
    )
    .unwrap();
    let wait = |started: &mut Started, request| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for event in started.control.poll(started.control.elapsed_ms()) {
                if let ControlEvent::Message(frame) = event
                    && frame.request == request
                {
                    return frame.message;
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    for scaling in [
        vst_audio::EditorScaling::Auto,
        vst_audio::EditorScaling::Off,
    ] {
        let request = started.control.open_editor_with(None, scaling).unwrap();
        assert_eq!(wait(&mut started, request), Message::Ack);
        let inspect = started
            .control
            .editor_action(vst_audio::EditorAction::Inspect)
            .unwrap();
        let Message::EditorStatus(status) = wait(&mut started, inspect) else {
            panic!("missing status")
        };
        assert_eq!(
            status.scaling,
            if cfg!(windows) && scaling == vst_audio::EditorScaling::Auto {
                vst_audio::EditorScaling::Stretch
            } else {
                vst_audio::EditorScaling::Off
            }
        );
        assert_eq!((status.scale, status.width, status.height), (1.0, 320, 200));
        assert!(!status.scale_supported);
    }
    let request = started
        .control
        .open_editor_with(None, vst_audio::EditorScaling::Stretch)
        .unwrap();
    #[cfg(windows)]
    {
        assert_eq!(wait(&mut started, request), Message::Ack);
        let inspect = started
            .control
            .editor_action(vst_audio::EditorAction::Inspect)
            .unwrap();
        let Message::EditorStatus(status) = wait(&mut started, inspect) else {
            panic!("missing stretch status")
        };
        assert_eq!(status.scaling, vst_audio::EditorScaling::Stretch);
        assert_eq!((status.scale, status.width, status.height), (1.0, 320, 200));
    }
    #[cfg(not(windows))]
    assert!(matches!(
        wait(&mut started, request),
        Message::RequestError { text, .. }
            if text.starts_with("stretched editors need a floating window")
    ));
}

fn vst3_paths() -> (PathBuf, PathBuf) {
    (
        std::env::var_os("VST_AUDIO_WORKER")
            .expect("set VST_AUDIO_WORKER")
            .into(),
        std::env::var_os("VST_AUDIO_TEST_VST3")
            .expect("set VST_AUDIO_TEST_VST3")
            .into(),
    )
}
#[test]
#[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
fn scan_vst3_lists_one_audio_effect_class() {
    let (exe, plugin) = vst3_paths();
    let classes = PluginProcess::scan(&exe, &plugin, PluginFormat::Vst3).unwrap();
    assert_eq!(classes.len(), 1);
    assert_eq!(classes[0].category, "Fx|Spatial");
    assert_ne!(classes[0].id, [0; 16]);
    let started = PluginProcess::start(
        &exe,
        &plugin,
        PluginFormat::Vst3,
        Some(classes[0].id),
        48000,
        None,
    )
    .unwrap();
    assert_eq!(started.input_wave_bits, [1, 2]);
    assert!(
        PluginProcess::start(
            &exe,
            &plugin,
            PluginFormat::Vst3,
            Some([0; 16]),
            48000,
            None
        )
        .is_err()
    );
}
#[test]
#[ignore = "needs vst-audio-worker and the test plugin; run by the plughost CI job"]
fn vst3_bus_arrangements_end_at_stereo_in_surround_out() {
    let (exe, plugin) = vst3_paths();
    let started =
        PluginProcess::start(&exe, &plugin, PluginFormat::Vst3, None, 48000, None).unwrap();
    assert_eq!(started.geometry.input_channels, 2);
    assert_eq!(started.geometry.output_channels, 6);
    assert_eq!(started.input_wave_bits, [1, 2]);
    assert_eq!(started.output_wave_bits, [1, 2, 4, 8, 16, 32]);
}

/// A third-party VST 3 upmixer that Spatial SoftReceiver's plughost CI job
/// decrypts from that repository (its `tools/ci/private/` and ADR 0035) and
/// loads through its own worker. It is not open source: that job never uploads
/// or logs the file. This repository's CI skips the test
/// (`tools/native_tests.py`), and without the variable it passes without doing
/// anything. Softreceiver calls it by name: keep the name.
#[test]
#[ignore = "needs vst-audio-worker and the decrypted third-party plugin; run by the plughost CI job"]
fn third_party_vst3_scans_starts_and_processes() {
    let Some(plugin) = std::env::var_os("VST_AUDIO_THIRD_PARTY_VST3") else {
        eprintln!("VST_AUDIO_THIRD_PARTY_VST3 is not set; skipped");
        return;
    };
    let exe: PathBuf = std::env::var_os("VST_AUDIO_WORKER")
        .expect("set VST_AUDIO_WORKER")
        .into();
    let plugin = PathBuf::from(plugin);
    let classes = PluginProcess::scan(&exe, &plugin, PluginFormat::Vst3).expect("scan");
    assert!(!classes.is_empty(), "no audio effect class");
    eprintln!(
        "classes: {:?}",
        classes
            .iter()
            .map(|class| (&class.name, &class.vendor, &class.category))
            .collect::<Vec<_>>()
    );
    let started = PluginProcess::start(
        &exe,
        &plugin,
        PluginFormat::Vst3,
        Some(classes[0].id),
        48000,
        None,
    )
    .expect("start");
    eprintln!(
        "inputs {:?}, outputs {:?}, latency {} frames",
        started.input_wave_bits, started.output_wave_bits, started.latency_frames
    );
    assert!(!started.input_wave_bits.is_empty());
    assert!(
        started.output_wave_bits.len() > started.input_wave_bits.len(),
        "an upmixer has more outputs than inputs"
    );
    assert!(started.latency_frames <= 2 * 48000);
    let inputs = started.input_wave_bits.len();
    for sequence in 1..=20 {
        // A failed publish means the host is two blocks behind: wait for it.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let published = try_publish(&started, sequence, |slot| {
                for frame in 0..slot.frames() {
                    let t = (sequence as usize * slot.frames() + frame) as f32;
                    for channel in 0..inputs {
                        let phase = 0.05 + 0.03 * channel as f32;
                        slot.write(channel, frame, (t * phase).sin() * 0.25);
                    }
                }
            });
            if published == Publish::Published {
                break;
            }
            assert!(Instant::now() < deadline, "host stuck before {sequence}");
            started.done.wait(Duration::from_millis(10));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while completed(&started) < 20 {
        assert!(Instant::now() < deadline, "host did not finish 20 blocks");
        started.done.wait(Duration::from_millis(10));
    }
    let outputs = started.output_wave_bits.len();
    assert!(try_read(&started, 20, |slot| {
        for channel in 0..outputs {
            for frame in 0..slot.frames() {
                assert!(slot.read(channel, frame).is_finite());
            }
        }
    }));
}
