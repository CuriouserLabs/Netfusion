use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("unexpected format in {what}: {detail}")]
    Parse { what: &'static str, detail: String },
    #[error("network provider failed: {0}")]
    Provider(String),
}

pub type NetworkResult<T> = Result<T, NetworkError>;
