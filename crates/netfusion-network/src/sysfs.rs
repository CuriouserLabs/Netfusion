//! Adapter discovery from `/sys/class/net` and udev's runtime database.
//!
//! The root directories are injectable so the parsing can be tested against a fake tree.

use netfusion_core::{AdapterInfo, AdapterKind, LinkState};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SysfsReader {
    /// Normally `/sys/class/net`.
    pub net_root: PathBuf,
    /// Normally `/run/udev/data` (files are named `n<ifindex>`).
    pub udev_root: PathBuf,
}

impl Default for SysfsReader {
    fn default() -> Self {
        Self { net_root: "/sys/class/net".into(), udev_root: "/run/udev/data".into() }
    }
}

fn read_trim(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl SysfsReader {
    pub fn new(net_root: impl Into<PathBuf>, udev_root: impl Into<PathBuf>) -> Self {
        Self { net_root: net_root.into(), udev_root: udev_root.into() }
    }

    /// Names of all interfaces currently present (sorted).
    pub fn interface_names(&self) -> Vec<String> {
        let mut v: Vec<String> = match fs::read_dir(&self.net_root) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        };
        v.sort();
        v
    }

    pub fn read_adapter(&self, name: &str) -> AdapterInfo {
        let dir = self.net_root.join(name);
        let is_virtual = fs::read_link(&dir).map(|t| t.to_string_lossy().contains("/virtual/")).unwrap_or(false);
        let kind = if name == "lo" {
            AdapterKind::Loopback
        } else if dir.join("wireless").exists() || dir.join("phy80211").exists() {
            AdapterKind::Wifi
        } else if is_virtual {
            AdapterKind::Virtual
        } else if read_trim(&dir.join("type")).as_deref() == Some("1") && dir.join("device").exists() {
            AdapterKind::Ethernet
        } else {
            AdapterKind::Other
        };

        let device_real = fs::canonicalize(dir.join("device")).ok();
        let is_usb = device_real.as_ref().map(|p| p.to_string_lossy().contains("/usb")).unwrap_or(false);
        let driver = fs::read_link(dir.join("device/driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let link_speed_mbps = read_trim(&dir.join("speed")).and_then(|s| s.parse::<i64>().ok()).filter(|v| *v > 0).map(|v| v as u32);
        let ifindex = read_trim(&dir.join("ifindex")).and_then(|s| s.parse::<u32>().ok());

        let mut model = ifindex.and_then(|i| self.udev_model(i));
        if model.is_none() {
            model = device_real.as_deref().and_then(usb_descriptor_model);
        }

        AdapterInfo {
            name: name.to_string(),
            kind,
            mac: read_trim(&dir.join("address")).filter(|m| m != "00:00:00:00:00:00"),
            model,
            driver,
            is_usb,
            link_state: read_trim(&dir.join("operstate")).map(|s| LinkState::parse(&s)).unwrap_or_default(),
            mtu: read_trim(&dir.join("mtu")).and_then(|s| s.parse().ok()),
            link_speed_mbps,
            ipv4: Vec::new(),
            gateway: None,
        }
    }

    /// "Vendor Model" from udev's hardware database properties.
    fn udev_model(&self, ifindex: u32) -> Option<String> {
        let text = fs::read_to_string(self.udev_root.join(format!("n{ifindex}"))).ok()?;
        parse_udev_model(&text)
    }
}

/// Extract a model string from the contents of a `/run/udev/data/n<ifindex>` file.
pub fn parse_udev_model(text: &str) -> Option<String> {
    let get = |key: &str| -> Option<String> { text.lines().find_map(|l| l.strip_prefix(&format!("E:{key}=")).map(|v| v.trim().to_string())).filter(|v| !v.is_empty()) };
    let vendor = get("ID_VENDOR_FROM_DATABASE").or_else(|| get("ID_VENDOR"));
    let model = get("ID_MODEL_FROM_DATABASE").or_else(|| get("ID_MODEL"));
    match (vendor, model) {
        (Some(v), Some(m)) => Some(format!("{v} {m}")),
        (None, Some(m)) => Some(m),
        (Some(v), None) => Some(v),
        (None, None) => None,
    }
}

/// Walk up from a USB interface directory looking for the device's `manufacturer`/`product` strings.
fn usb_descriptor_model(device_real: &Path) -> Option<String> {
    let mut cur = Some(device_real);
    for _ in 0..4 {
        let d = cur?;
        if let Some(product) = read_trim(&d.join("product")) {
            return Some(match read_trim(&d.join("manufacturer")) {
                Some(m) if !product.contains(&m) => format!("{m} {product}"),
                _ => product,
            });
        }
        cur = d.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn write(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }

    #[test]
    fn udev_model_parsing() {
        let t = "S:foo\nE:ID_VENDOR_FROM_DATABASE=Realtek Semiconductor Corp.\nE:ID_MODEL_FROM_DATABASE=RTL8812AU 802.11a/b/g/n/ac WLAN Adapter\nE:ID_MODEL=ignored\n";
        assert_eq!(parse_udev_model(t).unwrap(), "Realtek Semiconductor Corp. RTL8812AU 802.11a/b/g/n/ac WLAN Adapter");
        assert_eq!(parse_udev_model("E:ID_MODEL=Foo\n").unwrap(), "Foo");
        assert!(parse_udev_model("nothing here").is_none());
    }

    #[test]
    fn discovers_fake_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let net = tmp.path().join("sys/class/net");
        let udev = tmp.path().join("run/udev/data");
        let devices = tmp.path().join("sys/devices");

        // wlan0: USB Wi-Fi adapter
        let usb_dev = devices.join("pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0");
        write(&usb_dev.join("../product"), "802.11ac NIC\n");
        write(&usb_dev.join("../manufacturer"), "Realtek\n");
        let w = devices.join("pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/net/wlan0");
        fs::create_dir_all(&w).unwrap();
        fs::create_dir_all(net.parent().unwrap()).unwrap();
        fs::create_dir_all(&net).unwrap();
        symlink(&w, net.join("wlan0")).unwrap();
        symlink(&usb_dev, w.join("device")).unwrap();
        write(&w.join("address"), "aa:bb:cc:dd:ee:01\n");
        write(&w.join("operstate"), "up\n");
        write(&w.join("mtu"), "1500\n");
        write(&w.join("ifindex"), "3\n");
        fs::create_dir_all(w.join("wireless")).unwrap();
        write(&w.join("speed"), "-1\n");

        // eth0: PCI ethernet with udev data
        let e = devices.join("pci0000:00/0000:00:1f.6/net/eth0");
        fs::create_dir_all(&e).unwrap();
        symlink(&e, net.join("eth0")).unwrap();
        fs::create_dir_all(e.parent().unwrap().parent().unwrap()).unwrap();
        symlink(e.parent().unwrap().parent().unwrap(), e.join("device")).unwrap();
        write(&e.join("address"), "aa:bb:cc:dd:ee:02\n");
        write(&e.join("operstate"), "down\n");
        write(&e.join("type"), "1\n");
        write(&e.join("ifindex"), "2\n");
        write(&e.join("speed"), "1000\n");
        write(&udev.join("n2"), "E:ID_VENDOR_FROM_DATABASE=Intel Corporation\nE:ID_MODEL_FROM_DATABASE=Ethernet Connection (11) I219-V\n");

        // virtual docker0
        let v = devices.join("virtual/net/docker0");
        fs::create_dir_all(&v).unwrap();
        symlink(&v, net.join("docker0")).unwrap();
        write(&v.join("address"), "02:42:00:00:00:01\n");
        write(&v.join("operstate"), "down\n");
        // lo
        let lo = devices.join("virtual/net/lo");
        fs::create_dir_all(&lo).unwrap();
        symlink(&lo, net.join("lo")).unwrap();
        write(&lo.join("address"), "00:00:00:00:00:00\n");

        let r = SysfsReader::new(&net, &udev);
        assert_eq!(r.interface_names(), ["docker0", "eth0", "lo", "wlan0"]);
        let w = r.read_adapter("wlan0");
        assert_eq!(w.kind, AdapterKind::Wifi);
        assert!(w.is_usb);
        assert_eq!(w.model.as_deref(), Some("Realtek 802.11ac NIC"));
        assert_eq!(w.mac.as_deref(), Some("aa:bb:cc:dd:ee:01"));
        assert_eq!(w.link_state, LinkState::Up);
        assert_eq!(w.link_speed_mbps, None, "negative speed means unknown");
        let e = r.read_adapter("eth0");
        assert_eq!(e.kind, AdapterKind::Ethernet);
        assert!(!e.is_usb);
        assert_eq!(e.model.as_deref(), Some("Intel Corporation Ethernet Connection (11) I219-V"));
        assert_eq!(e.link_speed_mbps, Some(1000));
        assert_eq!(r.read_adapter("docker0").kind, AdapterKind::Virtual);
        let lo = r.read_adapter("lo");
        assert_eq!(lo.kind, AdapterKind::Loopback);
        assert_eq!(lo.mac, None);
    }

    #[test]
    fn missing_root_is_empty_not_a_panic() {
        let r = SysfsReader::new("/definitely/not/here", "/nor/here");
        assert!(r.interface_names().is_empty());
    }
}
