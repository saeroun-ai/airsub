//! Which cameras there are, and which one the settings mean.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::convert;
use super::v4l2::Device;
use crate::camera::NAME;
use crate::config::CameraConfig;

/// A device node that pictures can come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    /// `/dev/videoN`. The number may change when cameras are plugged in.
    pub node: PathBuf,
    pub name: String,
    /// Names that stay the same: first the one for the camera itself, then the one for where it is plugged in.
    pub links: Vec<String>,
    /// v4l2loopback: filled by another program, such as one for a phone's camera.
    pub is_loopback: bool,
    /// Whether it sends pictures in color that airsub can read. Infrared cameras for logging in do not.
    pub is_usable: bool,
}

impl Camera {
    /// What to write in the settings.
    pub fn id(&self) -> String {
        match self.links.first() {
            Some(link) => link.clone(),
            None => self.node.display().to_string(),
        }
    }

    /// The id comes first, as `camera.device` accepts it.
    pub fn label(&self) -> String {
        match self.links.first() {
            Some(id) => format!("{id}  {} ({})", self.name, self.node.display()),
            None => format!("{}  {}", self.node.display(), self.name),
        }
    }

    /// airsub's own output, or that of another airsub. The name is enough: reading back the subtitles is never wanted.
    fn is_own(&self) -> bool {
        self.name == NAME
    }

    /// Whether to offer it, and to choose it without being told to.
    fn is_physical(&self) -> bool {
        !self.is_loopback && !self.is_own() && self.is_usable
    }

    fn has_id(&self, wanted: &str) -> bool {
        let file = Path::new(wanted).file_name().and_then(|n| n.to_str());
        let is_link = |link: &String| {
            wanted == link || (wanted.starts_with("/dev/v4l/") && file == Some(link))
        };
        Path::new(wanted) == self.node || wanted == self.label() || self.links.iter().any(is_link)
    }
}

/// `video12` -> 12
fn number(node: &str) -> Option<u32> {
    let digits = node.strip_prefix("video")?;
    let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| digits.parse().ok())?
}

/// The names of the video device nodes in the order of their numbers.
pub fn nodes(directory: &Path) -> io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        // The kernel module is loaded with the first device.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut nodes = BTreeMap::new();
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if let Some(number) = number(&name) {
            nodes.insert(number, name);
        }
    }
    Ok(nodes.into_values().collect())
}

/// Finds the links that udev makes in `directory`: from the node's name to the link's.
fn links(directory: &Path) -> BTreeMap<String, String> {
    let mut links = BTreeMap::new();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let (Ok(target), Ok(link)) = (entry.path().read_link(), entry.file_name().into_string())
        else {
            continue;
        };
        let Some(node) = target.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Some devices have several links in a directory. Always take the same one.
        let first = links.entry(node.to_owned()).or_insert(link.clone());
        if link < *first {
            *first = link;
        }
    }
    links
}

/// Looks at every video device, without turning any on.
pub fn find() -> Result<Vec<Camera>> {
    let names = nodes(Path::new("/sys/class/video4linux")).context("cannot look for cameras")?;
    let links = ["by-id", "by-path"].map(|d| links(&Path::new("/dev/v4l").join(d)));
    let mut cameras = Vec::new();
    for name in names {
        let node = Path::new("/dev").join(&name);
        let device = match Device::open(&node) {
            Ok(device) => device,
            Err(e) => {
                let hint = match e.kind() {
                    io::ErrorKind::PermissionDenied => " (is your user in the group `video`?)",
                    _ => "",
                };
                log::warn!("cannot open {}: {e}{hint}", node.display());
                continue;
            }
        };
        // Others are for metadata, output, radio and so on.
        if device.capability.is_capture() {
            let mut formats = device.formats().into_iter();
            cameras.push(Camera {
                node,
                name: device.capability.name(),
                links: links.iter().filter_map(|l| l.get(&name).cloned()).collect(),
                is_loopback: device.capability.is_loopback(),
                is_usable: formats.any(|f| convert::preference(f).is_some()),
            });
        }
    }
    Ok(cameras)
}

/// The physical ones, as `airsub --list-cameras` shows them.
pub fn labels(cameras: &[Camera]) -> Vec<String> {
    let physical = cameras.iter().filter(|c| c.is_physical());
    physical.map(Camera::label).collect()
}

