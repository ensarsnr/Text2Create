//! Errors of AI requests.

use std::time::Duration;

/// Why a request failed.
///
/// Messages are written for the user. They never contain API keys, request
/// headers, or response bodies verbatim.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    /// The provider rejected the API key or other credentials.
    #[error("the provider did not accept the API key")]
    Authentication,
    /// The provider limits the rate of requests or the account's usage.
    #[error("the provider limits requests at the moment{}", retry_text(.retry_after))]
    RateLimited {
        /// How long the provider asked to wait, if it said so.
        retry_after: Option<Duration>,
    },
    /// The response did not arrive within a limit of the request.
    #[error("the model did not respond within {} seconds", .after.as_secs())]
    TimedOut {
        /// The limit that was reached.
        after: Duration,
    },
    /// The request was cancelled.
    #[error("the request was cancelled")]
    Cancelled,
    /// The output cannot be used.
    #[error("the model's output cannot be used: {reason}")]
    InvalidOutput {
        /// What is wrong with it.
        reason: String,
    },
    /// The model declined to answer.
    #[error("the model declined to answer")]
    Refused,
    /// The provider cannot be reached or failed.
    #[error("the provider is not available: {reason}")]
    Unavailable {
        /// What happened.
        reason: String,
    },
    /// The request is not valid for the model or was rejected by the
    /// provider.
    #[error("the request is not valid: {reason}")]
    InvalidRequest {
        /// What is wrong with it.
        reason: String,
    },
    /// The provider has no model with this identifier.
    #[error("the model `{model}` is not available from this provider")]
    UnknownModel {
        /// The requested identifier.
        model: String,
    },
    /// The model lacks a capability that the request needs.
    #[error("the model `{model}` does not support {capability}")]
    Unsupported {
        /// The requested model.
        model: String,
        /// The missing capability.
        capability: Capability,
    },
}

impl ProviderError {
    /// Whether the same request may succeed when it is sent again later.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. } | Self::TimedOut { .. } | Self::Unavailable { .. }
        )
    }
}

fn retry_text(retry_after: &Option<Duration>) -> String {
    match retry_after {
        Some(after) => format!("; try again in {} seconds", after.as_secs().max(1)),
        None => String::new(),
    }
}

/// A capability that a request can need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Capability {
    /// Output as JSON ([`crate::StructuredOutput::JsonObject`] or better).
    #[error("structured JSON output")]
    JsonOutput,
    /// Output constrained to a JSON schema
    /// ([`crate::StructuredOutput::JsonSchema`]).
    #[error("output constrained to a JSON schema")]
    JsonSchema,
}
