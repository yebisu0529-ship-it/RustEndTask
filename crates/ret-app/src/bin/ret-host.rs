#![windows_subsystem = "windows"]

use std::process::ExitCode;

fn main() -> ExitCode {
    match ret_app::host::run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("ret-host: {err}");
            ExitCode::FAILURE
        }
    }
}
