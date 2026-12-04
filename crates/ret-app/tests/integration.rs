use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

static HOST_TEST_LOCK: Mutex<()> = Mutex::new(());

fn ret_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ret")
}

fn ret_host_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ret-host")
}

struct HostStopGuard(PathBuf);

impl Drop for HostStopGuard {
    fn drop(&mut self) {
        let _ = Command::new(ret_bin())
            .env("RET_INSTALL_DIR", &self.0)
            .arg("stop")
            .output();
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_pid_alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output();
    let Ok(out) = out else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().any(|line| line.contains(&format!("\"{pid}\"")))
}

#[test]
fn kill_command_terminates_real_process_tree() {
    let mut parent = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "$c = Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -PassThru -WindowStyle Hidden; Write-Output $c.Id; [Console]::Out.Flush(); Start-Sleep 30",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn parent powershell");

    let parent_pid = parent.id();
    let stdout = parent.stdout.take().expect("stdout piped");
    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    reader
        .read_line(&mut first_line)
        .expect("read grandchild pid");
    let grandchild_pid: u32 = first_line
        .trim()
        .parse()
        .expect("valid grandchild pid integer");

    assert!(is_pid_alive(parent_pid), "parent should be alive before kill");
    assert!(
        is_pid_alive(grandchild_pid),
        "grandchild should be alive before kill"
    );

    let out = Command::new(ret_bin())
        .args([
            "kill",
            "--pid",
            &parent_pid.to_string(),
            "--tree",
            "--no-uac",
            "--json",
        ])
        .output()
        .expect("run ret kill");

    let _ = parent.wait();
    let stdout_str = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "ret kill failed: status={:?} stdout={} stderr={}",
        out.status,
        stdout_str,
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_str(&stdout_str).expect("valid kill json");
    let terminated: Vec<u64> = json["terminated"]
        .as_array()
        .expect("terminated array")
        .iter()
        .filter_map(|v| v.as_u64())
        .collect();
    assert!(terminated.contains(&(parent_pid as u64)));
    assert!(terminated.contains(&(grandchild_pid as u64)));

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && (is_pid_alive(parent_pid) || is_pid_alive(grandchild_pid)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!is_pid_alive(parent_pid), "parent should be dead after kill");
    assert!(
        !is_pid_alive(grandchild_pid),
        "grandchild should be dead after tree kill"
    );
}

#[test]
fn kill_command_refuses_protected_system_pid() {
    let out = Command::new(ret_bin())
        .args(["kill", "--pid", "4", "--no-uac"])
        .output()
        .expect("run ret kill on pid 4");
    assert!(!out.status.success(), "must refuse killing System PID 4");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("protected"),
        "expected protected refusal message, got: {stderr}"
    );
}

