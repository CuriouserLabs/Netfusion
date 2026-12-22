//! In-memory Wi-Fi provider for tests and for clearly-labelled demo mode.

use crate::{WifiError, WifiProvider, WifiResult};
use async_trait::async_trait;
use netfusion_core::{AccessPoint, SavedConnection, SecretString, WifiDeviceInfo, WifiSecurity};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct MockNetwork {
    pub ap: AccessPoint,
    /// Required passphrase (`None` = open network).
    pub password: Option<String>,
}

#[derive(Default)]
struct State {
    devices: Vec<WifiDeviceInfo>,
    networks: Vec<MockNetwork>,
    saved: Vec<SavedConnection>,
    /// Number of `connect` calls (for assertions).
    connects: usize,
}

pub struct MockWifiProvider {
    st: Mutex<State>,
    simulated: bool,
    /// Make every call fail like a missing NetworkManager.
    pub unavailable: bool,
}

fn ap(ssid: &str, bssid: &str, signal: u8, freq: u32, sec: WifiSecurity) -> AccessPoint {
    AccessPoint { ssid: ssid.into(), bssid: bssid.into(), signal_pct: signal, frequency_mhz: freq, channel: netfusion_core::frequency_to_channel(freq), security: sec, in_use: false, saved_uuid: None }
}

impl MockWifiProvider {
    pub fn new(devices: Vec<WifiDeviceInfo>, networks: Vec<MockNetwork>) -> Self {
        Self { st: Mutex::new(State { devices, networks, ..Default::default() }), simulated: false, unavailable: false }
    }

    /// Three adapters and a handful of networks, all labelled "(simulated)".
    pub fn demo() -> Self {
        let dev = |i: usize, ssid: &str, sig: u8, f: u32, ip: &str, gw: &str| WifiDeviceInfo {
            iface: format!("wlan{i}"),
            mac: Some(format!("02:00:00:00:00:{:02x}", i + 1)),
            model: Some("SIMULATED Wi-Fi adapter".into()),
            state: "connected".into(),
            connected: true,
            ssid: Some(ssid.into()),
            bssid: Some(format!("02:aa:bb:cc:dd:{:02x}", i + 1)),
            signal_pct: Some(sig),
            frequency_mhz: Some(f),
            channel: netfusion_core::frequency_to_channel(f),
            link_speed_mbps: Some(866),
            ipv4: Some(ip.into()),
            gateway: Some(gw.into()),
            enabled: true,
        };
        let devices = vec![
            dev(0, "Router A (simulated)", 82, 5180, "192.168.0.20", "192.168.0.1"),
            dev(1, "Router B (simulated)", 64, 2437, "192.168.1.20", "192.168.1.1"),
            dev(2, "Router C (simulated)", 47, 5745, "192.168.2.20", "192.168.2.1"),
        ];
        let net = |s: &str, b: &str, sig, f, sec, pw: Option<&str>| MockNetwork { ap: ap(s, b, sig, f, sec), password: pw.map(String::from) };
        let networks = vec![
            net("Router A (simulated)", "02:aa:bb:cc:dd:01", 82, 5180, WifiSecurity::Wpa2Psk, Some("demo-password")),
            net("Router B (simulated)", "02:aa:bb:cc:dd:02", 64, 2437, WifiSecurity::Wpa2Psk, Some("demo-password")),
            net("Router C (simulated)", "02:aa:bb:cc:dd:03", 47, 5745, WifiSecurity::Wpa3Sae, Some("demo-password")),
            net("Neighbour (simulated)", "02:aa:bb:cc:ee:01", 35, 2462, WifiSecurity::Wpa2Psk, Some("demo-password")),
            net("Cafe guest (simulated)", "02:aa:bb:cc:ee:02", 58, 5200, WifiSecurity::Open, None),
        ];
        let m = Self::new(devices, networks);
        {
            let mut s = m.st.lock().unwrap();
            for (i, n) in ["Router A (simulated)", "Router B (simulated)", "Router C (simulated)"].iter().enumerate() {
                s.saved.push(SavedConnection { uuid: format!("demo-uuid-{i}"), id: (*n).into(), ssid: (*n).into(), autoconnect: true });
            }
        }
        Self { simulated: true, ..m }
    }

    pub fn connect_calls(&self) -> usize {
        self.st.lock().unwrap().connects
    }

