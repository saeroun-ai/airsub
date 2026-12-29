//! Which camera, which of its picture sizes, and which way to other programs.

use anyhow::{Result, bail, ensure};

use super::protocol::NAME;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Stays the same as long as the camera is in the same socket.
    pub id: String,
    pub name: String,
    /// False for cameras that other programs make up.
    pub is_hardware: bool,
}

/// airsub's own camera must not be its input. Windows 11 lists it with a note after the name, such as "(Windows Virtual
/// Camera)".
pub fn is_own(name: &str) -> bool {
    let name = name.trim();
    name.get(..NAME.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(NAME))
        && !name[NAME.len()..].starts_with(char::is_alphanumeric)
}

/// How other programs get the pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// A virtual camera of Windows 11, for all programs.
    MediaFoundation,
    /// A filter that programs load into themselves. Not all do.
    DirectShow,
}

/// What this computer has.
#[derive(Clone, Copy, Debug)]
pub struct System {
    pub build: u32,
    /// Whether the Media Foundation source is registered.
    pub has_source: bool,
    /// Whether the DirectShow filter is registered.
    pub has_filter: bool,
}

/// The first one with virtual cameras.
const WINDOWS_11: u32 = 22000;

/// The way that `camera.output` stands for, and a warning if there is a better one. A way that was asked for is never
/// replaced by another.
pub fn output(wanted: &str, system: System) -> Result<(Output, Option<&'static str>)> {
    let System {
        build,
        has_source,
        has_filter,
    } = system;
    let is_11 = build >= WINDOWS_11;
    let wanted = wanted.trim();
    let is = |name: &str| wanted.eq_ignore_ascii_case(name);
    if is("mf") {
        ensure!(
            is_11,
            "camera.output \"mf\" needs Windows 11; use \"directshow\""
        );
        ensure!(has_source, "{NOT_INSTALLED}");
        return Ok((Output::MediaFoundation, None));
    }
    if is("directshow") {
        ensure!(
            has_filter || !is_11,
            "the DirectShow camera is not installed: on Windows 11, run install.ps1 -DirectShow once as an administrator, \
             see docs/camera-windows.md"
        );
        ensure!(has_filter, "{NOT_INSTALLED}");
        return Ok((Output::DirectShow, None));
    }
    ensure!(
        is("auto") || is(NAME),
        "unknown camera.output \"{wanted}\": Windows has \"auto\" (the same as \"{NAME}\"), \"mf\" and \"directshow\""
    );
    if is_11 && has_source {
        return Ok((Output::MediaFoundation, None));
    }
    ensure!(has_filter, "{NOT_INSTALLED}");
    Ok((Output::DirectShow, is_11.then_some(OLD_INSTALLATION)))
}

const NOT_INSTALLED: &str = "\"AirSub Camera\" is not installed: run install.ps1 once as an administrator, \
     see docs/camera-windows.md";
const OLD_INSTALLATION: &str = "only the DirectShow camera is installed, which browsers may not list: \
     run install.ps1 again as an administrator to fix this, see docs/camera-windows.md";

/// One line per device: the name, or the id and the name if other devices have the same one.
pub fn lines(devices: &[Device]) -> Vec<String> {
    let line = |device: &Device| {
        let namesakes = devices.iter().filter(|d| d.name == device.name).count();
        if namesakes > 1 || device.name.is_empty() {
            format!("{}  ({})", device.id, device.name)
        } else {
            device.name.clone()
        }
    };
    devices.iter().map(line).collect()
}

/// `default`, or an id, a name, a line from [`lines`] or a part of a name, whichever fits exactly one device. Never
/// settles for another device than the one asked for.
pub fn find(devices: &[Device], wanted: &str) -> Result<usize> {
    let wanted = wanted.trim();
    ensure!(
        !is_own(wanted),
        "\"{NAME}\" is what airsub itself offers to other programs; choose another camera.device"
    );
    let listed = lines(devices);
    let available = || match listed.as_slice() {
        [] => "Windows reports no camera at all".into(),
        lines => format!("available:\n  {}", lines.join("\n  ")),
    };
    if wanted == "default" {
        return match devices.iter().position(|d| d.is_hardware) {
            Some(i) => Ok(i),
            None => bail!("no physical camera found; {}", available()),
        };
    }
    let lower = wanted.to_lowercase();
    let is_same = |s: &str| s.to_lowercase() == lower;
    let rules: [&dyn Fn(usize) -> bool; 3] = [
        &|i| is_same(&devices[i].id) || is_same(&listed[i]),
        &|i| is_same(&devices[i].name),
        &|i| !lower.is_empty() && devices[i].name.to_lowercase().contains(&lower),
    ];
    for rule in rules {
        let mut found = (0..devices.len()).filter(|&i| rule(i));
        match (found.next(), found.next()) {
            (Some(i), None) => return Ok(i),
            (Some(_), Some(_)) => bail!("several cameras match \"{wanted}\"; {}", available()),
            _ => {}
        }
    }
    bail!("no camera matches \"{wanted}\"; {}", available())
}