#[test]
fn host_daemon_lifecycle_and_single_instance_mutex() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();
    let temp_root = std::env::temp_dir().join(format!("ret_host_lifecycle_{}", std::process::id()));
    let _dir_guard = TempDirGuard(temp_root.clone());
    let _guard = HostStopGuard(temp_root.clone());

    let _ = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .arg("stop")
        .output();

    let mut host1 = Command::new(ret_host_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ret-host");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ready_seen = false;
    while Instant::now() < deadline {
        let out = Command::new(ret_bin())
            .env("RET_INSTALL_DIR", &temp_root)
            .args(["status", "--json"])
            .output()
            .expect("run ret status");
        if out.status.success() {
            let val: Value = serde_json::from_slice(&out.stdout).expect("status json");
            if val["state"] == "running" && val["ready"] == true {
                assert!(!val["end_task_label"].as_str().unwrap_or("").is_empty());
                ready_seen = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready_seen, "ret-host should reach ready state within 5s");

    let logs_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["logs", "--lines", "10"])
        .output()
        .expect("run ret logs");
    assert!(logs_out.status.success());
    let logs_txt = String::from_utf8_lossy(&logs_out.stdout);
    assert!(
        logs_txt.contains("host started"),
        "expected host started in logs, got: {logs_txt}"
    );

    // Second instance should detect the mutex and exit immediately without disturbing host1.
    let second = Command::new(ret_host_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .output()
        .expect("spawn second ret-host");
    assert!(second.status.success());

    let stop_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .arg("stop")
        .output()
        .expect("run ret stop");
    assert!(stop_out.status.success());
    let host_status = host1.wait().expect("wait for ret-host exit");
    assert_eq!(
        host_status.code(),
        Some(0),
        "ret-host should exit cleanly with code 0 after ret stop, got: {host_status:?}"
    );

    let after = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["status", "--json"])
        .output()
        .expect("status after stop");
    let after_val: Value = serde_json::from_slice(&after.stdout).expect("after status json");
    assert_eq!(after_val["state"], "stopped");
}

#[test]
fn install_and_uninstall_are_idempotent_in_custom_root() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();

    let temp_root = std::env::temp_dir().join(format!("ret_install_test_{}", std::process::id()));
    let _dir_guard = TempDirGuard(temp_root.clone());
    let _guard = HostStopGuard(temp_root.clone());

    for _ in 0..2 {
        let out = Command::new(ret_bin())
            .env("RET_INSTALL_DIR", &temp_root)
            .args(["install", "--no-startup", "--no-path", "--no-start"])
            .output()
            .expect("run ret install");
        assert!(
            out.status.success(),
            "install failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(temp_root.join("bin").join("ret.exe").is_file());
        assert!(temp_root.join("bin").join("ret-host.exe").is_file());
        assert!(temp_root.join("install-manifest.json").is_file());
    }

    let uninstall_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .arg("uninstall")
        .output()
        .expect("run ret uninstall");
    assert!(
        uninstall_out.status.success(),
        "uninstall failed: {}",
        String::from_utf8_lossy(&uninstall_out.stderr)
    );
    assert!(!temp_root.join("bin").join("ret.exe").exists());
    assert!(!temp_root.join("bin").join("ret-host.exe").exists());
    assert!(!temp_root.exists());
}

#[test]
fn installed_ret_can_uninstall_itself() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();

    let temp_root =
        std::env::temp_dir().join(format!("ret_self_uninstall_test_{}", std::process::id()));
    let _dir_guard = TempDirGuard(temp_root.clone());
    let _guard = HostStopGuard(temp_root.clone());

    let out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["install", "--no-startup", "--no-path", "--no-start"])
        .output()
        .expect("run ret install");
    assert!(
        out.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let installed_ret = temp_root.join("bin").join("ret.exe");
    assert!(installed_ret.is_file());

    let self_uninstall = Command::new(&installed_ret)
        .env("RET_INSTALL_DIR", &temp_root)
        .arg("uninstall")
        .output()
        .expect("run installed ret.exe uninstall");
    assert!(
        self_uninstall.status.success(),
        "self-uninstall failed: {}",
        String::from_utf8_lossy(&self_uninstall.stderr)
    );

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && temp_root.exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !installed_ret.exists(),
        "installed ret.exe should be removed after self-uninstall"
    );
    assert!(
        !temp_root.exists(),
        "install root should be completely removed after self-uninstall"
    );
}

#[test]
fn installed_ret_in_custom_dir_can_uninstall_without_env_var() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();

    let temp_root = std::env::temp_dir().join(format!(
        "ret_custom_uninstall_no_env_{}",
        std::process::id()
    ));
    let _dir_guard = TempDirGuard(temp_root.clone());
    let _guard = HostStopGuard(temp_root.clone());

    let out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["install", "--no-startup", "--no-path", "--no-start"])
        .output()
        .expect("run ret install");
    assert!(
        out.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let installed_ret = temp_root.join("bin").join("ret.exe");
    assert!(installed_ret.is_file());

    // Invoke installed ret.exe with RET_INSTALL_DIR explicitly removed; it must auto-detect `temp_root`.
    let self_uninstall = Command::new(&installed_ret)
        .env_remove("RET_INSTALL_DIR")
        .arg("uninstall")
        .output()
        .expect("run installed ret.exe uninstall without RET_INSTALL_DIR");
    assert!(
        self_uninstall.status.success(),
        "custom self-uninstall without env var failed: {}",
        String::from_utf8_lossy(&self_uninstall.stderr)
    );

    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && temp_root.exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !temp_root.exists(),
        "custom install root should be completely removed without RET_INSTALL_DIR"
    );
}

#[test]
fn uninstall_ignores_tampered_manifest_paths() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();

    let temp_root =
        std::env::temp_dir().join(format!("ret_tampered_manifest_{}", std::process::id()));
    let decoy_dir =
        std::env::temp_dir().join(format!("ret_tampered_decoy_{}", std::process::id()));
    let _dir_guard = TempDirGuard(temp_root.clone());
    let _decoy_guard = TempDirGuard(decoy_dir.clone());
    let _guard = HostStopGuard(temp_root.clone());

    fs::create_dir_all(&decoy_dir).expect("create decoy dir");
    let decoy_file = decoy_dir.join("keep-me.txt");
    fs::write(&decoy_file, b"important").expect("write decoy file");

    let out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["install", "--no-startup", "--no-path", "--no-start"])
        .output()
        .expect("run ret install");
    assert!(
        out.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Overwrite install-manifest.json with out-of-root paths; uninstall must ignore them.
    let tampered = serde_json::json!({
        "bin_dir": decoy_dir,
        "files": [decoy_file, temp_root.join("..").join(decoy_dir.file_name().unwrap()).join("keep-me.txt")],
        "startup_registered": false,
        "path_updated": false
    });
    fs::write(
        temp_root.join("install-manifest.json"),
        serde_json::to_string_pretty(&tampered).unwrap(),
    )
    .expect("write tampered manifest");

    let uninstall_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .arg("uninstall")
        .output()
        .expect("run ret uninstall");
    assert!(
        uninstall_out.status.success(),
        "uninstall failed: {}",
        String::from_utf8_lossy(&uninstall_out.stderr)
    );

    assert!(
        decoy_file.is_file(),
        "decoy file outside install root must never be deleted"
    );
    assert!(!temp_root.join("bin").join("ret.exe").exists());
    assert!(!temp_root.join("bin").join("ret-host.exe").exists());
    assert!(!temp_root.exists());
}

