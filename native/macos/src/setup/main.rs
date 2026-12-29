//! The program of "AirSub Camera.app": turns the camera extension inside of the app on and off, when the user says so.
//! macOS accepts that only from the app that contains the extension, and only from /Applications.

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod messages;
#[cfg(target_os = "macos")]
mod request;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Activate,
    Deactivate,
    Status,
}

const USAGE: &str = "\
Turns \"AirSub Camera\", the virtual camera of airsub, on or off.

Usage: airsub-camera [activate | deactivate | status]

Without an argument, a window asks what to do. Activating needs your approval in System Settings.";

/// `None`: ask in a window.
fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Action>, String> {
    // Finder used to add an argument of its own.
    let Some(first) = args.find(|a| !a.starts_with("-psn_")) else {
        return Ok(None);
    };
    let action = match first.as_str() {
        "activate" => Action::Activate,
        "deactivate" => Action::Deactivate,
        "status" => Action::Status,
        _ => return Err(USAGE.into()),
    };
    match args.next() {
        None => Ok(Some(action)),
        Some(_) => Err(USAGE.into()),
    }
}

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match parse(args.into_iter()).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("airsub-camera: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "macos")]
fn run(action: Option<Action>) -> Result<(), String> {
    match action {
        Some(action) => request::run(action, |message| println!("{message}"))
            .map(|message| println!("{message}")),
        None => request::ask(),
    }
}

#[cfg(not(target_os = "macos"))]
fn run(_: Option<Action>) -> Result<(), String> {
    Err("only for macOS".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |args: &[&str]| parse(args.iter().map(|a| a.to_string()));
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&["-psn_0_12345"]), Ok(None));
        assert_eq!(parse(&["activate"]), Ok(Some(Action::Activate)));
        assert_eq!(parse(&["deactivate"]), Ok(Some(Action::Deactivate)));
        assert_eq!(parse(&["status"]), Ok(Some(Action::Status)));
        for wrong in [&["install"][..], &["activate", "now"], &["--activate"]] {
            assert!(parse(wrong).unwrap_err().contains("Usage:"));
        }
    }
}