    fn check(&self) -> WifiResult<()> {
        if self.unavailable {
            Err(WifiError::NetworkManagerUnavailable("mock: not running".into()))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl WifiProvider for MockWifiProvider {
    async fn devices(&self) -> WifiResult<Vec<WifiDeviceInfo>> {
        self.check()?;
        Ok(self.st.lock().unwrap().devices.clone())
    }

    async fn saved_connections(&self) -> WifiResult<Vec<SavedConnection>> {
        self.check()?;
        Ok(self.st.lock().unwrap().saved.clone())
    }

    async fn scan(&self, iface: &str) -> WifiResult<Vec<AccessPoint>> {
        self.check()?;
        let s = self.st.lock().unwrap();
        let dev = s.devices.iter().find(|d| d.iface == iface).ok_or_else(|| WifiError::NoSuchAdapter(iface.into()))?;
        let mut v: Vec<AccessPoint> = s
            .networks
            .iter()
            .map(|n| {
                let mut a = n.ap.clone();
                a.in_use = dev.connected && dev.ssid.as_deref() == Some(a.ssid.as_str());
                a.saved_uuid = s.saved.iter().find(|c| c.ssid == a.ssid).map(|c| c.uuid.clone());
                a
            })
            .collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.signal_pct));
        Ok(v)
    }

    async fn connect(&self, iface: &str, ssid: &str, password: Option<&SecretString>) -> WifiResult<()> {
        self.check()?;
        let mut s = self.st.lock().unwrap();
        s.connects += 1;
        let net = s.networks.iter().find(|n| n.ap.ssid == ssid).cloned().ok_or_else(|| WifiError::NetworkNotFound(ssid.into()))?;
        let saved = s.saved.iter().any(|c| c.ssid == ssid);
        if let Some(required) = &net.password {
            match password {
                Some(p) if p.expose() == required => {}
                Some(_) => return Err(WifiError::WrongPassword(ssid.into())),
                None if saved => {}
                None => return Err(WifiError::PasswordRequired(ssid.into())),
            }
        }
        let dev = s.devices.iter_mut().find(|d| d.iface == iface).ok_or_else(|| WifiError::NoSuchAdapter(iface.into()))?;
        dev.connected = true;
        dev.state = "connected".into();
        dev.ssid = Some(ssid.into());
        dev.signal_pct = Some(net.ap.signal_pct);
        dev.frequency_mhz = Some(net.ap.frequency_mhz);
        dev.channel = net.ap.channel;
        if !saved {
            let uuid = format!("mock-{}", s.saved.len());
            s.saved.push(SavedConnection { uuid, id: ssid.into(), ssid: ssid.into(), autoconnect: true });
        }
        Ok(())
    }

    async fn disconnect(&self, iface: &str) -> WifiResult<()> {
        self.check()?;
        let mut s = self.st.lock().unwrap();
        let dev = s.devices.iter_mut().find(|d| d.iface == iface).ok_or_else(|| WifiError::NoSuchAdapter(iface.into()))?;
        dev.connected = false;
        dev.state = "disconnected".into();
        dev.ssid = None;
        dev.signal_pct = None;
        dev.ipv4 = None;
        dev.gateway = None;
        Ok(())
    }

    async fn reconnect(&self, iface: &str, uuid: &str) -> WifiResult<()> {
        let ssid = {
            let s = self.st.lock().unwrap();
            s.saved.iter().find(|c| c.uuid == uuid).map(|c| c.ssid.clone()).ok_or_else(|| WifiError::NoSuchConnection(uuid.into()))?
        };
        self.connect(iface, &ssid, None).await
    }

    async fn set_enabled(&self, iface: &str, enabled: bool) -> WifiResult<()> {
        self.check()?;
        {
            let mut s = self.st.lock().unwrap();
            let dev = s.devices.iter_mut().find(|d| d.iface == iface).ok_or_else(|| WifiError::NoSuchAdapter(iface.into()))?;
            dev.enabled = enabled;
        }
        if !enabled {
            self.disconnect(iface).await?;
        }
        Ok(())
    }

    async fn set_autoconnect(&self, uuid: &str, autoconnect: bool) -> WifiResult<()> {
        self.check()?;
        let mut s = self.st.lock().unwrap();
        let c = s.saved.iter_mut().find(|c| c.uuid == uuid).ok_or_else(|| WifiError::NoSuchConnection(uuid.into()))?;
        c.autoconnect = autoconnect;
        Ok(())
    }

    async fn forget(&self, uuid: &str) -> WifiResult<()> {
        self.check()?;
        let mut s = self.st.lock().unwrap();
        let before = s.saved.len();
        s.saved.retain(|c| c.uuid != uuid);
        if s.saved.len() == before {
            return Err(WifiError::NoSuchConnection(uuid.into()));
        }
        Ok(())
    }

    fn is_simulated(&self) -> bool {
        self.simulated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> MockWifiProvider {
        let dev = |n: &str| WifiDeviceInfo { iface: n.into(), state: "disconnected".into(), enabled: true, ..Default::default() };
        MockWifiProvider::new(
            vec![dev("wlan0"), dev("wlan1")],
            vec![
                MockNetwork { ap: ap("Home", "aa:aa:aa:aa:aa:01", 80, 2412, WifiSecurity::Wpa2Psk), password: Some("correct horse".into()) },
                MockNetwork { ap: ap("Cafe", "aa:aa:aa:aa:aa:02", 50, 5180, WifiSecurity::Open), password: None },
            ],
        )
    }

    #[tokio::test]
    async fn scan_sorted_by_signal_with_channels() {
        let p = provider();
        let v = p.scan("wlan0").await.unwrap();
        assert_eq!(v[0].ssid, "Home");
        assert_eq!(v[0].channel, Some(1));
        assert_eq!(v[1].channel, Some(36));
        assert_eq!(p.scan("wlan9").await.unwrap_err(), WifiError::NoSuchAdapter("wlan9".into()));
    }

    #[tokio::test]
    async fn wrong_and_missing_passwords() {
        let p = provider();
        assert_eq!(p.connect("wlan0", "Home", None).await.unwrap_err(), WifiError::PasswordRequired("Home".into()));
        assert_eq!(p.connect("wlan0", "Home", Some(&SecretString::new("nope"))).await.unwrap_err(), WifiError::WrongPassword("Home".into()));
        assert!(p.devices().await.unwrap()[0].ssid.is_none(), "failed attempts must not change state");
        p.connect("wlan0", "Home", Some(&SecretString::new("correct horse"))).await.unwrap();
        assert_eq!(p.devices().await.unwrap()[0].ssid.as_deref(), Some("Home"));
        assert_eq!(p.saved_connections().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn two_adapters_two_routers_at_once() {
        let p = provider();
        p.connect("wlan0", "Home", Some(&SecretString::new("correct horse"))).await.unwrap();
        p.connect("wlan1", "Cafe", None).await.unwrap();
        let d = p.devices().await.unwrap();
        assert!(d.iter().all(|x| x.connected));
        assert_ne!(d[0].ssid, d[1].ssid);
    }

    #[tokio::test]
    async fn disconnect_reconnect_saved_without_password() {
        let p = provider();
        p.connect("wlan0", "Home", Some(&SecretString::new("correct horse"))).await.unwrap();
        p.disconnect("wlan0").await.unwrap();
        assert!(!p.devices().await.unwrap()[0].connected);
        let uuid = p.saved_connections().await.unwrap()[0].uuid.clone();
        p.reconnect("wlan0", &uuid).await.unwrap();
        assert!(p.devices().await.unwrap()[0].connected);
        p.forget(&uuid).await.unwrap();
        assert!(p.forget(&uuid).await.is_err());
    }

    #[tokio::test]
    async fn disabling_disconnects_and_unavailable_nm_is_reported() {
        let mut p = provider();
        p.connect("wlan0", "Cafe", None).await.unwrap();
        p.set_enabled("wlan0", false).await.unwrap();
        let d = &p.devices().await.unwrap()[0];
        assert!(!d.enabled && !d.connected);
        p.unavailable = true;
        assert!(matches!(p.devices().await.unwrap_err(), WifiError::NetworkManagerUnavailable(_)));
    }

    #[tokio::test]
    async fn demo_is_flagged_and_has_three_routers() {
        let p = MockWifiProvider::demo();
        assert!(p.is_simulated());
        let d = p.devices().await.unwrap();
        assert_eq!(d.len(), 3);
        assert!(d.iter().all(|x| x.ssid.as_deref().unwrap().contains("simulated")));
    }
}