/// A picture size that a camera offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    /// Costs time to decode, and some quality.
    pub is_compressed: bool,
}

/// How badly the mode suits the wanted picture. Too few pixels or pictures count the most, more than needed a little.
pub fn cost(mode: &Mode, width: u32, height: u32, fps: u32) -> f32 {
    let (from, to) = (
        (mode.width.max(1) as f32, mode.height.max(1) as f32),
        (width as f32, height as f32),
    );
    let scale = (to.0 / from.0).min(to.1 / from.1);
    // Relative to the wanted picture, bars excluded from what the camera contributes.
    let area = (to.0 * to.1).max(1.0);
    let useful = from.0 * from.1 * scale.min(1.0).powi(2);
    let excess = from.0 * from.1 / area - useful / area;
    let bars = 1.0 - from.0 * from.1 * scale * scale / area;
    let missing = (1.0 - useful / area - bars).max(0.0);
    let slow = (1.0 - (mode.fps + 0.5) / fps as f32).max(0.0);
    let fast = (mode.fps / fps as f32 - 1.0).max(0.0);
    let compressed = if mode.is_compressed { 0.05 } else { 0.0 };
    2.0 * missing + 2.0 * slow + 0.5 * bars + 0.1 * excess + 0.02 * fast + compressed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, is_hardware: bool) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            is_hardware,
        }
    }

    fn devices() -> Vec<Device> {
        vec![
            device(r"\\?\swd#1", "Studio Virtual", false),
            device(r"\\?\usb#1", "HD Webcam", true),
            device(r"\\?\usb#2", "Capture", true),
            device(r"\\?\usb#3", "Capture", true),
            device(r"\\?\usb#4", "HD Webcam Pro", true),
        ]
    }

    #[test]
    fn finds_by_id_name_line_and_part() {
        let devices = devices();
        for (wanted, expected) in [
            ("default", 1),
            (r"\\?\USB#3", 3),
            ("hd webcam", 1),
            (" HD Webcam Pro ", 4),
            ("studio", 0),
            ("pro", 4),
        ] {
            assert_eq!(find(&devices, wanted).unwrap(), expected, "{wanted}");
        }
        for (i, line) in lines(&devices).iter().enumerate() {
            assert_eq!(find(&devices, line).unwrap(), i, "{line}");
            let is_id = line.starts_with(&devices[i].id);
            assert!(is_id || line.starts_with(&devices[i].name));
        }
    }

    #[test]
    fn never_replaces_a_camera_by_another() {
        let devices = devices();
        for (wanted, expected) in [
            ("Capture", "several"),
            ("webcam", "several"),
            ("Webcam 3000", "no camera matches"),
            ("", "no camera matches"),
            ("airsub camera", "itself"),
            ("AirSub Camera (Windows Virtual Camera)", "itself"),
        ] {
            let error = find(&devices, wanted).unwrap_err().to_string();
            assert!(error.contains(expected), "{wanted}: {error}");
        }
        let error = find(&devices, "x").unwrap_err().to_string();
        assert!(error.contains(r"\\?\usb#2  (Capture)"), "{error}");
        assert!(find(&[], "default").is_err());
        assert!(find(&devices[..1], "default").is_err(), "not physical");
    }

    #[test]
    fn airsubs_own_camera_is_recognized_with_what_windows_adds() {
        for own in [
            "AirSub Camera",
            " airsub camera ",
            "AirSub Camera (Windows Virtual Camera)",
            "AirSub Camera, Windows Virtual Camera",
            "AirSub Camera Windows Virtual Camera",
        ] {
            assert!(is_own(own), "{own}");
        }
        for other in [
            "",
            "AirSub",
            "HD Webcam",
            "AirSub Cameras",
            "My AirSub Camera",
            "에어섭 카메라 카메라",
        ] {
            assert!(!is_own(other), "{other}");
        }
    }

    #[test]
    fn every_output_leads_to_one_way_or_to_a_reason() {
        use Output::{DirectShow, MediaFoundation};
        const SETUP: &str = "\"AirSub Camera\" is not installed: run install.ps1 once";
        const WARNING: &str = "run install.ps1 again";
        type Expected = std::result::Result<(Output, bool), &'static str>;
        // Windows build, Media Foundation source, DirectShow filter; `auto`, `mf`, `directshow`.
        type Row = (u32, bool, bool, [Expected; 3]);
        let mf = Ok((MediaFoundation, false));
        let show = Ok((DirectShow, false));
        let old = Err("needs Windows 11; use \"directshow\"");
        let extra = Err("install.ps1 -DirectShow");
        let rows: [Row; 9] = [
            (19045, false, false, [Err(SETUP), old, Err(SETUP)]),
            (19045, false, true, [show, old, show]),
            (19045, true, false, [Err(SETUP), old, Err(SETUP)]),
            (21999, true, true, [show, old, show]),
            (22000, false, false, [Err(SETUP), Err(SETUP), extra]),
            (
                22000,
                false,
                true,
                [Ok((DirectShow, true)), Err(SETUP), show],
            ),
            (22000, true, false, [mf, mf, extra]),
            (22000, true, true, [mf, mf, show]),
            (26100, true, true, [mf, mf, show]),
        ];
        for (build, has_source, has_filter, expected) in rows {
            let system = System {
                build,
                has_source,
                has_filter,
            };
            let names = [
                ("auto", 0),
                (" AUTO ", 0),
                ("airsub camera", 0),
                ("mf", 1),
                ("MF ", 1),
                ("directshow", 2),
                ("DirectShow", 2),
            ];
            for (name, i) in names {
                match (output(name, system), expected[i]) {
                    (Ok((way, warning)), Ok((expected, is_warning))) => {
                        assert_eq!(way, expected, "{name}, {system:?}");
                        assert_eq!(warning.is_some(), is_warning, "{name}, {system:?}");
                        assert!(warning.is_none_or(|w| w.contains(WARNING)));
                    }
                    (Err(e), Err(expected)) => {
                        assert!(e.to_string().contains(expected), "{name}, {system:?}: {e}");
                    }
                    (got, _) => panic!("{name}, {system:?}: {got:?}"),
                }
            }
            for name in ["", "pipewire", "AirSub Camera 2", "obs"] {
                let error = output(name, system).unwrap_err().to_string();
                for part in ["camera.output", "auto", NAME, "mf", "directshow"] {
                    assert!(error.contains(part), "{error}");
                }
            }
        }
    }

    #[test]
    fn picks_the_mode_that_suits_best() {
        let mode = |width, height, fps, is_compressed| Mode {
            width,
            height,
            fps,
            is_compressed,
        };
        let usual = [
            mode(640, 480, 30.0, false),
            mode(1280, 720, 10.0, false),
            mode(1920, 1080, 5.0, false),
            mode(1280, 720, 30.0, true),
            mode(1280, 720, 60.0, true),
            mode(1920, 1080, 30.0, true),
            mode(1280, 960, 30.0, true),
            mode(320, 240, 30.0, false),
        ];
        let best = |modes: &[Mode], width, height, fps| {
            let cost = |m: &Mode| cost(m, width, height, fps);
            *modes
                .iter()
                .min_by(|a, b| cost(a).total_cmp(&cost(b)))
                .unwrap()
        };
        assert_eq!(best(&usual, 1280, 720, 30), usual[3]);
        assert_eq!(best(&usual, 1280, 720, 60), usual[4]);
        assert_eq!(best(&usual, 1920, 1080, 30), usual[5]);
        assert_eq!(best(&usual, 640, 480, 30), usual[0]);
        // Uncompressed is better if the rest is the same.
        let raw = mode(1280, 720, 29.97, false);
        assert_eq!(best(&[usual[3], raw], 1280, 720, 30), raw);
        // Scaling down a little beats scaling up.
        assert_eq!(best(&usual, 1024, 576, 30), usual[3]);
    }
}
