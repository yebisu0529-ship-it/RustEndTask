pub mod cli;
pub mod config;
pub mod diag;
pub mod error;
pub mod freeze_ui;
pub mod hook;
pub mod host;
pub mod i18n_win;
pub mod install;
pub mod killer;
pub mod overlay_ui;
pub mod reg;
pub mod win_probe;

use std::process::ExitCode;

use clap::Parser;
use ret_core::freeze_guard::FreezeGuardMode;
use ret_core::i18n::Language;
use ret_core::paths::install_root;
use serde::Serialize;

use crate::cli::{Cli, Commands, FreezeModeArg};
use crate::error::{CliError, CliResult};
use crate::i18n_win::{detect_windows_ui_language, query_preferred_ui_languages};
use crate::install::{is_in_user_path, is_startup_enabled};
use crate::overlay_ui::detect_system_dark_mode;

#[derive(Debug, Serialize)]
struct I18nReport {
    language_tag: String,
    preferred_ui_languages: Vec<String>,
    default_ui_lang_id: String,
    strings: ret_core::i18n::Strings,
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    install_root: String,
    installed: bool,
    host_status: host::HostStatusReport,
    dark_mode: bool,
    startup_registered: bool,
    in_user_path: bool,
    preferred_ui_languages: Vec<String>,
    default_ui_lang_id: String,
}

pub fn run_cli() -> CliResult<ExitCode> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Install(args) => {
            let report = install::install(&args)?;
            let lang = detect_windows_ui_language();
            println!("{}", lang.strings().install_done);
            println!(
                "root={} started={} startup={} path={}",
                report.root.display(),
                report.started,
                report.startup_registered,
                report.path_updated
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Uninstall => {
            let report = install::uninstall()?;
            println!(
                "uninstalled root={} removed_files={} startup_removed={} path_removed={}",
                report.root.display(),
                report.removed_files,
                report.startup_removed,
                report.path_removed
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Start => {
            host::start_default()?;
            println!("ret-host started");
            Ok(ExitCode::SUCCESS)
        }
        Commands::Stop => {
            let stopped = host::stop_with_timeout(std::time::Duration::from_secs(4))?;
            println!(
                "{}",
                if stopped {
                    "ret-host stopped"
                } else {
                    "ret-host was not running"
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Status(args) => {
            let report = host::status_report();
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "state={:?} ready={} lang={} label=\"{}\"",
                    report.state, report.ready, report.language_tag, report.end_task_label
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Run => host::run(),
        Commands::Kill(args) => {
            let outcome = killer::kill_pids(&args.pids, args.tree, !args.no_uac)?;
            if !args.silent {
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&outcome)?);
                } else {
                    println!(
                        "terminated={:?} access_denied={:?} skipped_protected={:?} uac={}",
                        outcome.terminated,
                        outcome.access_denied,
                        outcome.skipped_protected,
                        outcome.escalated_via_uac
                    );
                }
            }
            let any_action = !outcome.terminated.is_empty() || outcome.escalated_via_uac;
            if !any_action && !outcome.skipped_protected.is_empty() {
                return Err(CliError::new(format!(
                    "refused to terminate protected process(es): {:?}",
                    outcome.skipped_protected
                )));
            }
            if !any_action && !outcome.access_denied.is_empty() {
                return Err(CliError::new(format!(
                    "access denied terminating process(es): {:?}",
                    outcome.access_denied
                )));
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::I18n(args) => {
            let (preferred, lang_id) = query_preferred_ui_languages();
            let lang = match args.lang.as_deref() {
                Some(tag) => Language::from_tag(tag)
                    .ok_or_else(|| CliError::new(format!("unsupported language tag: {tag}")))?,
                None => detect_windows_ui_language(),
            };
            let report = I18nReport {
                language_tag: lang.tag().to_string(),
                preferred_ui_languages: preferred,
                default_ui_lang_id: format!("0x{lang_id:04X}"),
                strings: *lang.strings(),
            };
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "lang={} end_task=\"{}\" tooltip=\"{}\"",
                    report.language_tag, report.strings.end_task, report.strings.tray_tooltip
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Doctor(args) => {
            let root = install_root();
            let bin_dir = root.join("bin");
            let installed = bin_dir.join("ret.exe").is_file() && bin_dir.join("ret-host.exe").is_file();
            let (preferred, lang_id) = query_preferred_ui_languages();
            let report = DoctorReport {
                install_root: root.display().to_string(),
                installed,
                host_status: host::status_report(),
                dark_mode: detect_system_dark_mode(),
                startup_registered: is_startup_enabled().unwrap_or(false),
                in_user_path: is_in_user_path(&bin_dir).unwrap_or(false),
                preferred_ui_languages: preferred,
                default_ui_lang_id: format!("0x{lang_id:04X}"),
            };
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "installed={} state={:?} lang={} label=\"{}\" dark={} startup={} path={}",
                    report.installed,
                    report.host_status.state,
                    report.host_status.language_tag,
                    report.host_status.end_task_label,
                    report.dark_mode,
                    report.startup_registered,
                    report.in_user_path
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Logs(args) => {
            let path = diag::log_path();
            println!("log={}", path.display());
            for line in diag::read_tail_lines(args.lines) {
                println!("{line}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::ProbeTaskbar(args) => {
            let report = win_probe::probe_all_taskbar_buttons();
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "running_windows={} buttons={}",
                    report.running_window_count,
                    report.buttons.len()
                );
                for btn in &report.buttons {
                    let target_info = btn
                        .matched_target
                        .as_ref()
                        .map(|t| format!("pids={:?} tier={:?}", t.root_pids, t.match_tier))
                        .unwrap_or_else(|| "none".to_string());
                    println!(
                        "  [{}] rect=({},{},{},{}) cls={} aid={} name=\"{}\" -> {}",
                        btn.taskbar_class,
                        btn.rect.left,
                        btn.rect.top,
                        btn.rect.right,
                        btn.rect.bottom,
                        btn.class_name,
                        btn.automation_id,
                        btn.name,
                        target_info
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::FreezeGuard(args) => {
            let mut cfg = config::load_config();
            let mut changed = false;
            if let Some(mode) = args.mode {
                cfg.mode = match mode {
                    FreezeModeArg::Prompt => FreezeGuardMode::Prompt,
                    FreezeModeArg::AutoKill => FreezeGuardMode::AutoKill,
                    FreezeModeArg::Off => FreezeGuardMode::Off,
                };
                changed = true;
            }
            if let Some(t) = args.threshold {
                cfg.threshold_secs = t;
                changed = true;
            }
            if let Some(c) = args.countdown {
                cfg.auto_kill_countdown_secs = c;
                changed = true;
            }
            if let Some(s) = args.snooze {
                cfg.snooze_secs = s;
                changed = true;
            }
            for exe in &args.ignore_exe {
                if cfg.add_ignored_exe(exe) {
                    changed = true;
                }
            }
            for exe in &args.unignore_exe {
                if cfg.remove_ignored_exe(exe) {
                    changed = true;
                }
            }
            cfg = cfg.sanitized();
            if changed {
                config::save_config(&cfg)?;
            }
            if args.json {
                println!("{}", serde_json::to_string_pretty(&cfg)?);
            } else {
                println!(
                    "mode={:?} threshold={}s countdown={}s snooze={}s ignored={:?}",
                    cfg.mode,
                    cfg.threshold_secs,
                    cfg.auto_kill_countdown_secs,
                    cfg.snooze_secs,
                    cfg.ignored_exes
                );
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
