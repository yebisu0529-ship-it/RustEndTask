use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "ret",
    version,
    about = "RustEndTask: right-click any Windows taskbar app to End Task immediately"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Install binaries to %LOCALAPPDATA%\RustEndTask\bin, register startup & PATH, and start ret-host
    Install(InstallArgs),
    /// Stop ret-host, remove startup & PATH entries, and delete installed binaries
    Uninstall,
    /// Start the background ret-host daemon
    Start,
    /// Stop the running ret-host daemon
    Stop,
    /// Report daemon status and Windows UI language
    Status(JsonArgs),
    /// Run the daemon in the foreground for debugging
    Run,
    /// Force-kill one or more PIDs (and optionally their child process trees)
    Kill(KillArgs),
    /// Show localized UI strings resolved from Windows display language or --lang override
    I18n(I18nArgs),
    /// Run environment checks (Windows build, UI language, theme, startup, PATH, daemon)
    Doctor(JsonArgs),
    /// Show recent daemon diagnostic logs
    Logs(LogsArgs),
    /// Inspect live taskbar buttons and how they match running windows
    ProbeTaskbar(JsonArgs),
    /// View or configure proactive Freeze Guard settings
    FreezeGuard(FreezeGuardArgs),
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    #[arg(long)]
    pub no_startup: bool,
    #[arg(long)]
    pub no_path: bool,
    #[arg(long)]
    pub no_start: bool,
}

#[derive(Debug, Args)]
pub struct JsonArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum FreezeModeArg {
    Prompt,
    #[value(alias = "auto_kill")]
    AutoKill,
    Off,
}

#[derive(Debug, Args)]
pub struct FreezeGuardArgs {
    #[arg(long, value_enum)]
    pub mode: Option<FreezeModeArg>,
    #[arg(long)]
    pub threshold: Option<u64>,
    #[arg(long)]
    pub countdown: Option<u64>,
    #[arg(long)]
    pub snooze: Option<u64>,
    #[arg(long = "ignore-exe")]
    pub ignore_exe: Vec<String>,
    #[arg(long = "unignore-exe")]
    pub unignore_exe: Vec<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct LogsArgs {
    #[arg(long, default_value_t = 40)]
    pub lines: usize,
}

#[derive(Debug, Args)]
pub struct I18nArgs {
    #[arg(long)]
    pub lang: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct KillArgs {
    #[arg(long = "pid", required = true)]
    pub pids: Vec<u32>,
    #[arg(long)]
    pub tree: bool,
    #[arg(long)]
    pub no_uac: bool,
    #[arg(long)]
    pub silent: bool,
    #[arg(long)]
    pub json: bool,
}
