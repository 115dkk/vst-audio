#![forbid(unsafe_code)]

use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use vst_audio::*;

const BUS_COUNT_CHANGE: &str = "VST_AUDIO_TEST_VST3_BUS_COUNT_CHANGE";
const PROCESS_FAILURE: &str = "VST_AUDIO_TEST_VST3_PROCESS_FAILURE";

fn start_sidechain() -> Result<Started, StartError> {
    let worker = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
    let mut plugin = PluginDescriptor::new(
        PathBuf::from(std::env::var_os("VST_AUDIO_ADVANCED_VST3").expect("advanced VST3 required")),
        PluginFormat::Vst3,
    );
    let host = Host::new(&worker);
    let host = if std::env::var_os("VST_AUDIO_CROSS_ARCH").is_some() {
        let architectures = plugin_architectures(&worker, PluginFormat::Vst2).unwrap();
        assert_eq!(architectures.len(), 1);
        host.with_worker(architectures[0], worker.clone())
    } else {
        host
    };
    plugin.class_id = Some(
        host.scan(&plugin)
            .unwrap()
            .into_iter()
            .find(|class| class.name == "Test sidechain")
            .expect("sidechain class required")
            .id,
    );
    PluginProcess::start_configured(
        &worker,
        &plugin.path,
        plugin.format,
        plugin.class_id,
        &ProcessingOptions::default(),
        None,
    )
}

#[test]
#[ignore = "native fixtures required"]
fn full_parameter_queue_rejects_without_changing_controller_value() {
    let worker = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
    let plugin = PluginDescriptor::new(
        PathBuf::from(std::env::var_os("VST_AUDIO_TEST_VST3").expect("VST3 fixture required")),
        PluginFormat::Vst3,
    );
    let instance = Host::new(worker)
        .spawn(&plugin, &Configuration::default(), None)
        .unwrap();
    let control = instance.controller();
    let wait = |request| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = instance.try_next_event() {
                let id = match &event {
                    HostEvent::Parameters { request, .. }
                    | HostEvent::Completed { request }
                    | HostEvent::RequestFailed { request, .. } => Some(*request),
                    _ => None,
                };
                if id == Some(request) {
                    break event;
                }
            }
            assert!(Instant::now() < deadline, "parameter request timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let parameters = || {
        let request = control
            .request(vst_audio::Command::ListParameters { start: 0, count: 1 })
            .unwrap();
        let HostEvent::Parameters { entries, .. } = wait(request) else {
            panic!("missing parameter page");
        };
        entries.into_iter().next().expect("fixture parameter")
    };
    let parameter = parameters();
    assert_eq!(parameter.name, "Width");
    assert_eq!(parameter.value, 1.0);
    let mut accepted_value = parameter.value;
    let mut accepted = 0;
    // Never take/process audio: no consumer can drain these accepted edits.
    // Discover overflow through the public reply, not the private queue capacity.
    for attempt in 0..4096 {
        let value = if attempt % 2 == 0 { 0.25 } else { 0.75 };
        let request = control
            .request(vst_audio::Command::SetParameter {
                id: parameter.id,
                value,
            })
            .unwrap();
        match wait(request) {
            HostEvent::Completed { .. } => {
                accepted_value = value;
                accepted += 1;
            }
            HostEvent::RequestFailed { reason, .. } => {
                assert!(reason.contains("parameter queue full"), "{reason}");
                assert!(accepted > 0, "no edit was admitted before overflow");
                assert_ne!(value, accepted_value);
                assert_eq!(
                    parameters().value,
                    accepted_value,
                    "failed SetParameter changed the controller value after {accepted} accepted edits"
                );
                assert_eq!(instance.status(), Status::Running);
                return;
            }
            event => panic!("unexpected parameter response: {event:?}"),
        }
    }
    panic!("parameter queue did not reject a bounded burst without audio processing");
}

