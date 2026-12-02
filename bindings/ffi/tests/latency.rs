#![deny(unsafe_code)]

use std::{env, ptr};
use vst_audio_ffi::*;

#[test]
#[ignore = "native fixtures required"]
#[allow(unsafe_code)]
fn restored_latency_is_available_before_the_first_block() {
    let worker = env::var("VST_AUDIO_WORKER").expect("worker required");
    for (variable, format) in [
        ("VST_AUDIO_TEST_VST2", VSTA_PLUGIN_FORMAT_VST2),
        ("VST_AUDIO_TEST_VST3", VSTA_PLUGIN_FORMAT_VST3),
    ] {
        let path = env::var(variable).expect("fixture required");
        for (take_first, read_plugin_info) in [(false, false), (true, false), (false, true)] {
            let mut host = ptr::null_mut();
            assert_eq!(
                // SAFETY: UTF-8 worker bytes and the exclusive output slot remain live.
                unsafe { vsta_host_new(worker.as_ptr(), worker.len(), &mut host) },
                VSTA_OK
            );
            let key = b"VST_AUDIO_TEST_STATE_LATENCY";
            let pair = VstaEnvPair {
                key: key.as_ptr(),
                key_len: key.len(),
                value: b"1".as_ptr(),
                value_len: 1,
            };
            let architecture = match vst_audio::Architecture::host() {
                vst_audio::Architecture::X86 => VSTA_ARCHITECTURE_X86,
                vst_audio::Architecture::X86_64 => VSTA_ARCHITECTURE_X86_64,
                vst_audio::Architecture::Aarch64 => VSTA_ARCHITECTURE_AARCH64,
            };
            assert_eq!(
                // SAFETY: host is exclusive; program and environment ranges remain live;
                // the empty prefix array is represented by a null pointer and zero length.
                unsafe {
                    vsta_host_add_runtime_worker(
                        host,
                        VSTA_RUNTIME_NATIVE,
                        architecture,
                        worker.as_ptr(),
                        worker.len(),
                        ptr::null(),
                        0,
                        &pair,
                        1,
                    )
                },
                VSTA_OK
            );
            let mut plugin = ptr::null_mut();
            assert_eq!(
                // SAFETY: host/path are live, class is optional, and output is exclusive.
                unsafe {
                    vsta_host_load(
                        host,
                        path.as_ptr(),
                        path.len(),
                        format,
                        ptr::null(),
                        48_000,
                        240,
                        VSTA_SAMPLE_FORMAT_F32,
                        10_000,
                        &mut plugin,
                        0,
                    )
                },
                VSTA_OK
            );
            let mut blocks = ptr::null_mut();
            if take_first {
                assert_eq!(
                    // SAFETY: plugin and output slot are exclusively accessible.
                    unsafe { vsta_plugin_take_blocks(plugin, &mut blocks) },
                    VSTA_OK
                );
            }
            let state = if format == VSTA_PLUGIN_FORMAT_VST2 {
                vec![1, 8]
            } else {
                // Deliberately silent VST3 latency change: no restartComponent.
                vst_audio::state::encode(&[1, 8], &[1, 8]).unwrap()
            };
            assert_eq!(
                // SAFETY: plugin is exclusive and state provides its declared readable range.
                unsafe { vsta_plugin_restore_state(plugin, state.as_ptr(), state.len(), 10_000) },
                VSTA_OK
            );
            if read_plugin_info {
                let mut info = VstaPluginInfo {
                    input_channels: 0,
                    output_channels: 0,
                    sample_rate: 0,
                    block_size: 0,
                    sample_format: -1,
                    latency: 0,
                };
                // SAFETY: live plugin and exclusive output; no simultaneous plugin access.
                assert_eq!(unsafe { vsta_plugin_info(plugin, &mut info) }, VSTA_OK);
                assert_eq!(info.latency, 128);
            }
            if !take_first {
                assert_eq!(
                    // SAFETY: plugin and output slot are exclusively accessible.
                    unsafe { vsta_plugin_take_blocks(plugin, &mut blocks) },
                    VSTA_OK
                );
            }
            let mut info = VstaBlocksInfo {
                input_channels: 0,
                output_channels: 0,
                quantum: 0,
                depth: 0,
                sample_format: -1,
                plugin_latency: 0,
                total_latency: 0,
            };
            // SAFETY: endpoint is exclusively owned and output is writable.
            assert_eq!(unsafe { vsta_blocks_info(blocks, &mut info) }, VSTA_OK);
            assert_eq!(info.plugin_latency, 128);
            assert_eq!(info.quantum, 240);
            assert_eq!(
                info.total_latency,
                (info.depth * info.quantum) as usize + 128
            );
            // SAFETY: live endpoint is freed once after all accesses have finished.
            unsafe { vsta_blocks_free(blocks) };
            // SAFETY: live plugin is freed once after endpoint and control accesses end.
            unsafe { vsta_plugin_free(plugin) };
            // SAFETY: live host is freed once after every host operation ends.
            unsafe { vsta_host_free(host) };
        }
    }
}
