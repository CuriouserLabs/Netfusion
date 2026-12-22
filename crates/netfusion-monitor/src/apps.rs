//! Friendly application names for well-known processes.

/// Map a process name / executable path to a friendly application name.
pub fn friendly_app_name(comm: &str, exe: Option<&str>) -> String {
    let base = exe.and_then(|e| e.rsplit('/').next()).unwrap_or(comm);
    let hay = format!("{} {}", comm.to_lowercase(), base.to_lowercase());
    let exe_lc = exe.unwrap_or("").to_lowercase();
    let has = |s: &str| hay.contains(s);
    let table: [(&[&str], &str); 14] = [
        (&["chrome", "google-chrome"], "Google Chrome"),
        (&["chromium"], "Chromium"),
        (&["firefox", "mozilla"], "Firefox"),
        (&["code", "vscode"], "Visual Studio Code"),
        (&["claude"], "Claude Code"),
        (&["steamwebhelper", "steam"], "Steam"),
        (&["discord"], "Discord"),
        (&["spotify"], "Spotify"),
        (&["telegram"], "Telegram"),
        (&["slack"], "Slack"),
        (&["thunderbird"], "Thunderbird"),
        (&["brave"], "Brave"),
        (&["apt", "dpkg", "unattended"], "APT / package manager"),
        (&["networkmanager", "systemd-resolve", "chronyd", "avahi"], "System network service"),
    ];
    for (needles, name) in table {
        for n in needles {
            // "code" is short; require an exact-ish match to avoid matching e.g. "decoder".
            let hit = if *n == "code" { comm.eq_ignore_ascii_case("code") || exe_lc.contains("/code") && base == "code" } else { has(n) };
            if hit {
                return (*name).to_string();
            }
        }
    }
    comm.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_apps() {
        assert_eq!(friendly_app_name("chrome", Some("/opt/google/chrome/chrome")), "Google Chrome");
        assert_eq!(friendly_app_name("firefox-bin", None), "Firefox");
        assert_eq!(friendly_app_name("code", Some("/usr/share/code/code")), "Visual Studio Code");
        assert_eq!(friendly_app_name("claude", None), "Claude Code");
        assert_eq!(friendly_app_name("steamwebhelper", None), "Steam");
        assert_eq!(friendly_app_name("Discord", None), "Discord");
        assert_eq!(friendly_app_name("spotify", None), "Spotify");
    }

    #[test]
    fn unknown_falls_back_to_process_name() {
        assert_eq!(friendly_app_name("myapp", Some("/home/u/bin/myapp")), "myapp");
        assert_eq!(friendly_app_name("decoder", None), "decoder");
    }
}
