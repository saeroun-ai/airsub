//! Which camera, which of its modes and which of its pictures. Uses only the standard library, so that it can be tested
//! on any system.

use super::shared::fit;

pub struct Device {
    pub id: String,
    pub name: String,
    /// The camera that airsub itself provides. Taking pictures from it would show airsub its own output.
    pub is_ours: bool,
    /// Made by another program, such as OBS.
    pub is_virtual: bool,
}

/// `wanted` is empty or `default`, an id, or (part of) a name. An error says what to do, and is never replaced by some
/// other camera.
pub fn choose(
    devices: &[Device],
    system_default: Option<&str>,
    wanted: &str,
) -> Result<usize, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() || wanted == "default" {
        let is_physical = |d: &&Device| !d.is_ours && !d.is_virtual;
        let is_default = |d: &Device| Some(d.id.as_str()) == system_default;
        return devices
            .iter()
            .position(|d| is_default(d) && is_physical(&d))
            .or_else(|| devices.iter().position(|d| is_physical(&d)))
            .ok_or_else(|| {
                "no camera found: connect one, or set camera.device to \"test\"".into()
            });
    }
    let lower = wanted.to_lowercase();
    let rules: [&dyn Fn(&Device) -> bool; 3] = [
        &|d| d.id == wanted,
        &|d| d.name.to_lowercase() == lower,
        &|d| d.name.to_lowercase().contains(&lower),
    ];
    for is_match in rules {
        let found: Vec<_> = (0..devices.len())
            .filter(|&i| is_match(&devices[i]))
            .collect();
        match *found {
            [] => {}
            [i] if devices[i].is_ours => {
                return Err(format!(
                    "\"{wanted}\" is the camera that airsub provides, not one it can take pictures from"
                ));
            }
            [i] => return Ok(i),
            _ => {
                return Err(format!(
                    "more than one camera matches \"{wanted}\": set camera.device to an id from the list of cameras"
                ));
            }
        }
    }
    Err(format!(
        "no camera \"{wanted}\": is it connected? The list of cameras shows what camera.device can be"
    ))
}

#[derive(Clone, Copy, Debug)]
pub struct Mode {
    pub width: usize,
    pub height: usize,
    pub max_fps: f64,
}

/// The mode that shows the most in a picture of this size, and of those the one with the least to scale.
pub fn best_mode(modes: &[Mode], width: usize, height: usize, fps: f64) -> Option<usize> {
    /// Large uncompressed modes of USB cameras can be as slow as 5 pictures per second.
    const SMOOTH: f64 = 23.5;
    let key = |m: &Mode| {
        let is_smooth = m.max_fps >= fps.min(SMOOTH);
        let (_, _, w, h) = fit((m.width, m.height), (width, height));
        let area = m.width * m.height;
        let rate = m.max_fps.min(fps).round() as usize;
        (is_smooth, (w * h).min(area), usize::MAX - area, rate)
    };
    // max_by_key would take the last of equal ones.
    (0..modes.len()).rev().max_by_key(|&i| key(&modes[i]))
}

/// Leaves out pictures of a camera that is faster than asked for.
pub struct Pacer {
    period: f64,
    next: f64,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        Self {
            period: 1.0 / f64::from(fps.max(1)),
            next: 0.0,
        }
    }

    /// Whether to use the picture that came at `now`, in seconds.
    pub fn is_due(&mut self, now: f64) -> bool {
        // Cameras are not exact.
        if now < self.next - self.period / 4.0 {
            return false;
        }
        let is_late = now > self.next + self.period;
        self.next = self.period + if is_late { now } else { self.next };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            is_ours: name == "AirSub Camera",
            is_virtual: name.contains("Virtual") || name == "AirSub Camera",
        }
    }

    fn devices() -> Vec<Device> {
        vec![
            device("1", "AirSub Camera"),
            device("2", "OBS Virtual Camera"),
            device("3", "FaceTime HD Camera"),
            device("4", "C920"),
            device("5", "C920"),
            device("6", "C920 Pro"),
        ]
    }

    #[test]
    fn the_default_is_a_physical_camera() {
        let devices = devices();
        assert_eq!(choose(&devices, Some("4"), "default"), Ok(3));
        assert_eq!(choose(&devices, Some("4"), ""), Ok(3));
        for other in [Some("1"), Some("2"), Some("gone"), None] {
            assert_eq!(choose(&devices, other, "default"), Ok(2));
        }
        let error = choose(&devices[..2], Some("1"), "default").unwrap_err();
        assert!(error.contains("no camera found"), "{error}");
    }

    #[test]
    fn a_named_camera_is_that_one_or_an_error() {
        let devices = devices();
        assert_eq!(choose(&devices, None, "5"), Ok(4));
        assert_eq!(choose(&devices, None, "facetime"), Ok(2));
        assert_eq!(choose(&devices, None, "c920 pro"), Ok(5));
        assert_eq!(choose(&devices, None, "OBS Virtual Camera"), Ok(1));
        for (wanted, expected) in [
            ("C920", "more than one"),
            ("camera", "more than one"),
            ("Logitech", "no camera \"Logitech\""),
            ("AirSub Camera", "that airsub provides"),
            ("1", "that airsub provides"),
        ] {
            let error = choose(&devices, Some("3"), wanted).unwrap_err();
            assert!(error.contains(expected), "{wanted}: {error}");
        }
    }

    #[test]
    fn modes_fill_the_picture_without_needless_pixels() {
        let mode = |width, height, max_fps| Mode {
            width,
            height,
            max_fps,
        };
        let modes = [
            mode(640, 480, 30.0),
            mode(1280, 960, 30.0),
            mode(1920, 1080, 30.0),
            mode(1280, 720, 30.0),
            mode(1280, 720, 60.0),
            mode(1280, 720, 60.0),
            mode(3840, 2160, 5.0),
        ];
        let best = |width, height, fps| best_mode(&modes, width, height, fps);
        assert_eq!(best(1280, 720, 60.0), Some(4));
        assert_eq!(best(1280, 720, 30.0), Some(3));
        assert_eq!(best(1920, 1080, 60.0), Some(2));
        assert_eq!(best(3840, 2160, 30.0), Some(2));
        assert_eq!(best(3840, 2160, 5.0), Some(6));
        assert_eq!(best(640, 480, 30.0), Some(0));
        assert_eq!(best(640, 360, 30.0), Some(3));
        assert_eq!(best_mode(&modes[6..], 640, 360, 30.0), Some(0));
        assert_eq!(best_mode(&[], 640, 360, 30.0), None);
    }

    #[test]
    fn pictures_are_paced() {
        let count = |fps, camera: f64| {
            let mut pacer = Pacer::new(fps);
            (0..camera as usize * 10)
                .filter(|&i| pacer.is_due(100.0 + i as f64 / camera))
                .count()
        };
        assert_eq!(count(30, 30.0), 300);
        assert_eq!(count(30, 29.0), 290);
        assert_eq!(count(60, 30.0), 300);
        assert!((299..=301).contains(&count(30, 60.0)));
        assert!((299..=302).contains(&count(30, 50.0)));
        // Uneven, but no slower for it.
        let mut pacer = Pacer::new(30);
        let shaky = (0..300).map(|i| (i as f64 + [0.0, 0.2, -0.2][i % 3]) / 30.0);
        assert_eq!(shaky.filter(|&t| pacer.is_due(t)).count(), 300);
        // No burst after a pause.
        assert!(pacer.is_due(60.0) && !pacer.is_due(60.01) && pacer.is_due(60.04));
    }
}
