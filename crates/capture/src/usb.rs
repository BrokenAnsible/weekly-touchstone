//! Which USB device a picture or a sound comes from, as Linux describes it in `/sys`.

use std::fs;
use std::path::{Path, PathBuf};

/// Something plugged into a USB port.
#[derive(Debug, Clone, PartialEq)]
pub struct UsbDevice {
    /// Its folder in `/sys`, which is different after replugging elsewhere.
    pub path: PathBuf,
    pub name: String,
}

/// Everything plugged in, leaving out the computer's own USB controllers.
pub fn usb_devices() -> Vec<UsbDevice> {
    list(Path::new("/sys/bus/usb/devices"))
}

fn list(dir: &Path) -> Vec<UsbDevice> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut devices: Vec<UsbDevice> = entries
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with("usb"))
        .filter_map(|entry| {
            let path = fs::canonicalize(entry.path()).ok()?;
            let read = |file: &str| {
                let text = fs::read_to_string(path.join(file)).ok()?;
                Some(text.trim().to_string())
            };
            let ids = format!("{}:{}", read("idVendor")?, read("idProduct")?);
            let name = match (read("manufacturer"), read("product")) {
                (Some(maker), Some(product)) => format!("{maker} {product} ({ids})"),
                (None, Some(product)) => format!("{product} ({ids})"),
                _ => format!("unnamed device ({ids})"),
            };
            Some(UsbDevice { path, name })
        })
        .collect();
    devices.sort_by(|a, b| a.path.cmp(&b.path));
    devices
}

/// The USB device behind a video device such as `/dev/video2`.
pub fn of_video(device: &Path) -> Option<PathBuf> {
    let name = device.file_name()?;
    above(
        &Path::new("/sys/class/video4linux")
            .join(name)
            .join("device"),
    )
}

/// The nearest folder above `path` that is a USB device, and not just one part of it.
fn above(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    path.ancestors()
        .find(|folder| folder.join("idVendor").is_file())
        .map(Path::to_path_buf)
}

/// A switch inside the USB device that keeps its sound off, such as `Digital In`. The
/// desktop's own volume settings do not show these.
#[derive(Debug, Clone, PartialEq)]
pub struct OffSwitch {
    pub card: String,
    pub name: String,
}

/// The switches that are off, or none if that cannot be told.
pub fn off_switches(usb: &Path) -> Vec<OffSwitch> {
    card_number(usb, Path::new("/sys/class/sound"))
        .and_then(|card| read_switches(&card).ok())
        .unwrap_or_default()
}

fn read_switches(card: &str) -> alsa::Result<Vec<OffSwitch>> {
    let controls = alsa::hctl::HCtl::new(&format!("hw:{card}"), false)?;
    controls.load()?;
    let mut off = Vec::new();
    for control in controls.elem_iter() {
        let id = control.get_id()?;
        let name = id.get_name()?;
        let is_on = control.read()?.get_boolean(0);
        if name.ends_with("Capture Switch") && is_on == Some(false) {
            off.push(OffSwitch {
                card: card.into(),
                name: name.into(),
            });
        }
    }
    Ok(off)
}

/// The name of the sound card inside this USB device, such as
/// `usb-MACROSILICON_USB_Video-02`.
pub fn sound_card_name(usb: &Path) -> Option<String> {
    card_name(
        usb,
        Path::new("/sys/class/sound"),
        Path::new("/dev/snd/by-id"),
    )
}

fn card_name(usb: &Path, cards: &Path, names: &Path) -> Option<String> {
    let card = card_number(usb, cards)?;
    let control = format!("controlC{card}");
    fs::read_dir(names).ok()?.flatten().find_map(|entry| {
        let target = fs::read_link(entry.path()).ok()?;
        let same = target.file_name()?.to_str()? == control;
        same.then(|| entry.file_name().to_string_lossy().into_owned())
    })
}

fn card_number(usb: &Path, cards: &Path) -> Option<String> {
    fs::read_dir(cards).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let number = name.strip_prefix("card")?.to_string();
        let same = above(&entry.path().join("device")).as_deref() == Some(usb);
        same.then_some(number)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A pretend `/sys` with a capture card on one port and a webcam without sound on
    /// another, laid out the way Linux does it.
    #[test]
    fn picture_and_sound_meet_at_the_usb_device() {
        let root = std::env::temp_dir().join(format!("touchstone-usb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let make = |path: &str| {
            let path = root.join(path);
            fs::create_dir_all(&path).unwrap();
            path
        };
        let card = make("devices/usb1/1-3");
        let webcam = make("devices/usb1/1-4");
        for (device, product) in [(&card, "USB Video"), (&webcam, "Camera")] {
            fs::write(device.join("idVendor"), "534d\n").unwrap();
            fs::write(device.join("idProduct"), "2109\n").unwrap();
            fs::write(device.join("product"), format!("{product}\n")).unwrap();
        }
        make("devices/usb1/1-3/1-3:1.0/video4linux/video2");
        make("devices/usb1/1-3/1-3:1.2/sound/card2");
        make("devices/usb1/1-4/1-4:1.0");
        let (sound, names, bus) = (make("class/sound"), make("by-id"), make("bus"));
        make("class/sound/card2");
        symlink(
            root.join("devices/usb1/1-3/1-3:1.2"),
            sound.join("card2/device"),
        )
        .unwrap();
        symlink("../controlC2", names.join("usb-MACROSILICON_USB_Video-02")).unwrap();
        symlink(&card, bus.join("1-3")).unwrap();
        symlink(&webcam, bus.join("1-4")).unwrap();
        make("bus/usb1");

        let card = fs::canonicalize(card).unwrap();
        let webcam = fs::canonicalize(webcam).unwrap();
        let from_video = above(&root.join("devices/usb1/1-3/1-3:1.0"));
        let found = card_name(&card, &sound, &names);
        let none = card_name(&webcam, &sound, &names);
        let listed: Vec<String> = list(&bus).into_iter().map(|d| d.name).collect();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(from_video, Some(card));
        assert_eq!(found.as_deref(), Some("usb-MACROSILICON_USB_Video-02"));
        assert_eq!(none, None);
        assert_eq!(listed, ["USB Video (534d:2109)", "Camera (534d:2109)"]);
    }
}
