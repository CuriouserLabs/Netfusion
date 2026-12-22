use thiserror::Error;

#[derive(Debug, Error)]
pub enum MonitorError {
    #[error("the kernel socket-diagnostics interface is not available: {0}")]
    Netlink(String),
    #[error("could not read /proc: {0}")]
    Proc(String),
}

pub type MonitorResult<T> = Result<T, MonitorError>;
