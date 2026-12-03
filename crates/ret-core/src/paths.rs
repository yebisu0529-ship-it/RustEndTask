use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "RustEndTask";

pub fn default_install_root() -> PathBuf {
    local_app_data_dir().join(APP_DIR_NAME)
}

/// Detect a portable/custom install root when running from `<root>\bin\<exe>`
/// alongside an existing `install-manifest.json` in `<root>`.
pub fn install_root_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let bin_dir = exe_path.parent()?;
    let bin_name = bin_dir.file_name()?.to_str()?;
    if !bin_name.eq_ignore_ascii_case("bin") {
        return None;
    }
    let root = bin_dir.parent()?;
    if root.join("install-manifest.json").is_file() {
        Some(root.to_path_buf())
    } else {
        None
    }
}

pub fn install_root() -> PathBuf {
    if let Some(custom) = std::env::var_os("RET_INSTALL_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(detected) = install_root_from_exe(&exe) {
            return detected;
        }
    }
    default_install_root()
}

fn local_app_data_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(local);
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(profile).join("AppData").join("Local");
    }
    PathBuf::from(".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn install_root_ends_with_app_dir_by_default() {
        let prev = std::env::var_os("RET_INSTALL_DIR");
        std::env::remove_var("RET_INSTALL_DIR");
        let root = install_root();
        assert_eq!(
            root.file_name().and_then(|s| s.to_str()),
            Some(APP_DIR_NAME)
        );
        if let Some(val) = prev {
            std::env::set_var("RET_INSTALL_DIR", val);
        }
    }

    #[test]
    fn install_root_from_exe_detects_manifest_root_only() {
        let temp_root =
            std::env::temp_dir().join(format!("ret_paths_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_root);
        let bin_dir = temp_root.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let fake_exe = bin_dir.join("ret.exe");
        fs::write(&fake_exe, b"").unwrap();

        // Without install-manifest.json, must return None.
        assert_eq!(install_root_from_exe(&fake_exe), None);

        // With install-manifest.json in <root>, detects <root>.
        fs::write(temp_root.join("install-manifest.json"), b"{}").unwrap();
        assert_eq!(
            install_root_from_exe(&fake_exe).as_deref(),
            Some(temp_root.as_path())
        );

        // Non-"bin" parent (e.g. target\release) must never trigger.
        let release_exe = temp_root.join("release").join("ret.exe");
        assert_eq!(install_root_from_exe(&release_exe), None);

        let _ = fs::remove_dir_all(&temp_root);
    }
}
