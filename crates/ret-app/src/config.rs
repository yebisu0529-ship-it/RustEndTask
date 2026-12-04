use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use ret_core::freeze_guard::FreezeGuardConfig;
use ret_core::paths::install_root;

use crate::error::{CliError, CliResult, Context};

pub fn config_path() -> PathBuf {
    install_root().join("config.json")
}

pub fn load_config() -> FreezeGuardConfig {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return FreezeGuardConfig::default();
    };
    serde_json::from_str::<FreezeGuardConfig>(&raw)
        .unwrap_or_default()
        .sanitized()
}

pub fn save_config(cfg: &FreezeGuardConfig) -> CliResult<()> {
    let path = config_path();
    let sanitized = cfg.clone().sanitized();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .context(|| format!("create config dir {}", parent.display()))?;
    }
    if path.exists() {
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(CliError::new(format!(
                "refusing to write through symlink: {}",
                path.display()
            )));
        }
    }
    let json = serde_json::to_string_pretty(&sanitized)?;
    let tmp = path.with_file_name(format!("config.json.tmp.{}", std::process::id()));
    fs::write(&tmp, json).context(|| format!("write temp config {}", tmp.display()))?;
    fs::rename(&tmp, &path)
        .context(|| format!("replace config {} -> {}", tmp.display(), path.display()))?;
    Ok(())
}

pub fn config_mtime() -> Option<SystemTime> {
    fs::metadata(config_path())
        .ok()
        .and_then(|meta| meta.modified().ok())
}
