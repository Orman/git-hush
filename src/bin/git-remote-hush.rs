//! Started by git itself for `hush::` URLs.
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [_, url] = args.as_slice() else {
        eprintln!("git runs this program by itself for hush:: URLs.\nTo get started: git hush setup <url>");
        return ExitCode::from(2);
    };
    match git_hush::helper::run(url.strip_prefix("hush::").unwrap_or(url)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hush: {e:#}");
            ExitCode::FAILURE
        }
    }
}
