//! What the answers of the system mean for the user.

pub const NEEDS_APPROVAL: &str = "\
Waiting for your approval in System Settings:
  macOS 15 and later: General > Login Items & Extensions > Camera Extensions
  before:             Privacy & Security > \"AirSub Camera\" was blocked > Allow";

/// Explains a code of `OSSystemExtensionErrorDomain`.
pub fn explain(code: isize) -> Option<&'static str> {
    Some(match code {
        2 => {
            "the app is not signed with the entitlement com.apple.developer.system-extension.install and a provisioning \
             profile that allows it: see docs/camera-macos.md"
        }
        3 => "move \"AirSub Camera.app\" to /Applications and start it from there",
        4..=7 => "the camera extension is missing or damaged: install \"AirSub Camera.app\" again",
        8 => {
            "the signature is not valid: the app and the extension need the same Developer ID and, outside of \
             development, notarization"
        }
        9 => {
            "macOS rejected the camera extension: its bundle or its entitlements are not as they should be"
        }
        10 => "camera extensions are forbidden on this Mac, for example by its administrator",
        11 => "canceled",
        12 => "a newer request replaced this one",
        13 => "an administrator has to approve this",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub struct Installed<'a> {
    pub version: &'a str,
    pub is_enabled: bool,
    pub is_awaiting_approval: bool,
    pub is_uninstalling: bool,
}

pub fn status(installed: &[Installed]) -> String {
    // During an update, the old version may still be there.
    let find = |is_it: fn(&Installed) -> bool| installed.iter().find(|i| is_it(i));
    if let Some(i) = find(|i| i.is_enabled && !i.is_uninstalling) {
        format!("\"AirSub Camera\" {} is active.", i.version)
    } else if find(|i| i.is_awaiting_approval).is_some() {
        format!("\"AirSub Camera\" is not active yet.\n{NEEDS_APPROVAL}")
    } else if find(|i| i.is_uninstalling).is_some() {
        "\"AirSub Camera\" will be gone after the next restart.".into()
    } else if installed.is_empty() {
        "\"AirSub Camera\" is not active.".into()
    } else {
        "\"AirSub Camera\" is installed, but turned off in System Settings.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_errors_say_what_to_do() {
        assert!(explain(3).unwrap().contains("/Applications"));
        assert!(explain(2).unwrap().contains("entitlement"));
        assert!((2..=13).all(|code| explain(code).is_some()));
        assert!([-1, 0, 1, 14].iter().all(|&code| explain(code).is_none()));
    }

    #[test]
    fn only_an_enabled_extension_is_active() {
        let off = Installed {
            version: "1.2",
            is_enabled: false,
            is_awaiting_approval: false,
            is_uninstalling: false,
        };
        let on = Installed {
            is_enabled: true,
            ..off
        };
        let waiting = Installed {
            is_awaiting_approval: true,
            ..off
        };
        let leaving = Installed {
            is_enabled: true,
            is_uninstalling: true,
            ..off
        };
        assert!(status(&[leaving, on]).contains("1.2 is active"));
        assert!(status(&[waiting]).contains("System Settings:"));
        assert!(status(&[leaving]).contains("restart"));
        assert!(status(&[off]).contains("turned off"));
        assert!(status(&[]).contains("is not active."));
    }
}
