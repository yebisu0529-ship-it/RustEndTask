use std::process::ExitCode;

fn main() -> ExitCode {
    match ret_app::run_cli() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("ret: {err}");
            ExitCode::FAILURE
        }
    }
}
