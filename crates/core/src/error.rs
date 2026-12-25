use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoreErrorPayload {
    pub status: u16,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("access denied: {0}")]
    AccessDenied(String),

    #[error("egress denied: {0}")]
    EgressDenied(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("upstream error (HTTP {status}): {message}")]
    Upstream { status: u16, message: String },

    #[error("internal error: {0}")]
    Internal(String),
}

impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::AccessDenied(_) => "access_denied",
            CoreError::EgressDenied(_) => "egress_denied",
            CoreError::Conflict(_) => "conflict",
            CoreError::NotFound(_) => "not_found",
            CoreError::InvalidInput(_) => "invalid_input",
            CoreError::Io(_) => "io_error",
            CoreError::Serialization(_) => "serialization_error",
            CoreError::Upstream { .. } => "upstream_error",
            CoreError::Internal(_) => "internal_error",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            CoreError::AccessDenied(_) | CoreError::EgressDenied(_) => 403,
            CoreError::Conflict(_) => 409,
            CoreError::NotFound(_) => 404,
            CoreError::InvalidInput(_) => 400,
            CoreError::Upstream { .. } => 502,
            CoreError::Io(_) | CoreError::Serialization(_) | CoreError::Internal(_) => 500,
        }
    }

    pub fn to_payload(&self) -> CoreErrorPayload {
        CoreErrorPayload {
            status: self.http_status(),
            code: self.code().to_string(),
            message: self.to_string(),
        }
    }
}

impl From<&CoreError> for CoreErrorPayload {
    fn from(value: &CoreError) -> Self {
        value.to_payload()
    }
}

impl From<CoreError> for CoreErrorPayload {
    fn from(value: CoreError) -> Self {
        value.to_payload()
    }
}

pub type CoreResult<T> = Result<T, CoreError>;
