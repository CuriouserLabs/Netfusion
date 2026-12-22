use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RoutingError {
    #[error("invalid routing configuration: {}", .0.join("; "))]
    InvalidConfig(Vec<String>),
    #[error("none of the selected adapters has an IPv4 address and gateway yet — connect them first")]
    NoUsableUplink,
    #[error("bonded mode is not available: {0}")]
    BondingUnavailable(String),
    #[error("refused unsafe operation: {0}")]
    Unsafe(String),
    #[error("required program '{0}' was not found; install the 'iproute2' (ip, tc) and 'nftables' packages")]
    ProgramMissing(String),
    #[error("permission denied while running `{0}` — routing changes need administrator authorisation (PolicyKit)")]
    PermissionDenied(String),
    #[error("`{command}` failed (exit {code:?}): {stderr}")]
    CommandFailed { command: String, code: Option<i32>, stderr: String },
    #[error("applying the plan failed at step {step} ({command}): {cause}. {rollback}")]
    ApplyFailed { step: usize, command: String, cause: String, rollback: String },
    #[error("could not read or write the rollback state file {path}: {message}")]
    State { path: String, message: String },
}

pub type RoutingResult<T> = Result<T, RoutingError>;
