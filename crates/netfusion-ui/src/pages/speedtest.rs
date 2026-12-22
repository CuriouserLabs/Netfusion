use super::PageCtx;
use crate::widgets::*;
use egui::{RichText, Ui};
use netfusion_core::*;

pub fn show(ui: &mut Ui, c: &mut PageCtx) {
    let p = c.p;
    page_title(ui, &p, "Speed Test", "Real transfers, forced out through the chosen adapter — never silently via another one");
    let uplinks: Vec<String> = c.m.snapshot.as_ref().map(|s| s.uplinks().filter(|a| a.info.is_up() && !a.info.ipv4.is_empty()).map(|a| a.info.name.clone()).collect()).unwrap_or_default();

    card(ui, &p, |ui| {
        ui.horizontal_wrapped(|ui| {
            let running = c.m.speed.running;
            for name in &uplinks {
                if ui.add_enabled(!running, egui::Button::new(format!("Test {}", c.m.config.friendly_adapter_name(name)))).clicked() {
                    c.send(UiCommand::StartSpeedTest(SpeedTestTarget::Adapter(name.clone())));
                }
            }
            if ui.add_enabled(!running && uplinks.len() > 1, egui::Button::new("Test all, one by one")).clicked() {
                c.send(UiCommand::StartSpeedTest(SpeedTestTarget::AllSeparately));
            }
            if ui.add_enabled(!running && uplinks.len() > 1, egui::Button::new("Test all at the same time")).on_hover_text("Runs every link in parallel and adds up the results").clicked() {
                c.send(UiCommand::StartSpeedTest(SpeedTestTarget::Combined));
            }
            if ui.add_enabled(running, egui::Button::new("Cancel")).clicked() {
                c.send(UiCommand::CancelSpeedTest);
            }
        });
        if uplinks.is_empty() {
            muted(ui, &p, "No connected adapter to test.");
        }
        muted(
            ui,
            &p,
            format!(
                "Server: {} · {} s per direction · {} parallel streams. Tests use real bandwidth.",
                c.m.config.speedtest.download_url.split('/').nth(2).unwrap_or("?"),
                c.m.config.speedtest.duration_secs,
                c.m.config.speedtest.parallel_streams
            ),
        );
    });
    ui.add_space(8.0);

    if !c.m.speed.progress.is_empty() {
        card(ui, &p, |ui| {
            for (adapter, (phase, mbps, frac)) in &c.m.speed.progress {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(adapter).strong());
                    ui.add(egui::ProgressBar::new(*frac as f32).desired_width(260.0).text(format!("{} {:.1} Mbit/s", phase.label(), mbps)));
                });
            }
        });
        ui.add_space(8.0);
    }
    if let Some((d, u)) = c.m.speed.combined {
        card(ui, &p, |ui| {
            ui.label(RichText::new("Combined result (all links at once)").strong());
            ui.horizontal(|ui| {
                stat(ui, &p, "Download", format!("{d:.1} Mbit/s"), Some(p.rx));
                ui.add_space(20.0);
                stat(ui, &p, "Upload", format!("{u:.1} Mbit/s"), Some(p.tx));
            });
            muted(ui, &p, "This is the sum over several parallel connections. A single connection cannot reach this speed.");
        });
        ui.add_space(8.0);
    }

    card(ui, &p, |ui| {
        ui.label(RichText::new("Results").strong().size(16.0));
        if c.m.speed.results.is_empty() {
            muted(ui, &p, "No tests yet.");
            return;
        }
        egui::Grid::new("speed_results").striped(true).num_columns(8).spacing([16.0, 6.0]).show(ui, |ui| {
            for h in ["When", "Adapter", "Download", "Upload", "Latency", "Jitter", "Loss", "Note"] {
                ui.label(RichText::new(h).color(p.muted));
            }
            ui.end_row();
            for r in c.m.speed.results.iter().take(30) {
                ui.label(fmt_time(r.unix_ms));
                ui.label(&r.adapter);
                ui.label(opt(r.download_mbps, " Mbit/s", 1));
                ui.label(opt(r.upload_mbps, " Mbit/s", 1));
                ui.label(opt(r.latency_ms, " ms", 0));
                ui.label(opt(r.jitter_ms, " ms", 1));
                ui.label(opt(r.loss_pct, " %", 0));
                match &r.error {
                    Some(e) => ui.label(RichText::new(e).color(p.warn)),
                    None => ui.label(""),
                };
                ui.end_row();
            }
        });
    });
}

fn opt(v: Option<f64>, unit: &str, dec: usize) -> String {
    v.map(|v| format!("{v:.dec$}{unit}")).unwrap_or_else(|| "—".into())
}

/// `unix_ms` → "YYYY-MM-DD HH:MM" in UTC (kept dependency-free; the history page uses the DB's local time).
pub fn fmt_time(unix_ms: u64) -> String {
    if unix_ms == 0 {
        return "—".into();
    }
    let secs = (unix_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, (rem % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::fmt_time;

    #[test]
    fn time_formatting() {
        assert_eq!(fmt_time(0), "—");
        assert_eq!(fmt_time(1_700_000_000_000), "2023-11-14 22:13 UTC");
        assert_eq!(fmt_time(951_782_400_000), "2000-02-29 00:00 UTC");
    }
}
