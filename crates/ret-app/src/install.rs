use std::fs;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use ret_core::paths::install_root;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::cli::InstallArgs;
use crate::error::{CliError, CliResult, Context};
use crate::host;
use crate::reg::{self, wide_null};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "RustEndTask";
const ENVIRONMENT_KEY: &str = "Environment";
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[derive(Debug, Serialize, Deserialize)]
pub struct InstallManifest {
    pub bin_dir: PathBuf,
    pub files: Vec<PathBuf>,
    pub startup_registered: bool,
    pub path_updated: bool,
}

#[derive(Debug, Serialize)]
pub struct InstallReport {
    pub root: PathBuf,
    pub started: bool,
    pub startup_registered: bool,
    pub path_updated: bool,
}

#[derive(Debug, Serialize)]
pub struct UninstallReport {
    pub root: PathBuf,
    pub removed_files: usize,
    pub startup_removed: bool,
    pub path_removed: bool,
}

fn manifest_path(root: &Path) -> PathBuf {
    root.join("install-manifest.json")
}

fn is_reparse_or_link(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

fn check_safe_path(path: &Path) -> CliResult<()> {
    if path.exists() {
        let meta = fs::symlink_metadata(path)?;
        if is_reparse_or_link(&meta) {
            return Err(CliError::new(format!(
                "refusing to operate on symlink/reparse point: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn broadcast_environment_change() {
    let env_w = wide_null("Environment");
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(env_w.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut result),
        );
    }
}

pub fn is_in_user_path(bin_dir: &Path) -> CliResult<bool> {
    let target = bin_dir.to_string_lossy().to_string();
    let Some((current, _)) = reg::read_hkcu_string(ENVIRONMENT_KEY, "Path")? else {
        return Ok(false);
    };
    Ok(current
        .split(';')
        .map(str::trim)
        .any(|part| part.eq_ignore_ascii_case(&target)))
}

fn add_to_user_path(bin_dir: &Path) -> CliResult<bool> {
    let target = bin_dir.to_string_lossy().to_string();
    let existing = reg::read_hkcu_string(ENVIRONMENT_KEY, "Path")?;
    let (current, is_expand) = match existing {
        Some((val, ty)) => (val, ty == 2),
        None => (String::new(), false),
    };
    let already = current
        .split(';')
        .map(str::trim)
        .any(|part| part.eq_ignore_ascii_case(&target));
    if already {
        return Ok(false);
    }
    let next = if current.trim().is_empty() {
        target
    } else if current.trim_end().ends_with(';') {
        format!("{}{}", current.trim_end(), target)
    } else {
        format!("{};{}", current.trim_end(), target)
    };
    reg::write_hkcu_string(ENVIRONMENT_KEY, "Path", &next, is_expand)?;
    broadcast_environment_change();
    Ok(true)
}

fn remove_from_user_path(bin_dir: &Path) -> CliResult<bool> {
    let target = bin_dir.to_string_lossy().to_string();
    let Some((current, ty)) = reg::read_hkcu_string(ENVIRONMENT_KEY, "Path")? else {
        return Ok(false);
    };
    let parts: Vec<&str> = current
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(&target))
        .collect();
    let next = parts.join(";");
    if next == current.trim() {
        return Ok(false);
    }
    if next.is_empty() {
        let _ = reg::delete_hkcu_value(ENVIRONMENT_KEY, "Path")?;
    } else {
        reg::write_hkcu_string(ENVIRONMENT_KEY, "Path", &next, ty == 2)?;
    }
    broadcast_environment_change();
    Ok(true)
}

fn paths_equal_ci(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca
            .to_string_lossy()
            .eq_ignore_ascii_case(&cb.to_string_lossy());
    }
    a.to_string_lossy()
        .eq_ignore_ascii_case(&b.to_string_lossy())
}

fn copy_staged(src: &Path, dst: &Path) -> CliResult<()> {
    if !src.is_file() {
        return Err(CliError::new(format!("missing binary: {}", src.display())));
    }
    check_safe_path(dst)?;
    if dst.exists() && paths_equal_ci(src, dst) {
        return Ok(());
    }
    let tmp = dst.with_extension("exe.tmp");
    fs::copy(src, &tmp).context(|| format!("copy {} -> {}", src.display(), tmp.display()))?;
    fs::rename(&tmp, dst).context(|| format!("rename {} -> {}", tmp.display(), dst.display()))?;
    Ok(())
}

pub fn is_startup_enabled() -> CliResult<bool> {
    Ok(reg::read_hkcu_string(RUN_KEY, RUN_VALUE)?.is_some())
}

pub fn set_startup_enabled(enable: bool) -> CliResult<()> {
    if enable {
        let installed_host = install_root().join("bin").join("ret-host.exe");
        let host_dst = if installed_host.is_file() {
            installed_host
        } else {
            std::env::current_exe()?
        };
        let cmd = format!("\"{}\"", host_dst.display());
        reg::write_hkcu_string(RUN_KEY, RUN_VALUE, &cmd, false)
    } else {
        let _ = reg::delete_hkcu_value(RUN_KEY, RUN_VALUE)?;
        Ok(())
    }
}

pub fn install(args: &InstallArgs) -> CliResult<InstallReport> {
    let exe = std::env::current_exe().context(|| "cannot locate ret.exe".to_string())?;
    let host_src = exe.with_file_name("ret-host.exe");
    let root = install_root();
    check_safe_path(&root)?;
    let bin_dir = root.join("bin");
    check_safe_path(&bin_dir)?;
    fs::create_dir_all(&bin_dir)?;

    let _ = host::stop_with_timeout(Duration::from_secs(4))?;

    let ret_dst = bin_dir.join("ret.exe");
    let host_dst = bin_dir.join("ret-host.exe");
    copy_staged(&exe, &ret_dst)?;
    copy_staged(&host_src, &host_dst)?;

    let startup_registered = if !args.no_startup {
        let cmd = format!("\"{}\"", host_dst.display());
        reg::write_hkcu_string(RUN_KEY, RUN_VALUE, &cmd, false)?;
        true
    } else {
        false
    };

    let path_updated = if !args.no_path {
        add_to_user_path(&bin_dir)?
    } else {
        false
    };

    let manifest = InstallManifest {
        bin_dir: bin_dir.clone(),
        files: vec![ret_dst, host_dst.clone()],
        startup_registered,
        path_updated,
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    fs::write(manifest_path(&root), manifest_json)?;

    let started = if !args.no_start {
        host::start_host_exe(&host_dst)?;
        true
    } else {
        false
    };

    Ok(InstallReport {
        root,
        started,
        startup_registered,
        path_updated,
    })
}

fn schedule_self_delete(file_to_delete: &Path, bin_dir: &Path, root: &Path) {
    let script = "Start-Sleep -Milliseconds 200; \
                  for ($i = 0; $i -lt 15; $i++) { \
                      try { \
                          if (Test-Path -LiteralPath $env:RET_CLEAN_FILE) { [IO.File]::Delete($env:RET_CLEAN_FILE) }; \
                          break \
                      } catch { Start-Sleep -Milliseconds 150 } \
                  }; \
                  try { [IO.Directory]::Delete($env:RET_CLEAN_BIN) } catch {}; \
                  try { [IO.Directory]::Delete($env:RET_CLEAN_ROOT) } catch {}";
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
        .env("RET_CLEAN_FILE", file_to_delete)
        .env("RET_CLEAN_BIN", bin_dir)
        .env("RET_CLEAN_ROOT", root)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn uninstall() -> CliResult<UninstallReport> {
    let root = install_root();
    check_safe_path(&root)?;
    let mpath = manifest_path(&root);
    check_safe_path(&mpath)?;
    if !mpath.is_file() {
        return Err(CliError::new(format!(
            "install manifest not found at {}; refusing unverified cleanup",
            mpath.display()
        )));
    }
    let manifest: InstallManifest = serde_json::from_str(&fs::read_to_string(&mpath)?)?;

    // Derive expected layout directly from `root` rather than trusting paths inside the manifest.
    let canon_root = fs::canonicalize(&root)?;
    let bin_dir = root.join("bin");
    check_safe_path(&bin_dir)?;
    if bin_dir.exists() {
        let meta = fs::symlink_metadata(&bin_dir)?;
        if is_reparse_or_link(&meta) || !meta.is_dir() {
            return Err(CliError::new(format!(
                "refusing to operate on non-directory or symlink bin dir: {}",
                bin_dir.display()
            )));
        }
        let canon_bin = fs::canonicalize(&bin_dir)?;
        if !canon_bin.starts_with(&canon_root) {
            return Err(CliError::new(format!(
                "bin dir escapes install root: {}",
                bin_dir.display()
            )));
        }
    }

    let _ = host::stop_with_timeout(Duration::from_secs(4))?;

    let host_dst = bin_dir.join("ret-host.exe");
    let expected_run_cmd = format!("\"{}\"", host_dst.display());
    let startup_points_here = reg::read_hkcu_string(RUN_KEY, RUN_VALUE)?
        .is_some_and(|(val, _)| val.trim().eq_ignore_ascii_case(&expected_run_cmd));
    let startup_removed = if manifest.startup_registered || startup_points_here {
        reg::delete_hkcu_value(RUN_KEY, RUN_VALUE)?
    } else {
        false
    };
    let path_removed = remove_from_user_path(&bin_dir)?;

    let self_exe = std::env::current_exe().ok();
    let mut deferred_self_file: Option<PathBuf> = None;
    let mut removed_files = 0usize;

    for path in [bin_dir.join("ret.exe"), host_dst] {
        if path.exists() {
            let meta = fs::symlink_metadata(&path)?;
            if !is_reparse_or_link(&meta)
                && meta.is_file()
                && fs::canonicalize(&path).is_ok_and(|canon| canon.starts_with(&canon_root))
            {
                let is_self = self_exe
                    .as_ref()
                    .is_some_and(|cur| paths_equal_ci(cur, &path));
                if is_self {
                    let old_path = path.with_extension("exe.old");
                    if old_path.exists() {
                        let old_meta = fs::symlink_metadata(&old_path)?;
                        if !is_reparse_or_link(&old_meta) && old_meta.is_file() {
                            let _ = fs::remove_file(&old_path);
                        }
                    }
                    fs::rename(&path, &old_path)?;
                    deferred_self_file = Some(old_path);
                    removed_files += 1;
                } else {
                    fs::remove_file(&path)?;
                    removed_files += 1;
                }
            }
        }
    }

    for extra in [
        mpath,
        root.join("config.json"),
        root.join("ret-host.log"),
        root.join("ret-host.log.1"),
    ] {
        if extra.exists() {
            if let Ok(meta) = fs::symlink_metadata(&extra) {
                if !is_reparse_or_link(&meta) && meta.is_file() {
                    let _ = fs::remove_file(&extra);
                }
            }
        }
    }

    if bin_dir.exists() {
        let _ = fs::remove_dir(&bin_dir);
    }
    let _ = fs::remove_dir(&root);

    if let Some(old_file) = deferred_self_file {
        schedule_self_delete(&old_file, &bin_dir, &root);
    }

    Ok(UninstallReport {
        root,
        removed_files,
        startup_removed,
        path_removed,
    })
}
