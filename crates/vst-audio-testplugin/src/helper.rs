#![allow(unsafe_code)]

//! Default-off helper-process fixture for worker process-group teardown.

use std::process::{Command, Stdio};

const HELPER_EXECUTABLE: &str = "VST_AUDIO_TEST_HELPER_EXECUTABLE";
const HELPER_STAY_ALIVE: &str = "VST_AUDIO_TEST_HELPER_STAY_ALIVE";
const HELPER_TEST: &str = "drop_removes_helper_after_worker_leader_exits";

// Same constructor layout as ctor 1.0.13's documented expansion. This library
// is dlopened by an already-running worker, not linked into the application.
// SAFETY: the platform loader expects a static C-ABI, no-argument function
// pointer in this initialization section; spawn_helper has exactly that ABI.
#[used]
#[cfg_attr(
    any(target_os = "linux", target_os = "android"),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(
    target_os = "macos",
    unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs")
)]
static INITIALIZE: extern "C" fn() = spawn_helper;

extern "C" fn spawn_helper() {
    let Some(path) = std::env::var_os("VST_AUDIO_TEST_SPAWN_HELPER") else {
        return;
    };
    let Some(executable) = std::env::var_os(HELPER_EXECUTABLE) else {
        return;
    };
    // No process_group override: the helper must inherit the worker's group.
    // Null stdio and exec's CLOEXEC handling avoid keeping worker IPC alive.
    // The selected integration-test mode has a finite 60-second lifetime.
    let Ok(mut helper) = Command::new(executable)
        .args([
            "--exact",
            HELPER_TEST,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER_STAY_ALIVE, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if std::fs::write(path, format!("{} {}\n", std::process::id(), helper.id())).is_err() {
        let _ = helper.kill();
        let _ = helper.wait();
    }
    // Intentionally leave the helper alive when the plugin/worker exits.
}
