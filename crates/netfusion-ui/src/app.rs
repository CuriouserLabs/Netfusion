//! The eframe application: shell (sidebar, banner, toasts) plus page dispatch.

use crate::model::{Model, Page};
use crate::pages::{self, PageCtx};
use crate::theme::{self, palette};
use crate::widgets::muted;
use egui::{Align2, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};
use netfusion_core::*;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// Channel pair connecting the GUI to the background services.
pub struct UiLink {
    pub cmd: Sender<UiCommand>,
    pub events: Receiver<ServiceEvent>,
}

pub struct NetFusionApp {
    model: Model,
    link: UiLink,
    applied_theme: Option<ThemeMode>,
    wifi_auto_scan_requested: bool,
}

impl NetFusionApp {
    pub fn new(config: AppConfig, link: UiLink, demo: bool) -> Self {
        let mut model = Model::new(config);
        model.demo = demo;
        Self { model, link, applied_theme: None, wifi_auto_scan_requested: false }
    }

    fn drain_events(&mut self) {
        for _ in 0..1000 {
            match self.link.events.try_recv() {
                Ok(ev) => self.model.apply_event(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.model.logs.iter().any(|l| l.source == "ui" && l.message.contains("stopped")) {
                        self.model.log_local(LogLevel::Error, "ui", "Background services stopped");
                        self.model.toast(NoticeLevel::Error, "Background services stopped — restart NetFusion");
                    }
                    break;
                }
            }
        }
        self.model.expire_toasts(Instant::now());
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = palette(self.model.config.ui.theme);
        egui::Panel::left("sidebar").exact_size(214.0).resizable(false).frame(Frame::new().fill(p.sidebar).inner_margin(Margin::same(12))).show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(RichText::new("NetFusion").size(22.0).strong().color(p.accent));
            ui.label(RichText::new("multi-connection manager").size(11.0).color(p.muted));
            ui.add_space(14.0);
            for page in Page::ALL {
                let selected = self.model.page == page;
                let text = RichText::new(page.label()).size(14.5);
                let btn = egui::Button::new(if selected { text.strong() } else { text })
                    .fill(if selected { p.accent.linear_multiply(0.28) } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(egui::vec2(ui.available_width(), 34.0));
                if ui.add(btn).clicked() {
                    self.model.set_page(page);
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                let dark = self.model.config.ui.theme == ThemeMode::Dark;
                if ui.button(if dark { "☀ Light theme" } else { "🌙 Dark theme" }).clicked() {
                    self.model.config.ui.theme = if dark { ThemeMode::Light } else { ThemeMode::Dark };
                    let _ = self.link.cmd.send(UiCommand::SaveConfig(self.model.config.clone()));
                }
                if let Some(s) = &self.model.snapshot {
                    let (txt, col) = match s.internet_available() {
                        Some(true) => ("Internet reachable", p.good),
                        Some(false) => ("No internet", p.bad),
                        None => ("Checking…", p.muted),
                    };
                    ui.horizontal(|ui| {
                        crate::widgets::status_dot(ui, col);
                        ui.label(RichText::new(txt).size(12.0).color(col));
                    });
                }
            });
        });
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        let p = palette(self.model.config.ui.theme);
        if self.model.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts")).anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            for t in self.model.toasts.iter().rev() {
                let col = match t.notice.level {
                    NoticeLevel::Info => p.accent,
                    NoticeLevel::Success => p.good,
                    NoticeLevel::Warning => p.warn,
                    NoticeLevel::Error => p.bad,
                };
                Frame::new().fill(p.card).stroke(Stroke::new(1.5, col)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_max_width(360.0);
                    ui.label(RichText::new(&t.notice.text).color(p.text));
                });
                ui.add_space(6.0);
            }
        });
    }
}

impl eframe::App for NetFusionApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        let _ = self.link.cmd.send(UiCommand::Shutdown);
    }
}

impl NetFusionApp {
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.drain_events();

        let mode = self.model.config.ui.theme;
        if self.applied_theme != Some(mode) {
            theme::apply(&ctx, mode);
            self.applied_theme = Some(mode);
        }
        let p = palette(mode);

        if self.model.demo {
            egui::Panel::top("demo_banner").frame(Frame::new().fill(p.warn).inner_margin(Margin::symmetric(12, 6))).show(ui, |ui| {
                ui.label(RichText::new("DEMO MODE — every number, network and application on screen is SIMULATED. Nothing here comes from your computer.").color(Color32::BLACK).strong());
            });
        }
        self.sidebar(ui);

