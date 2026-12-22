//! Pure helpers: security classification, state/reason decoding.

use netfusion_core::WifiSecurity;

const NM_802_11_AP_FLAGS_PRIVACY: u32 = 0x1;
const KEY_MGMT_PSK: u32 = 0x100;
const KEY_MGMT_802_1X: u32 = 0x200;
const KEY_MGMT_SAE: u32 = 0x400;

/// Classify an access point from `Flags`, `WpaFlags`, `RsnFlags`.
pub fn classify_security(flags: u32, wpa: u32, rsn: u32) -> WifiSecurity {
    let any = wpa | rsn;
    if any & KEY_MGMT_802_1X != 0 {
        WifiSecurity::Enterprise
    } else if rsn & KEY_MGMT_SAE != 0 && rsn & KEY_MGMT_PSK == 0 {
        WifiSecurity::Wpa3Sae
    } else if rsn & (KEY_MGMT_PSK | KEY_MGMT_SAE) != 0 {
        WifiSecurity::Wpa2Psk // includes WPA2/WPA3 transitional networks (PSK works)
    } else if wpa & KEY_MGMT_PSK != 0 {
        WifiSecurity::WpaPsk
    } else if flags & NM_802_11_AP_FLAGS_PRIVACY != 0 {
        WifiSecurity::Wep
    } else if any == 0 {
        WifiSecurity::Open
    } else {
        WifiSecurity::Unknown
    }
}

/// NM_DEVICE_STATE_* → short text.
pub fn device_state_label(state: u32) -> &'static str {
    match state {
        10 => "unmanaged",
        20 => "unavailable",
        30 => "disconnected",
        40 => "preparing",
        50 => "configuring",
        60 => "authenticating",
        70 => "obtaining IP address",
        80 => "checking connectivity",
        90 => "waiting for secondary connections",
        100 => "connected",
        110 => "disconnecting",
        120 => "failed",
        _ => "unknown",
    }
}

/// NM_DEVICE_STATE_REASON_* → what to tell the user.
pub fn failure_reason(reason: u32) -> String {
    match reason {
        // 7 = NO_SECRETS, 8 = SUPPLICANT_DISCONNECT, 9 = SUPPLICANT_CONFIG_FAILED, 10 = SUPPLICANT_FAILED, 11 = SUPPLICANT_TIMEOUT
        7 | 9 | 10 => "the password was not accepted or the router refused authentication".into(),
        8 | 11 => "the router did not complete the secure handshake (wrong password or weak signal)".into(),
        15..=17 => "the router did not hand out an IP address (DHCP failed)".into(),
        53 => "the network could not be found".into(),
        5 | 6 => "the adapter configuration failed".into(),
        _ => format!("NetworkManager reported failure code {reason}"),
    }
}

/// Is this failure reason one that most likely means a wrong password?
pub fn is_password_failure(reason: u32) -> bool {
    matches!(reason, 7..=11)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(classify_security(0, 0, 0), WifiSecurity::Open);
        assert_eq!(classify_security(1, 0, 0), WifiSecurity::Wep);
        assert_eq!(classify_security(1, 0x100, 0), WifiSecurity::WpaPsk);
        assert_eq!(classify_security(1, 0, 0x100), WifiSecurity::Wpa2Psk);
        assert_eq!(classify_security(1, 0, 0x400), WifiSecurity::Wpa3Sae);
        assert_eq!(classify_security(1, 0, 0x500), WifiSecurity::Wpa2Psk, "transitional WPA2/WPA3 accepts a PSK");
        assert_eq!(classify_security(1, 0, 0x200), WifiSecurity::Enterprise);
        assert!(WifiSecurity::Wpa2Psk.needs_password());
        assert!(!WifiSecurity::Open.needs_password());
    }

    #[test]
    fn reasons() {
        assert!(is_password_failure(7));
        assert!(is_password_failure(11));
        assert!(!is_password_failure(16));
        assert!(failure_reason(7).contains("password"));
        assert!(failure_reason(16).contains("DHCP"));
        assert!(failure_reason(999).contains("999"));
        assert_eq!(device_state_label(100), "connected");
        assert_eq!(device_state_label(0), "unknown");
    }
}
