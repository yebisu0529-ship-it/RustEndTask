use std::path::PathBuf;

pub const APP_DIR_NAME: &str = "RustEndTask";

pub fn install_root() -> PathBuf {
    if let Some(custom) = std::env::var_os("RET_INSTALL_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    local_app_data_dir().join(APP_DIR_NAME)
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
}