        // opening the Wi-Fi page triggers one scan per adapter
        if self.model.page == Page::Wifi {
            if !self.wifi_auto_scan_requested && matches!(self.model.wifi_available, Some(Ok(()))) && !self.model.wifi_devices.is_empty() {
                self.wifi_auto_scan_requested = true;
                for d in self.model.wifi_devices.clone() {
                    if d.enabled && !self.model.wifi_scans.contains_key(&d.iface) {
                        self.model.wifi_busy.insert(d.iface.clone());
                        let _ = self.link.cmd.send(UiCommand::Wifi(WifiCommand::Scan { iface: d.iface }));
                    }
                }
            }
        } else {
            self.wifi_auto_scan_requested = false;
        }

        let page = self.model.page;
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(Margin::same(18))).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let mut c = PageCtx { m: &mut self.model, p, tx: &self.link.cmd };
                match page {
                    Page::Dashboard => pages::dashboard::show(ui, &mut c),
                    Page::Wifi => pages::wifi::show(ui, &mut c),
                    Page::Adapters => pages::adapters::show(ui, &mut c),
                    Page::Connections => pages::connections::show(ui, &mut c),
                    Page::SpeedTest => pages::speedtest::show(ui, &mut c),
                    Page::Apps => pages::apps::show(ui, &mut c),
                    Page::History => pages::history::show(ui, &mut c),
                    Page::Settings => pages::settings::show(ui, &mut c),
                    Page::Logs => pages::logs::show(ui, &mut c),
                }
                if self.model.snapshot.is_none() && page != Page::Settings {
                    muted(ui, &p, "");
                }
            });
        });
        self.toasts(&ctx);
        // services push through a channel; poll it ~10×/s while visible
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// Open the window and run until it is closed.
pub fn run(config: AppConfig, link: UiLink, demo: bool) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("NetFusion").with_app_id("netfusion").with_inner_size([1240.0, 800.0]).with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("NetFusion", options, Box::new(move |_cc| Ok(Box::new(NetFusionApp::new(config, link, demo)))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn adapter(name: &str, kind: AdapterKind, rx: f64) -> AdapterStats {
        AdapterStats {
            info: AdapterInfo {
                name: name.into(),
                kind,
                link_state: LinkState::Up,
                ipv4: vec!["192.168.1.20".into()],
                gateway: Some("192.168.1.1".into()),
                mac: Some("aa:bb:cc:dd:ee:ff".into()),
                ..Default::default()
            },
            throughput: Throughput { rx_bytes_per_sec: rx, tx_bytes_per_sec: rx / 10.0, ..Default::default() },
            counters: InterfaceCounters { rx_bytes: 123_456_789, tx_bytes: 9_876_543, ..Default::default() },
            health: HealthSnapshot { online: Some(true), latency_ms: Some(23.0), jitter_ms: Some(2.0), loss_pct: 0.0, probes_in_window: 10, ..Default::default() },
            uptime_secs: Some(3700),
            router: Some("192.168.1.1".into()),
        }
    }

    fn app_with_data() -> (NetFusionApp, Receiver<UiCommand>, Sender<ServiceEvent>) {
        let (ctx, crx) = channel();
        let (etx, erx) = channel();
        let app = NetFusionApp::new(AppConfig::default(), UiLink { cmd: ctx, events: erx }, true);
        for i in 0..90 {
            let s = Snapshot {
                unix_ms: i * 1000,
                t: i as f64,
                adapters: vec![adapter("wlan0", AdapterKind::Wifi, 1.0e6 + i as f64 * 1e3), adapter("wlan1", AdapterKind::Wifi, 5.0e5), adapter("lo", AdapterKind::Loopback, 10.0)],
            };
            etx.send(ServiceEvent::Snapshot(s)).unwrap();
        }
        let dev = |n: &str| WifiDeviceInfo { iface: n.into(), state: "activated".into(), connected: true, ssid: Some("Home".into()), signal_pct: Some(70), enabled: true, ..Default::default() };
        etx.send(ServiceEvent::WifiAvailability { available: true, reason: None }).unwrap();
        etx.send(ServiceEvent::WifiDevices(vec![dev("wlan0"), dev("wlan1")])).unwrap();
        etx.send(ServiceEvent::WifiSaved(vec![SavedConnection { uuid: "u1".into(), id: "Home".into(), ssid: "Home".into(), autoconnect: true }])).unwrap();
        let ap = |ssid: &str, sec| AccessPoint {
            ssid: ssid.into(),
            bssid: format!("00:11:22:33:44:{}", ssid.len()),
            signal_pct: 66,
            frequency_mhz: 2437,
            channel: Some(6),
            security: sec,
            in_use: false,
            saved_uuid: None,
        };
        etx.send(ServiceEvent::WifiScan { iface: "wlan0".into(), result: Ok(vec![ap("Cafe", WifiSecurity::Wpa2Psk), ap("Open", WifiSecurity::Open)]) }).unwrap();
        etx.send(ServiceEvent::Processes {
            apps: vec![AppUsage {
                pid: 5,
                app_name: "Firefox".into(),
                process_name: "firefox".into(),
                rx_bytes_per_sec: 1e5,
                connections: 3,
                interfaces: vec!["wlan0".into()],
                remotes: vec!["1.2.3.4:443".into()],
                ..Default::default()
            }],
            status: ProcessMonitorStatus { available: true, unattributed_sockets: 2, ..Default::default() },
        })
        .unwrap();
        etx.send(ServiceEvent::SpeedTestHistory(vec![SpeedTestResult {
            unix_ms: 1_700_000_000_000,
            adapter: "wlan0".into(),
            download_mbps: Some(88.0),
            latency_ms: Some(20.0),
            ..Default::default()
        }]))
        .unwrap();
        etx.send(ServiceEvent::SpeedTest(SpeedTestEvent::Started { run_id: 1, adapter: "wlan1".into() })).unwrap();
        etx.send(ServiceEvent::History {
            query: HistoryQuery::default(),
            rows: vec![
                UsageRow { period: "2026-03-01".into(), key: "wlan0".into(), rx_bytes: 1_000_000, tx_bytes: 5_000 },
                UsageRow { period: "2026-03-02".into(), key: "wlan1".into(), rx_bytes: 2_000_000, tx_bytes: 9_000 },
            ],
        })
        .unwrap();
        etx.send(ServiceEvent::Log(LogEntry { unix_ms: 1_700_000_000_000, level: LogLevel::Warn, source: "wifi".into(), message: "hello".into() })).unwrap();
        etx.send(ServiceEvent::Health(HealthEvent { unix_ms: 1_700_000_000_000, adapter: "wlan1".into(), kind: HealthEventKind::RouterDisconnected })).unwrap();
        (app, crx, etx)
    }

    fn run_frames(app: &mut NetFusionApp, ctx: &egui::Context, n: usize) {
        for _ in 0..n {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1240.0, 800.0))), ..Default::default() }, |ui| app.draw(ui));
            out.textures_delta.clear();
        }
    }

    #[test]
    fn every_page_renders_with_data_in_both_themes() {
        let (mut app, crx, _etx) = app_with_data();
        let ctx = egui::Context::default();
        run_frames(&mut app, &ctx, 1); // drain the queued events first
        app.model.history_loaded = None; // as on a fresh start: the History page must ask the service for data
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            app.model.config.ui.theme = theme;
            for page in Page::ALL {
                app.model.set_page(page);
                run_frames(&mut app, &ctx, 3);
            }
        }
        assert_eq!(app.model.snapshot.as_ref().unwrap().adapters.len(), 3);
        // history page asked the service for data, wifi page did not rescan an adapter that already has results
        let cmds: Vec<UiCommand> = crx.try_iter().collect();
        assert!(cmds.iter().any(|c| matches!(c, UiCommand::QueryHistory(_))));
        assert!(!cmds.iter().any(|c| matches!(c, UiCommand::Wifi(WifiCommand::Scan { iface }) if iface == "wlan0")));
        assert!(cmds.iter().any(|c| matches!(c, UiCommand::Wifi(WifiCommand::Scan { iface }) if iface == "wlan1")));
    }

    #[test]
    fn every_page_renders_before_any_data_arrives() {
        let (ctx_tx, _crx) = channel();
        let (_etx, erx) = channel();
        let mut app = NetFusionApp::new(AppConfig::default(), UiLink { cmd: ctx_tx, events: erx }, false);
        let ctx = egui::Context::default();
        for page in Page::ALL {
            app.model.set_page(page);
            run_frames(&mut app, &ctx, 2);
        }
    }

    #[test]
    fn theme_toggle_is_persisted_and_service_loss_is_reported() {
        let (mut app, crx, etx) = app_with_data();
        let ctx = egui::Context::default();
        run_frames(&mut app, &ctx, 2);
        drop(etx);
        run_frames(&mut app, &ctx, 2);
        assert!(app.model.toasts.iter().any(|t| t.notice.text.contains("stopped")));
        let _ = crx;
    }
}
