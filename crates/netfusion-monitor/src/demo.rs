//! **Simulated** per-application data for demo mode (clearly labelled "(simulated)").

use netfusion_core::{AppUsage, ProcessMonitorStatus};

pub struct DemoProcessSource {
    tick: u64,
    totals: [(u64, u64); 8],
}

const APPS: [(&str, &str, u32, &str, f64, f64, &str); 8] = [
    ("Google Chrome (simulated)", "chrome", 4101, "/opt/google/chrome/chrome", 1.6e6, 1.2e5, "wlan0"),
    ("Firefox (simulated)", "firefox", 4220, "/usr/lib/firefox/firefox", 6.0e5, 4.0e4, "wlan0"),
    ("Claude Code (simulated)", "claude", 5310, "/usr/local/bin/claude", 8.0e4, 3.0e4, "wlan1"),
    ("Visual Studio Code (simulated)", "code", 5902, "/usr/share/code/code", 4.0e4, 1.5e4, "wlan1"),
    ("Steam (simulated)", "steamwebhelper", 6120, "/home/user/.steam/steam", 1.2e6, 2.0e4, "wlan2"),
    ("Discord (simulated)", "Discord", 6401, "/usr/share/discord/Discord", 5.0e4, 4.0e4, "wlan2"),
    ("Spotify (simulated)", "spotify", 6555, "/usr/share/spotify/spotify", 2.0e5, 5.0e3, "wlan1"),
    ("Package manager (simulated)", "apt", 7001, "/usr/bin/apt", 3.0e5, 1.0e3, "wlan0"),
];

impl DemoProcessSource {
    pub fn new() -> Self {
        Self { tick: 0, totals: [(0, 0); 8] }
    }

    pub fn tick(&mut self) -> (Vec<AppUsage>, ProcessMonitorStatus) {
        self.tick += 1;
        let t = self.tick as f64;
        let mut v = Vec::new();
        for (i, (name, proc, pid, exe, rx, tx, iface)) in APPS.iter().enumerate() {
            let wobble = 0.5 + 0.5 * ((t / (4.0 + i as f64)) + i as f64).sin().abs();
            let (r, x) = (rx * wobble, tx * wobble);
            self.totals[i].0 += r as u64;
            self.totals[i].1 += x as u64;
            v.push(AppUsage {
                pid: *pid,
                app_name: (*name).into(),
                process_name: (*proc).into(),
                exe_path: Some((*exe).into()),
                rx_bytes_per_sec: r,
                tx_bytes_per_sec: x,
                rx_total: self.totals[i].0,
                tx_total: self.totals[i].1,
                connections: 2 + i as u32,
                interfaces: vec![(*iface).into()],
                remotes: vec![format!("203.0.113.{}:443", 10 + i)],
            });
        }
        (v, ProcessMonitorStatus { available: true, note: Some("SIMULATED DATA (demo mode) — not real traffic.".into()), ..Default::default() })
    }
}

impl Default for DemoProcessSource {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_labelled_simulated() {
        let (apps, st) = DemoProcessSource::new().tick();
        assert!(apps.iter().all(|a| a.app_name.contains("simulated")));
        assert!(st.note.unwrap().contains("SIMULATED"));
    }
}
