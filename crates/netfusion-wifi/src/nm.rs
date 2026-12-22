//! NetworkManager over D-Bus (system bus).
//!
//! Interfaces used: `NetworkManager`, `NetworkManager.Device`, `.Device.Wireless`, `.AccessPoint`,
//! `.IP4Config`, `.Settings` and `.Settings.Connection`.

use crate::security::{classify_security, device_state_label, failure_reason, is_password_failure};
use crate::{WifiError, WifiProvider, WifiResult};
use async_trait::async_trait;
use futures_util::StreamExt;
use netfusion_core::{frequency_to_channel, AccessPoint, SavedConnection, SecretString, WifiDeviceInfo, WifiSecurity};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use zbus::{proxy, Connection};
use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

const DEVICE_TYPE_WIFI: u32 = 2;
const STATE_NEED_AUTH: u32 = 60;
const STATE_ACTIVATED: u32 = 100;
const STATE_FAILED: u32 = 120;
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(35);
/// How long the device may sit in "authenticating" before we conclude the password is wrong.
const AUTH_STUCK: Duration = Duration::from_secs(15);

#[proxy(interface = "org.freedesktop.NetworkManager", default_service = "org.freedesktop.NetworkManager", default_path = "/org/freedesktop/NetworkManager")]
trait NetworkManager {
    fn get_all_devices(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn add_and_activate_connection(
        &self,
        connection: HashMap<&str, HashMap<&str, Variant<'_>>>,
        device: &ObjectPath<'_>,
        specific_object: &ObjectPath<'_>,
    ) -> zbus::Result<(OwnedObjectPath, OwnedObjectPath)>;
    fn activate_connection(&self, connection: &ObjectPath<'_>, device: &ObjectPath<'_>, specific_object: &ObjectPath<'_>) -> zbus::Result<OwnedObjectPath>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(signal)]
    fn device_added(&self, device: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    fn device_removed(&self, device: OwnedObjectPath) -> zbus::Result<()>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Device", default_service = "org.freedesktop.NetworkManager")]
trait Device {
    fn disconnect(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn interface(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn device_type(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn state_reason(&self) -> zbus::Result<(u32, u32)>;
    #[zbus(property)]
    fn autoconnect(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_autoconnect(&self, value: bool) -> zbus::Result<()>;
    #[zbus(property)]
    fn ip4_config(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Device.Wireless", default_service = "org.freedesktop.NetworkManager")]
trait Wireless {
    fn get_all_access_points(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    fn request_scan(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property)]
    fn hw_address(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn bitrate(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn active_access_point(&self) -> zbus::Result<OwnedObjectPath>;
    #[zbus(property)]
    fn last_scan(&self) -> zbus::Result<i64>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.AccessPoint", default_service = "org.freedesktop.NetworkManager")]
trait AccessPointDbus {
    #[zbus(property)]
    fn ssid(&self) -> zbus::Result<Vec<u8>>;
    #[zbus(property)]
    fn strength(&self) -> zbus::Result<u8>;
    #[zbus(property)]
    fn frequency(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn hw_address(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn flags(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn wpa_flags(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn rsn_flags(&self) -> zbus::Result<u32>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.IP4Config", default_service = "org.freedesktop.NetworkManager")]
trait Ip4Config {
    #[zbus(property)]
    fn address_data(&self) -> zbus::Result<Vec<HashMap<String, OwnedVariant>>>;
    #[zbus(property)]
    fn gateway(&self) -> zbus::Result<String>;
}

#[proxy(interface = "org.freedesktop.NetworkManager.Settings", default_service = "org.freedesktop.NetworkManager", default_path = "/org/freedesktop/NetworkManager/Settings")]
trait Settings {
    fn list_connections(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
}

type SettingsMap = HashMap<String, HashMap<String, OwnedVariant>>;

#[proxy(interface = "org.freedesktop.NetworkManager.Settings.Connection", default_service = "org.freedesktop.NetworkManager")]
trait SettingsConnection {
    fn get_settings(&self) -> zbus::Result<SettingsMap>;
    fn update(&self, properties: SettingsMap) -> zbus::Result<()>;
    fn delete(&self) -> zbus::Result<()>;
}

struct SavedInternal {
    path: OwnedObjectPath,
    info: SavedConnection,
    /// `connection.interface-name`, if the profile is bound to one adapter.
    bound_iface: Option<String>,
}

pub struct NetworkManagerWifi {
    conn: Connection,
}

fn str_of(v: &OwnedVariant) -> Option<String> {
    String::try_from(v.try_clone().ok()?).ok()
}

fn bytes_of(v: &OwnedVariant) -> Option<Vec<u8>> {
    Vec::<u8>::try_from(v.try_clone().ok()?).ok()
}

fn bool_of(v: &OwnedVariant) -> Option<bool> {
    bool::try_from(v.try_clone().ok()?).ok()
}

impl NetworkManagerWifi {
    /// Connect to the system bus and make sure NetworkManager answers.
    pub async fn connect_system() -> WifiResult<Self> {
        let conn = Connection::system().await.map_err(|e| WifiError::NetworkManagerUnavailable(format!("cannot reach the system D-Bus: {e}")))?;
        let nm = NetworkManagerProxy::new(&conn).await.map_err(|e| WifiError::NetworkManagerUnavailable(e.to_string()))?;
        nm.state().await.map_err(|e| WifiError::NetworkManagerUnavailable(format!("NetworkManager does not respond ({e})")))?;
        Ok(Self { conn })
    }

    async fn dev_proxy(&self, path: &OwnedObjectPath) -> WifiResult<DeviceProxy<'_>> {
        Ok(DeviceProxy::builder(&self.conn).path(path.clone()).build().await?)
    }

    async fn wireless_proxy(&self, path: &OwnedObjectPath) -> WifiResult<WirelessProxy<'_>> {
        Ok(WirelessProxy::builder(&self.conn).path(path.clone()).build().await?)
    }

    /// `(interface name, object path)` of every Wi-Fi device.
    async fn wifi_devices(&self) -> WifiResult<Vec<(String, OwnedObjectPath)>> {
        let nm = NetworkManagerProxy::new(&self.conn).await?;
        let mut out = Vec::new();
        for p in nm.get_all_devices().await? {
            // a USB adapter can vanish between the listing and the property reads: skip it quietly
            let Ok(d) = self.dev_proxy(&p).await else { continue };
            let (Ok(t), Ok(i)) = (d.device_type().await, d.interface().await) else { continue };
            if t == DEVICE_TYPE_WIFI {
                out.push((i, p));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    async fn device_path(&self, iface: &str) -> WifiResult<OwnedObjectPath> {
        self.wifi_devices().await?.into_iter().find(|(n, _)| n == iface).map(|(_, p)| p).ok_or_else(|| WifiError::NoSuchAdapter(iface.into()))
    }

    async fn read_ap(&self, path: &OwnedObjectPath, active: &str) -> WifiResult<AccessPoint> {
        let p = AccessPointDbusProxy::builder(&self.conn).path(path.clone()).build().await?;
        let ssid = String::from_utf8_lossy(&p.ssid().await?).into_owned();
        let freq = p.frequency().await?;
        Ok(AccessPoint {
            ssid,
            bssid: p.hw_address().await?,
            signal_pct: p.strength().await?,
            frequency_mhz: freq,
            channel: frequency_to_channel(freq),
            security: classify_security(p.flags().await?, p.wpa_flags().await?, p.rsn_flags().await?),
            in_use: path.as_str() == active,
            saved_uuid: None,
        })
    }

    async fn device_info(&self, iface: &str, path: &OwnedObjectPath) -> WifiResult<WifiDeviceInfo> {
        let d = self.dev_proxy(path).await?;
        let w = self.wireless_proxy(path).await?;
        let state = d.state().await?;
        let mut info = WifiDeviceInfo {
            iface: iface.to_string(),
            mac: w.hw_address().await.ok().map(|m| m.to_lowercase()),
            state: device_state_label(state).to_string(),
            connected: state == STATE_ACTIVATED,
            enabled: d.autoconnect().await.unwrap_or(true),
            link_speed_mbps: w.bitrate().await.ok().filter(|b| *b > 0).map(|b| b / 1000),
            ..Default::default()
        };
        if let Ok(ap_path) = w.active_access_point().await {
            if ap_path.as_str() != "/" {
                if let Ok(ap) = self.read_ap(&ap_path, ap_path.as_str()).await {
                    info.ssid = Some(ap.ssid);
                    info.bssid = Some(ap.bssid);
                    info.signal_pct = Some(ap.signal_pct);
                    info.frequency_mhz = Some(ap.frequency_mhz);
                    info.channel = ap.channel;
                }
            }
        }
        if let Ok(ip4) = d.ip4_config().await {
            if ip4.as_str() != "/" {
                if let Ok(c) = Ip4ConfigProxy::builder(&self.conn).path(ip4).build().await {
                    info.ipv4 = c.address_data().await.ok().and_then(|v| v.first().and_then(|m| m.get("address")).and_then(str_of));
                    info.gateway = c.gateway().await.ok().filter(|g| !g.is_empty());
                }
            }
        }
        Ok(info)
    }

    async fn saved_internal(&self) -> WifiResult<Vec<SavedInternal>> {
        let settings = SettingsProxy::new(&self.conn).await?;
        let mut out = Vec::new();
        for path in settings.list_connections().await? {
            let Ok(c) = SettingsConnectionProxy::builder(&self.conn).path(path.clone()).build().await else { continue };
            let Ok(s) = c.get_settings().await else { continue };
            let Some(cs) = s.get("connection") else { continue };
            if cs.get("type").and_then(str_of).as_deref() != Some("802-11-wireless") {
                continue;
            }
            let ssid = s.get("802-11-wireless").and_then(|w| w.get("ssid")).and_then(bytes_of).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            out.push(SavedInternal {
                path,
                info: SavedConnection {
                    uuid: cs.get("uuid").and_then(str_of).unwrap_or_default(),
                    id: cs.get("id").and_then(str_of).unwrap_or_default(),
                    ssid,
                    autoconnect: cs.get("autoconnect").and_then(bool_of).unwrap_or(true),
                },
                bound_iface: cs.get("interface-name").and_then(str_of).filter(|s| !s.is_empty()),
            });
        }
        Ok(out)
    }

    async fn find_saved_by_uuid(&self, uuid: &str) -> WifiResult<SavedInternal> {
        self.saved_internal().await?.into_iter().find(|s| s.info.uuid == uuid).ok_or_else(|| WifiError::NoSuchConnection(uuid.into()))
    }

    async fn access_points(&self, dev: &OwnedObjectPath) -> WifiResult<Vec<AccessPoint>> {
        let w = self.wireless_proxy(dev).await?;
        let active = w.active_access_point().await.map(|p| p.to_string()).unwrap_or_default();
        let saved = self.saved_internal().await.unwrap_or_default();
        let mut best: HashMap<String, AccessPoint> = HashMap::new();
        for p in w.get_all_access_points().await? {
            let Ok(mut ap) = self.read_ap(&p, &active).await else { continue };
            if ap.ssid.is_empty() {
                continue; // hidden network: cannot be shown or selected by name
            }
            ap.saved_uuid = saved.iter().find(|s| s.info.ssid == ap.ssid).map(|s| s.info.uuid.clone());
            match best.get(&ap.ssid) {
                Some(old) if old.in_use || (!ap.in_use && old.signal_pct >= ap.signal_pct) => {}
                _ => {
                    best.insert(ap.ssid.clone(), ap);
                }
            }
        }
        let mut v: Vec<AccessPoint> = best.into_values().collect();
        v.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal_pct.cmp(&a.signal_pct)).then(a.ssid.cmp(&b.ssid)));
        Ok(v)
    }

    async fn wait_for_activation(&self, dev: &DeviceProxy<'_>, ssid: &str, password_supplied: bool) -> WifiResult<()> {
        let start = Instant::now();
        let mut need_auth_since: Option<Instant> = None;
        let mut progressed = false;
        loop {
            let st = dev.state().await?;
            match st {
                STATE_ACTIVATED => return Ok(()),
                STATE_FAILED => return Err(self.failure(dev, ssid).await),
                40..=90 => progressed = true,
                20 | 30 if progressed => return Err(self.failure(dev, ssid).await),
                _ => {}
            }
            if st == STATE_NEED_AUTH {
                let since = *need_auth_since.get_or_insert_with(Instant::now);
                if password_supplied && since.elapsed() > AUTH_STUCK {
                    // NetworkManager is asking for a new secret (wrong password). Cancel so no stray password prompt stays open.
                    let _ = dev.disconnect().await;
                    return Err(WifiError::WrongPassword(ssid.into()));
                }
            } else {
                need_auth_since = None;
            }
            if start.elapsed() > ACTIVATION_TIMEOUT {
                let _ = dev.disconnect().await;
                return Err(WifiError::Timeout(ssid.into(), ACTIVATION_TIMEOUT.as_secs()));
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    async fn failure(&self, dev: &DeviceProxy<'_>, ssid: &str) -> WifiError {
        let reason = dev.state_reason().await.map(|(_, r)| r).unwrap_or(0);
        if is_password_failure(reason) {
            WifiError::WrongPassword(ssid.into())
        } else {
            WifiError::ActivationFailed(failure_reason(reason))
        }
    }

    async fn delete_profile(&self, path: &OwnedObjectPath) {
        if let Ok(c) = SettingsConnectionProxy::builder(&self.conn).path(path.clone()).build().await {
            let _ = c.delete().await;
        }
    }
}

fn key_mgmt(sec: WifiSecurity) -> Option<&'static str> {
    match sec {
        WifiSecurity::WpaPsk | WifiSecurity::Wpa2Psk => Some("wpa-psk"),
        WifiSecurity::Wpa3Sae => Some("sae"),
        _ => None,
    }
}

#[async_trait]
impl WifiProvider for NetworkManagerWifi {
    async fn devices(&self) -> WifiResult<Vec<WifiDeviceInfo>> {
        let mut out = Vec::new();
        for (iface, path) in self.wifi_devices().await? {
            match self.device_info(&iface, &path).await {
                Ok(i) => out.push(i),
                Err(e) => tracing::debug!("skipping {iface}: {e}"),
            }
        }
        Ok(out)
    }

    async fn saved_connections(&self) -> WifiResult<Vec<SavedConnection>> {
        Ok(self.saved_internal().await?.into_iter().map(|s| s.info).collect())
    }

    async fn scan(&self, iface: &str) -> WifiResult<Vec<AccessPoint>> {
        let path = self.device_path(iface).await?;
        let w = self.wireless_proxy(&path).await?;
        let before = w.last_scan().await.unwrap_or(0);
        match w.request_scan(HashMap::new()).await {
            Ok(()) => {
                // wait (≤ 10 s) for NetworkManager to finish the scan
                for _ in 0..25 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    if w.last_scan().await.unwrap_or(before) != before {
                        break;
                    }
                }
            }
            Err(e) => tracing::debug!("scan request on {iface} refused (rate-limited?): {e} — showing cached results"),
        }
        self.access_points(&path).await
    }

    async fn connect(&self, iface: &str, ssid: &str, password: Option<&SecretString>) -> WifiResult<()> {
        let dev_path = self.device_path(iface).await?;
        let dev = self.dev_proxy(&dev_path).await?;
        let aps = self.access_points(&dev_path).await?;
        let ap = aps.iter().find(|a| a.ssid == ssid).ok_or_else(|| WifiError::NetworkNotFound(ssid.into()))?;
        // object path of the strongest matching BSS (access_points() de-duplicates by SSID, so look it up again)
        let w = self.wireless_proxy(&dev_path).await?;
        let mut ap_path: Option<OwnedObjectPath> = None;
        let mut best = 0u8;
        for p in w.get_all_access_points().await? {
            if let Ok(a) = AccessPointDbusProxy::builder(&self.conn).path(p.clone()).build().await {
                if a.ssid().await.map(|s| s == ssid.as_bytes()).unwrap_or(false) {
                    let s = a.strength().await.unwrap_or(0);
                    if ap_path.is_none() || s > best {
                        best = s;
                        ap_path = Some(p);
                    }
                }
            }
        }
        let ap_path = ap_path.ok_or_else(|| WifiError::NetworkNotFound(ssid.into()))?;
        let sec = ap.security;
        let nm = NetworkManagerProxy::new(&self.conn).await?;
        let usable_saved = self.saved_internal().await?.into_iter().find(|s| s.info.ssid == ssid && s.bound_iface.as_deref().map(|b| b == iface).unwrap_or(true));

        let mut created: Option<OwnedObjectPath> = None;
        match (usable_saved, password) {
            (Some(s), None) => {
                nm.activate_connection(&s.path, &dev_path, &ap_path).await?;
            }
            (Some(s), Some(pw)) => {
                // update the stored passphrase in NetworkManager, then activate
                let Some(km) = key_mgmt(sec) else { return Err(WifiError::Unsupported(format!("{} networks are not supported", sec.label()))) };
                let c = SettingsConnectionProxy::builder(&self.conn).path(s.path.clone()).build().await?;
                let mut settings = c.get_settings().await?;
                let sec_map = settings.entry("802-11-wireless-security".into()).or_default();
                sec_map.insert("key-mgmt".into(), OwnedVariant::try_from(Variant::from(km))?);
                sec_map.insert("psk".into(), OwnedVariant::try_from(Variant::from(pw.expose()))?);
                c.update(settings).await?;
                nm.activate_connection(&s.path, &dev_path, &ap_path).await?;
            }
            (None, pw) => {
                let mut conn_s: HashMap<&str, Variant<'_>> = HashMap::new();
                let existing = self.saved_internal().await?.iter().any(|s| s.info.id == ssid);
                let id = if existing { format!("{ssid} ({iface})") } else { ssid.to_string() };
                conn_s.insert("id", Variant::from(id));
                conn_s.insert("type", Variant::from("802-11-wireless"));
                conn_s.insert("autoconnect", Variant::from(true));
                conn_s.insert("interface-name", Variant::from(iface.to_string()));
                let mut wl: HashMap<&str, Variant<'_>> = HashMap::new();
                wl.insert("ssid", Variant::from(ssid.as_bytes().to_vec()));
                wl.insert("mode", Variant::from("infrastructure"));
                let mut all: HashMap<&str, HashMap<&str, Variant<'_>>> = HashMap::new();
                all.insert("connection", conn_s);
                all.insert("802-11-wireless", wl);
                match sec {
                    WifiSecurity::Open => {}
                    s if s.needs_password() => {
                        let Some(km) = key_mgmt(s) else { return Err(WifiError::Unsupported("WEP networks are not supported (they are insecure)".into())) };
                        let Some(pw) = pw else { return Err(WifiError::PasswordRequired(ssid.into())) };
                        let mut sm: HashMap<&str, Variant<'_>> = HashMap::new();
                        sm.insert("key-mgmt", Variant::from(km));
                        sm.insert("psk", Variant::from(pw.expose().to_string()));
                        all.insert("802-11-wireless-security", sm);
                    }
                    other => return Err(WifiError::Unsupported(format!("{} networks are not supported yet — connect once with the system network settings", other.label()))),
                }
                let (cpath, _active) = nm.add_and_activate_connection(all, &dev_path, &ap_path).await?;
                created = Some(cpath);
            }
        }

        match self.wait_for_activation(&dev, ssid, password.is_some()).await {
            Ok(()) => Ok(()),
            Err(e) => {
                // do not leave a broken profile with a wrong password behind
                if let Some(c) = created {
                    self.delete_profile(&c).await;
                }
                Err(e)
            }
        }
    }

    async fn disconnect(&self, iface: &str) -> WifiResult<()> {
        let p = self.device_path(iface).await?;
        self.dev_proxy(&p).await?.disconnect().await?;
        Ok(())
    }

    async fn reconnect(&self, iface: &str, uuid: &str) -> WifiResult<()> {
        let dev_path = self.device_path(iface).await?;
        let saved = self.find_saved_by_uuid(uuid).await?;
        let nm = NetworkManagerProxy::new(&self.conn).await?;
        let root = ObjectPath::try_from("/").map_err(WifiError::from)?;
        nm.activate_connection(&saved.path, &dev_path, &root).await?;
        let dev = self.dev_proxy(&dev_path).await?;
        self.wait_for_activation(&dev, &saved.info.ssid, false).await
    }

    async fn set_enabled(&self, iface: &str, enabled: bool) -> WifiResult<()> {
        let p = self.device_path(iface).await?;
        let d = self.dev_proxy(&p).await?;
        d.set_autoconnect(enabled).await?;
        if !enabled {
            let _ = d.disconnect().await; // already disconnected is fine
        }
        Ok(())
    }

    async fn set_autoconnect(&self, uuid: &str, autoconnect: bool) -> WifiResult<()> {
        let saved = self.find_saved_by_uuid(uuid).await?;
        let c = SettingsConnectionProxy::builder(&self.conn).path(saved.path).build().await?;
        let mut settings = c.get_settings().await?;
        settings.entry("connection".into()).or_default().insert("autoconnect".into(), OwnedVariant::try_from(Variant::from(autoconnect))?);
        c.update(settings).await?;
        Ok(())
    }

    async fn forget(&self, uuid: &str) -> WifiResult<()> {
        let saved = self.find_saved_by_uuid(uuid).await?;
        self.delete_profile(&saved.path).await;
        Ok(())
    }

    async fn change_notifier(&self) -> Option<tokio::sync::mpsc::Receiver<()>> {
        let nm = NetworkManagerProxy::new(&self.conn).await.ok()?;
        let mut added = nm.receive_device_added().await.ok()?;
        let mut removed = nm.receive_device_removed().await.ok()?;
        // Device property changes (state, active connection, IP) — filtered to the Device interface so
        // access-point signal strength churn does not wake us up.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender("org.freedesktop.NetworkManager")
            .interface("org.freedesktop.DBus.Properties")
            .member("PropertiesChanged")
            .arg(0, "org.freedesktop.NetworkManager.Device")
            .build()
            .ok()?;
        let mut props = zbus::MessageStream::for_match_rule(rule, &self.conn, std::num::NonZeroUsize::new(32)).await.ok()?;
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    m = added.next() => if m.is_none() { break },
                    m = removed.next() => if m.is_none() { break },
                    m = props.next() => if m.is_none() { break },
                }
                // coalesce bursts: a full channel already has a refresh pending
                if matches!(tx.try_send(()), Err(tokio::sync::mpsc::error::TrySendError::Closed(_))) {
                    break;
                }
            }
        });
        Some(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no system bus / NetworkManager (CI, containers) we must get a friendly, specific error — not a panic or hang.
    /// On a machine where NetworkManager is running the same call succeeds, which is also fine.
    #[tokio::test]
    async fn missing_networkmanager_is_a_friendly_error() {
        match tokio::time::timeout(Duration::from_secs(10), NetworkManagerWifi::connect_system()).await.expect("must not hang") {
            Ok(_) => {}
            Err(WifiError::NetworkManagerUnavailable(why)) => assert!(!why.is_empty()),
            Err(other) => panic!("unexpected error kind: {other:?}"),
        }
    }

    #[test]
    fn key_management_selection() {
        assert_eq!(key_mgmt(WifiSecurity::Wpa2Psk), Some("wpa-psk"));
        assert_eq!(key_mgmt(WifiSecurity::WpaPsk), Some("wpa-psk"));
        assert_eq!(key_mgmt(WifiSecurity::Wpa3Sae), Some("sae"));
        assert_eq!(key_mgmt(WifiSecurity::Open), None);
        assert_eq!(key_mgmt(WifiSecurity::Wep), None);
        assert_eq!(key_mgmt(WifiSecurity::Enterprise), None);
    }
}
