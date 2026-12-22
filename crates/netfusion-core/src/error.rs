use thiserror::Error;

/// Errors raised by the core crate (configuration handling).
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("could not read or write {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("configuration file is not valid TOML: {0}")]
    ParseConfig(#[from] toml::de::Error),
    #[error("could not serialise configuration: {0}")]
    SerializeConfig(#[from] toml::ser::Error),
    #[error("invalid configuration: {0}")]
    Invalid(String),
    #[error("no configuration directory is available on this system")]
    NoConfigDir,
}

pub type CoreResult<T> = Result<T, CoreError>;