#[test]
#[ignore = "native fixtures required"]
fn mapping_restart_changes_reach_new_parameter_audio() {
    const MODE: &str = "VST_AUDIO_TEST_VST3_MAPPING_CHANGE";
    let Ok(mode) = std::env::var(MODE) else {
        let mut failures = Vec::new();
        for mode in ["midi-cc", "parameter-id"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "mapping_restart_changes_reach_new_parameter_audio",
                    "--ignored",
                    "--nocapture",
                ])
                .env(MODE, mode)
                .output()
                .unwrap();
            if !output.status.success() {
                failures.push(format!(
                    "{mode}: {}\n{}\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        return;
    };
    let worker = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
    let host = Host::new(worker);
    let mut plugin = PluginDescriptor::new(
        PathBuf::from(std::env::var_os("VST_AUDIO_ADVANCED_VST3").expect("advanced VST3 required")),
        PluginFormat::Vst3,
    );
    plugin.class_id = Some(
        host.scan(&plugin)
            .unwrap()
            .into_iter()
            .find(|class| class.name == "Test sidechain")
            .unwrap()
            .id,
    );
    let mut instance = host
        .spawn(&plugin, &Configuration::default(), None)
        .unwrap();
    let mut audio = instance.take_audio().unwrap();
    let control = instance.controller();
    let wait = |request| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = instance.try_next_event() {
                match event {
                    HostEvent::Completed { request: id }
                    | HostEvent::Parameters { request: id, .. }
                        if id == request =>
                    {
                        break;
                    }
                    HostEvent::RequestFailed { reason, .. } => panic!("{reason}"),
                    _ => {}
                }
            }
            assert!(
                Instant::now() < deadline,
                "mapping control request timed out"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let mut check_audio = |events: &[AudioEvent], expected_left: f32, expected_right: f32| {
        let ones = [1.0; 128];
        let zeros = [0.0; 128];
        let mut left = [0.0; 128];
        let mut right = [0.0; 128];
        let mut aux = [0.0; 128];
        let mut received = [AudioEvent::default(); 4];
        for block in 0..5 {
            let report = audio.process_events(
                128,
                &[&ones, &ones, &zeros],
                &mut [&mut left, &mut right, &mut aux],
                Transport::default(),
                if block == 0 { events } else { &[] },
                &mut received,
            );
            if block == 4 {
                assert_eq!(report.status, AudioStatus::Processed, "{mode}");
                for frame in 0..128 {
                    assert!(
                        (left[frame] - expected_left).abs() < 1e-6,
                        "{mode}: left[{frame}]={} expected {expected_left}",
                        left[frame]
                    );
                    assert!(
                        (right[frame] - expected_right).abs() < 1e-6,
                        "{mode}: right[{frame}]={} expected {expected_right}",
                        right[frame]
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Before the restart, CC7 controls Width and silences both main channels.
    check_audio(&[AudioEvent::midi(0, 0, [0xb0, 7, 0])], 0.0, 0.0);
    wait(
        control
            .request(vst_audio::Command::SetParameter { id: 0, value: 1.0 })
            .unwrap(),
    );
    // A subsequent control round is a barrier past restartComponent handling.
    wait(
        control
            .request(vst_audio::Command::ListParameters { start: 0, count: 2 })
            .unwrap(),
    );
    // The same CC must now change Right Gain, leaving Width and left sound intact.
    check_audio(&[AudioEvent::midi(0, 0, [0xb0, 7, 0])], 1.0, 0.0);
    if mode == "parameter-id" {
        check_audio(
            &[AudioEvent {
                sample_offset: 0,
                bus: 0,
                data: EventData::Parameter { id: 2, value: 0.5 },
            }],
            1.0,
            0.5,
        );
    }
    assert_eq!(instance.status(), Status::Running);
}

#[test]
#[ignore = "native fixtures required"]
fn bus_count_changes_during_negotiation_are_rejected() {
    if let Ok(mode) = std::env::var(BUS_COUNT_CHANGE) {
        let error = start_sidechain().expect_err("changed bus count must reject public start");
        assert!(
            error
                .to_string()
                .contains("plugin changed bus count during arrangement negotiation"),
            "{mode}: expected explicit bus-count error, got {error}"
        );
        return;
    }

    // Establish that the unchanged fixture can start with both declared buses.
    let started = start_sidechain().unwrap();
    assert_eq!(started.setup.inputs.len(), 2);
    assert_eq!(started.setup.outputs.len(), 2);
    drop(started);

    // Each subprocess owns its environment, so parallel tests never mutate the
    // application's process-global environment while workers are being spawned.
    let mut failures = Vec::new();
    for mode in ["input-add", "output-add", "input-drop", "output-drop"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "bus_count_changes_during_negotiation_are_rejected",
                "--ignored",
                "--nocapture",
            ])
            .env(BUS_COUNT_CHANGE, mode)
            .output()
            .unwrap();
        if !output.status.success() {
            failures.push(format!(
                "{mode}: {}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A failed audio call names the call and its tresult in the failure reason
/// (audit #11 TD-35).
#[test]
#[ignore = "native fixtures required"]
fn audio_call_failure_reports_operation_and_tresult() {
    if let Ok(mode) = std::env::var(PROCESS_FAILURE) {
        let worker = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
        let plugin = PluginDescriptor::new(
            PathBuf::from(
                std::env::var_os("VST_AUDIO_ADVANCED_VST3").expect("advanced VST3 required"),
            ),
            PluginFormat::Vst3,
        );
        let config = Configuration {
            recovery: RecoveryPolicy::Manual,
            ..Configuration::default()
        };
        let mut instance = Host::new(worker).spawn(&plugin, &config, None).unwrap();
        let mut audio = instance.take_audio().unwrap();
        let geometry = audio.geometry();
        let input = vec![[0.25f32; 128]; geometry.input_channels as usize];
        let inputs: Vec<_> = input.iter().map(|plane| &plane[..]).collect();
        let mut samples = vec![[0.0f32; 128]; geometry.output_channels as usize];
        let mut outputs: Vec<_> = samples.iter_mut().map(|plane| &mut plane[..]).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        let reason = loop {
            audio.process(&inputs, &mut outputs);
            if let Some(HostEvent::Failed { reason }) = instance.try_next_event() {
                break reason;
            }
            assert!(Instant::now() < deadline, "{mode}: no failure reported");
            std::thread::sleep(Duration::from_millis(5));
        };
        let call = if mode == "process" {
            "process"
        } else {
            "setProcessing"
        };
        assert!(
            reason.contains(call) && reason.contains("tresult 1"),
            "{mode}: {reason}"
        );
        return;
    }
    let mut failures = Vec::new();
    for mode in ["process", "set-processing"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audio_call_failure_reports_operation_and_tresult",
                "--ignored",
                "--nocapture",
            ])
            .env(PROCESS_FAILURE, mode)
            .output()
            .unwrap();
        if !output.status.success() {
            failures.push(format!(
                "{mode}: {}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The VST 3 SDK's `AudioEffect` base class answers `setProcessing` with
/// `kNotImplemented`, and the SDK validator ignores the answer. A plugin that
/// keeps that default must still process audio.
#[test]
#[ignore = "native fixtures required"]
fn set_processing_not_implemented_keeps_processing() {
    const MODE: &str = "set-processing-not-implemented";
    if std::env::var(PROCESS_FAILURE).as_deref() == Ok(MODE) {
        let worker = PathBuf::from(std::env::var_os("VST_AUDIO_WORKER").expect("worker required"));
        let plugin = PluginDescriptor::new(
            PathBuf::from(
                std::env::var_os("VST_AUDIO_ADVANCED_VST3").expect("advanced VST3 required"),
            ),
            PluginFormat::Vst3,
        );
        let config = Configuration {
            recovery: RecoveryPolicy::Manual,
            ..Configuration::default()
        };
        let mut instance = Host::new(worker).spawn(&plugin, &config, None).unwrap();
        let mut audio = instance.take_audio().unwrap();
        let geometry = audio.geometry();
        let input = vec![[0.25f32; 128]; geometry.input_channels as usize];
        let inputs: Vec<_> = input.iter().map(|plane| &plane[..]).collect();
        let mut samples = vec![[0.0f32; 128]; geometry.output_channels as usize];
        let mut outputs: Vec<_> = samples.iter_mut().map(|plane| &mut plane[..]).collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut processed = 0;
        while processed < 32 {
            if audio.process(&inputs, &mut outputs) == AudioStatus::Processed {
                processed += 1;
            }
            if let Some(HostEvent::Failed { reason }) = instance.try_next_event() {
                panic!("worker failed after {processed} processed blocks: {reason}");
            }
            assert!(
                Instant::now() < deadline,
                "only {processed} blocks processed before the deadline"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "set_processing_not_implemented_keeps_processing",
            "--ignored",
            "--nocapture",
        ])
        .env(PROCESS_FAILURE, MODE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
