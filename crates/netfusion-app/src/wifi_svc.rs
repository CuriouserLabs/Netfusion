//! Wi-Fi service: owns the provider (NetworkManager, or the simulated one in demo mode).

use crate::shared::Shared;
use netfusion_core::*;
use netfusion_wifi::{MockWifiProvider, NetworkManagerWifi, WifiProvider};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

async fn refresh(sh: &Shared, p: &dyn WifiProvider) {
    match p.devices().await {
        Ok(mut devs) => {
            // fill model / MAC from the adapter inventory when NetworkManager does not know them
            if let Some(s) = sh.snapshot.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                for d in &mut devs {
                    if let Some(a) = s.adapters.iter().find(|a| a.info.name == d.iface) {
                        d.model = d.model.take().or_else(|| a.info.model.clone());
                        d.mac = d.mac.take().or_else(|| a.info.mac.clone());
                    }
                }
            }
            {
                let mut names = sh.router_names.lock().unwrap_or_else(|e| e.into_inner());
                names.clear();
                for d in &devs {
                    if let Some(ssid) = &d.ssid {
                        names.insert(d.iface.clone(), ssid.clone());
                    }
                }
            }
            sh.emit(ServiceEvent::WifiDevices(devs));
        }
        Err(e) => sh.log(LogLevel::Warn, "wifi", format!("could not list Wi-Fi adapters: {e}")),
    }
    match p.saved_connections().await {
        Ok(s) => sh.emit(ServiceEvent::WifiSaved(s)),
        Err(e) => sh.log(LogLevel::Warn, "wifi", format!("could not list saved networks: {e}")),
    }
}

async fn handle(sh: Arc<Shared>, p: Arc<dyn WifiProvider>, cmd: WifiCommand) {
    let op = |description: String, r: Result<(), netfusion_wifi::WifiError>| {
        let level = if r.is_ok() { LogLevel::Info } else { LogLevel::Warn };
        sh.log(level, "wifi", format!("{description}: {}", r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string())));
        sh.emit(ServiceEvent::WifiOpResult { description, result: r.map_err(|e| e.to_string()) });
    };
    match cmd {
        WifiCommand::Refresh => {}
        WifiCommand::Scan { iface } => {
            let r = p.scan(&iface).await;
            sh.emit(ServiceEvent::WifiScan { iface, result: r.map_err(|e| e.to_string()) });
        }
        WifiCommand::Connect { iface, ssid, password } => {
            let r = p.connect(&iface, &ssid, password.as_ref()).await;
            op(format!("Connect {iface} to {ssid}"), r);
            // password dropped here → zeroized
        }
        WifiCommand::Disconnect { iface } => op(format!("Disconnect {iface}"), p.disconnect(&iface).await),
        WifiCommand::Reconnect { iface, uuid } => op(format!("Reconnect {iface}"), p.reconnect(&iface, &uuid).await),
        WifiCommand::SetEnabled { iface, enabled } => op(format!("{} {iface}", if enabled { "Enable" } else { "Disable" }), p.set_enabled(&iface, enabled).await),
        WifiCommand::SetAutoconnect { uuid, autoconnect } => op("Change auto-connect".into(), p.set_autoconnect(&uuid, autoconnect).await),
        WifiCommand::Forget { uuid } => op("Forget network".into(), p.forget(&uuid).await),
    }
    refresh(&sh, p.as_ref()).await;
}

pub async fn wifi_loop(sh: Arc<Shared>, mut rx: UnboundedReceiver<WifiCommand>) {
    // 1. obtain a provider
    let provider: Arc<dyn WifiProvider> = if sh.demo {
        Arc::new(MockWifiProvider::demo())
    } else {
        loop {
            match NetworkManagerWifi::connect_system().await {
                Ok(nm) => break Arc::new(nm),
                Err(e) => {
                    sh.emit(ServiceEvent::WifiAvailability { available: false, reason: Some(e.to_string()) });
                    // answer commands with the reason while waiting for NetworkManager to appear
                    let deadline = tokio::time::sleep(Duration::from_secs(20));
                    tokio::pin!(deadline);
                    loop {
                        tokio::select! {
                            _ = &mut deadline => break,
                            c = rx.recv() => match c {
                                None => return,
                                Some(WifiCommand::Scan { iface }) => sh.emit(ServiceEvent::WifiScan { iface, result: Err(e.to_string()) }),
                                Some(_) => sh.emit(ServiceEvent::WifiOpResult { description: "Wi-Fi".into(), result: Err(e.to_string()) }),
                            }
                        }
                    }
                    if sh.shutting_down() {
                        return;
                    }
                }
            }
        }
    };
    sh.emit(ServiceEvent::WifiAvailability { available: true, reason: None });
    if provider.is_simulated() {
        sh.log(LogLevel::Info, "wifi", "using the simulated Wi-Fi provider (demo mode)");
    }
    refresh(&sh, provider.as_ref()).await;

    // 2. event-driven refresh with a slow fallback poll
    let mut changes = provider.change_notifier().await;
    let mut poll = tokio::time::interval(Duration::from_secs(10));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            c = rx.recv() => match c {
                None => return,
                Some(cmd) => { tokio::spawn(handle(sh.clone(), provider.clone(), cmd)); }
            },
            ch = async {
                match changes.as_mut() {
                    Some(r) => r.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if ch.is_none() { changes = None; continue; }
                // coalesce bursts of D-Bus signals
                tokio::time::sleep(Duration::from_millis(300)).await;
                if let Some(r) = changes.as_mut() { while r.try_recv().is_ok() {} }
                refresh(&sh, provider.as_ref()).await;
            }
            _ = poll.tick() => {
                if sh.shutting_down() { return; }
                refresh(&sh, provider.as_ref()).await;
            }
        }
    }
}
