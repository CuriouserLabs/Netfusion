//! Wi-Fi management through NetworkManager's D-Bus API.
//!
//! The GUI talks to the [`WifiProvider`] trait only. [`nm::NetworkManagerWifi`] is the real
//! implementation (system bus, `org.freedesktop.NetworkManager`); [`mock::MockWifiProvider`] backs the
//! unit tests and the clearly-labelled demo mode.
//!
//! Passwords are taken as [`netfusion_core::SecretString`], sent once to NetworkManager inside the
//! `AddAndActivateConnection` call and never logged, cached or written to NetFusion's own files —
//! NetworkManager stores them (root-only keyfile or the user's keyring, per its own policy).

pub mod error;
pub mod mock;
pub mod nm;
pub mod security;

pub use error::{WifiError, WifiResult};
pub use mock::MockWifiProvider;
pub use nm::NetworkManagerWifi;

use async_trait::async_trait;
use netfusion_core::{AccessPoint, SavedConnection, SecretString, WifiDeviceInfo};

#[async_trait]
pub trait WifiProvider: Send + Sync {
    /// All Wi-Fi adapters NetworkManager knows about (USB adapters appear/disappear).
    async fn devices(&self) -> WifiResult<Vec<WifiDeviceInfo>>;
    /// Wi-Fi profiles saved in NetworkManager.
    async fn saved_connections(&self) -> WifiResult<Vec<SavedConnection>>;
    /// Ask the adapter to scan and return the access points it sees (cached results if scanning is rate-limited).
    async fn scan(&self, iface: &str) -> WifiResult<Vec<AccessPoint>>;
    /// Connect `iface` to `ssid`. `password` is required for new secured networks; saved profiles reuse their stored secret.
    async fn connect(&self, iface: &str, ssid: &str, password: Option<&SecretString>) -> WifiResult<()>;
    async fn disconnect(&self, iface: &str) -> WifiResult<()>;
    /// Re-activate a saved profile on `iface`.
    async fn reconnect(&self, iface: &str, uuid: &str) -> WifiResult<()>;
    /// Allow (`true`) or stop (`false`) NetworkManager from using this adapter.
    async fn set_enabled(&self, iface: &str, enabled: bool) -> WifiResult<()>;
    async fn set_autoconnect(&self, uuid: &str, autoconnect: bool) -> WifiResult<()>;
    /// Delete a saved profile.
    async fn forget(&self, uuid: &str) -> WifiResult<()>;
    /// A channel that fires whenever NetworkManager reports a device or state change (event-driven refresh).
    async fn change_notifier(&self) -> Option<tokio::sync::mpsc::Receiver<()>> {
        None
    }
    fn is_simulated(&self) -> bool {
        false
    }
}