#[test]
fn i18n_and_doctor_cli_json_outputs() {
    let out_auto = Command::new(ret_bin())
        .args(["i18n", "--json"])
        .output()
        .expect("ret i18n --json");
    assert!(out_auto.status.success());
    let auto_val: Value = serde_json::from_slice(&out_auto.stdout).expect("i18n json");
    let end_task = auto_val["strings"]["end_task"].as_str().unwrap_or("");
    assert!(!end_task.is_empty());

    let out_en = Command::new(ret_bin())
        .args(["i18n", "--lang", "en", "--json"])
        .output()
        .expect("ret i18n --lang en");
    let en_val: Value = serde_json::from_slice(&out_en.stdout).expect("en i18n json");
    assert_eq!(en_val["strings"]["end_task"], "End task");

    let out_tw = Command::new(ret_bin())
        .args(["i18n", "--lang", "zh-TW", "--json"])
        .output()
        .expect("ret i18n --lang zh-TW");
    let tw_val: Value = serde_json::from_slice(&out_tw.stdout).expect("tw i18n json");
    assert_eq!(tw_val["strings"]["end_task"], "結束工作");

    let doc = Command::new(ret_bin())
        .args(["doctor", "--json"])
        .output()
        .expect("ret doctor --json");
    assert!(doc.status.success());
    let doc_val: Value = serde_json::from_slice(&doc.stdout).expect("doctor json");
    assert!(doc_val["host_status"]["language_tag"].is_string());
    assert!(doc_val["preferred_ui_languages"].is_array());

    let probe = Command::new(ret_bin())
        .args(["probe-taskbar", "--json"])
        .output()
        .expect("ret probe-taskbar --json");
    assert!(probe.status.success());
    let probe_val: Value = serde_json::from_slice(&probe.stdout).expect("probe-taskbar json");
    assert!(probe_val["running_window_count"].is_u64());
    assert!(probe_val["buttons"].is_array());
}

#[test]
fn freeze_guard_cli_persists_config_in_custom_install_dir() {
    let _lock = HOST_TEST_LOCK.lock().unwrap();
    let temp_root =
        std::env::temp_dir().join(format!("ret_freeze_cfg_test_{}", std::process::id()));
    let _dir_guard = TempDirGuard(temp_root.clone());

    let set_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args([
            "freeze-guard",
            "--mode",
            "auto-kill",
            "--threshold",
            "6",
            "--countdown",
            "3",
            "--snooze",
            "45",
            "--ignore-exe",
            "Game.exe",
            "--json",
        ])
        .output()
        .expect("run ret freeze-guard set");
    assert!(
        set_out.status.success(),
        "freeze-guard set failed: {}",
        String::from_utf8_lossy(&set_out.stderr)
    );
    let cfg_val: Value = serde_json::from_slice(&set_out.stdout).expect("freeze-guard json");
    assert_eq!(cfg_val["mode"], "auto_kill");
    assert_eq!(cfg_val["threshold_secs"], 6);
    assert_eq!(cfg_val["auto_kill_countdown_secs"], 3);
    assert_eq!(cfg_val["snooze_secs"], 45);
    assert_eq!(cfg_val["ignored_exes"], serde_json::json!(["game.exe"]));
    assert!(temp_root.join("config.json").is_file());

    let status_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args(["status", "--json"])
        .output()
        .expect("ret status --json");
    assert!(status_out.status.success());
    let status_val: Value = serde_json::from_slice(&status_out.stdout).expect("status json");
    assert_eq!(status_val["freeze_guard"]["mode"], "auto_kill");
    assert_eq!(status_val["freeze_guard"]["threshold_secs"], 6);

    let unignore_out = Command::new(ret_bin())
        .env("RET_INSTALL_DIR", &temp_root)
        .args([
            "freeze-guard",
            "--mode",
            "prompt",
            "--unignore-exe",
            "GAME.EXE",
            "--json",
        ])
        .output()
        .expect("run ret freeze-guard unignore");
    assert!(unignore_out.status.success());
    let next_val: Value = serde_json::from_slice(&unignore_out.stdout).expect("unignore json");
    assert_eq!(next_val["mode"], "prompt");
    assert_eq!(next_val["ignored_exes"], serde_json::json!([]));
}