/// Finds the camera that the settings name. Never chooses another one instead.
pub fn select<'a>(cameras: &'a [Camera], wanted: &str) -> Result<&'a Camera> {
    let available = || match labels(cameras) {
        labels if labels.is_empty() => "no camera was found".to_owned(),
        labels => format!("available:\n  {}", labels.join("\n  ")),
    };
    if wanted == CameraConfig::DEFAULT_DEVICE {
        let mut physical = cameras.iter().filter(|c| c.is_physical());
        return physical.next().context(
            "no camera was found. Plug one in, or set camera.device to \"test\" for a test picture",
        );
    }
    let by_id = cameras.iter().find(|c| c.has_id(wanted));
    let camera = match by_id {
        Some(camera) => camera,
        None => {
            let named: Vec<_> = cameras.iter().filter(|c| c.name == wanted).collect();
            match named[..] {
                [camera] => camera,
                [] => bail!("there is no camera \"{wanted}\"; {}", available()),
                _ => bail!(
                    "several cameras are called \"{wanted}\", so use an id; {}",
                    available()
                ),
            }
        }
    };
    if camera.is_own() {
        bail!("\"{wanted}\" is the virtual camera of airsub itself; choose a real one");
    }
    if !camera.is_usable {
        bail!("\"{wanted}\" sends no pictures in a format that airsub can read");
    }
    Ok(camera)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn camera(number: u32, name: &str, links: &[&str]) -> Camera {
        Camera {
            node: format!("/dev/video{number}").into(),
            name: name.into(),
            links: links.iter().map(|l| l.to_string()).collect(),
            is_loopback: false,
            is_usable: true,
        }
    }

    fn loopback(number: u32, name: &str) -> Camera {
        Camera {
            is_loopback: true,
            ..camera(number, name, &[])
        }
    }

    fn cameras() -> Vec<Camera> {
        let infrared = Camera {
            is_usable: false,
            ..camera(1, "Infrared", &["usb-IR-video-index0"])
        };
        vec![
            loopback(0, "Phone"),
            infrared,
            camera(2, "Webcam", &["usb-A-video-index0", "pci-1-video-index0"]),
            camera(4, "Webcam", &["usb-B-video-index0", "pci-2-video-index0"]),
            camera(6, "Integrated", &[]),
            loopback(10, NAME),
        ]
    }

    fn selected(wanted: &str) -> Result<String> {
        let cameras = cameras();
        select(&cameras, wanted).map(|c| c.node.display().to_string())
    }

    #[test]
    fn the_default_is_the_first_physical_camera_with_colors() {
        assert_eq!(selected("default").unwrap(), "/dev/video2");
        let none = select(&cameras()[..2], "default").unwrap_err().to_string();
        assert!(none.contains("no camera was found"), "{none}");
    }

    #[test]
    fn every_way_to_name_a_camera() {
        for wanted in [
            "usb-B-video-index0",
            "pci-2-video-index0",
            "/dev/v4l/by-id/usb-B-video-index0",
            "/dev/v4l/by-path/pci-2-video-index0",
            "/dev/video4",
            "usb-B-video-index0  Webcam (/dev/video4)",
        ] {
            assert_eq!(selected(wanted).unwrap(), "/dev/video4", "{wanted}");
        }
        assert_eq!(selected("Integrated").unwrap(), "/dev/video6");
        assert_eq!(selected("Phone").unwrap(), "/dev/video0");
    }

    #[test]
    fn a_named_camera_is_never_replaced() {
        for (wanted, expected) in [
            ("usb-C-video-index0", "there is no camera"),
            ("/dev/video", "there is no camera"),
            ("/tmp/usb-B-video-index0", "there is no camera"),
            ("webcam", "there is no camera"),
            ("", "there is no camera"),
            ("Webcam", "several cameras"),
            ("Infrared", "format"),
            ("/dev/video10", "airsub itself"),
            (NAME, "airsub itself"),
        ] {
            let error = selected(wanted).unwrap_err().to_string();
            assert!(error.contains(expected), "{wanted}: {error}");
        }
    }

    /// Whatever the driver, and even if there is nothing else.
    #[test]
    fn the_virtual_camera_is_never_an_input() {
        for own in [loopback(4, NAME), camera(4, NAME, &["usb-X-video-index0"])] {
            let cameras = [own];
            assert!(labels(&cameras).is_empty());
            let default = select(&cameras, "default").unwrap_err().to_string();
            assert!(default.contains("no camera was found"), "{default}");
            for wanted in [NAME, "/dev/video4", &cameras[0].id(), &cameras[0].label()] {
                let error = select(&cameras, wanted).unwrap_err().to_string();
                assert!(error.contains("airsub itself"), "{wanted}: {error}");
            }
        }
    }

    #[test]
    fn listed_lines_select_what_they_show() {
        let cameras = cameras();
        let labels = labels(&cameras);
        assert_eq!(labels.len(), 3);
        for label in labels {
            let id = label.split("  ").next().unwrap();
            let camera = select(&cameras, id).unwrap();
            assert_eq!(camera, select(&cameras, &label).unwrap());
            assert_eq!(camera.id(), id);
        }
    }

    #[test]
    fn nodes_are_in_numeric_order() {
        let directory = tempfile::tempdir().unwrap();
        for name in [
            "video10",
            "video2",
            "video0",
            "videoX",
            "video",
            "v4l-subdev0",
        ] {
            std::fs::write(directory.path().join(name), "").unwrap();
        }
        let nodes_found = nodes(directory.path()).unwrap();
        assert_eq!(nodes_found, ["video0", "video2", "video10"]);
        assert!(nodes(&directory.path().join("missing")).unwrap().is_empty());
        assert_eq!(number("video4294967296"), None);
    }

    #[test]
    fn links_lead_to_nodes() {
        let directory = tempfile::tempdir().unwrap();
        for (link, target) in [
            ("pci-usbv2-video-index0", "../../video2"),
            ("pci-usb-video-index0", "../../video2"),
            ("other", "../../video4"),
        ] {
            symlink(target, directory.path().join(link)).unwrap();
        }
        std::fs::write(directory.path().join("file"), "").unwrap();
        let links_found = links(directory.path());
        assert_eq!(links_found.len(), 2);
        assert_eq!(links_found["video2"], "pci-usb-video-index0");
        assert!(links(&directory.path().join("missing")).is_empty());
    }
}
