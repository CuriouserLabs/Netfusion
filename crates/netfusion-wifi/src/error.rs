use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum WifiError {
    #[error("NetworkManager is not available: {0}. Install and start NetworkManager (`sudo systemctl enable --now NetworkManager`).")]
    NetworkManagerUnavailable(String),
    #[error("no Wi-Fi adapter named '{0}' (was a USB adapter unplugged?)")]
    NoSuchAdapter(String),
    #[error("the network '{0}' is not in range of this adapter — scan again")]
    NetworkNotFound(String),
    #[error("could not connect to '{0}': the password was not accepted")]
    WrongPassword(String),
    #[error("'{0}' is a secured network — enter its password")]
    PasswordRequired(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("connecting to '{0}' timed out after {1} seconds")]
    Timeout(String, u64),
    #[error("not authorised: {0}. Your desktop session may not be allowed to change network settings.")]
    PermissionDenied(String),
    #[error("could not connect: {0}")]
    ActivationFailed(String),
    #[error("D-Bus error: {0}")]
    DBus(String),
    #[error("no saved connection with id {0}")]
    NoSuchConnection(String),
}

pub type WifiResult<T> = Result<T, WifiError>;

impl From<zbus::Error> for WifiError {
    fn from(e: zbus::Error) -> Self {
        match &e {
            zbus::Error::MethodError(name, msg, _) => {
                let n = name.as_str();
                let m = msg.clone().unwrap_or_default();
                if n.contains("PermissionDenied") || n.contains("NotAuthorized") || n.contains("AccessDenied") {
                    WifiError::PermissionDenied(m)
                } else if n.contains("ServiceUnknown") || n.contains("NameHasNoOwner") {
                    WifiError::NetworkManagerUnavailable("the service is not running".into())
                } else {
                    WifiError::DBus(format!("{n}: {m}"))
                }
            }
            zbus::Error::InputOutput(io) => WifiError::NetworkManagerUnavailable(format!("cannot reach the system D-Bus ({io})")),
            _ => WifiError::DBus(e.to_string()),
        }
    }
}

impl From<zbus::fdo::Error> for WifiError {
    fn from(e: zbus::fdo::Error) -> Self {
        WifiError::from(zbus::Error::from(e))
    }
}
