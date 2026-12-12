//! Requests, events, and responses.

use serde::de::DeserializeOwned;

use crate::ProviderError;

/// A chat-style request to one model.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// The [`crate::ModelDescriptor::id`] of the model.
    pub model: String,
    /// Instructions for the model, kept apart from the conversation.
    pub system: Option<String>,
    /// The conversation so far, oldest first. The last message is the user's.
    pub messages: Vec<Message>,
    /// The form of the output.
    pub output: OutputFormat,
    /// The most output tokens of the response, at most the model's
    /// [`crate::ModelDescriptor::max_output_tokens`].
    pub max_output_tokens: u32,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Who wrote it.
    pub role: Role,
    /// Its text.
    pub content: String,
}

impl Message {
    /// A message from the user.
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
        }
    }

    /// A message from the model, from earlier in the conversation.
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
        }
    }
}

/// The writer of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The user, or Text2Create on the user's behalf.
    User,
    /// The model.
    Assistant,
}

/// The form of the output.
#[derive(Debug, Clone, PartialEq)]
pub enum OutputFormat {
    /// Free text.
    Text,
    /// A JSON value that is meant to match a schema.
    Json(JsonOutput),
}

/// A request for structured output.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonOutput {
    /// A short name of the output, such as `requirements`. Some providers
    /// require one.
    pub name: String,
    /// The JSON schema of the output, as a JSON object.
    pub schema: serde_json::Value,
    /// Whether the provider must constrain the output to the schema. If not,
    /// a model that only guarantees valid JSON is accepted too. The output is
    /// validated in both cases.
    pub require_schema: bool,
}

/// An event of a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// The next piece of the output text.
    TextDelta(String),
    /// The response is complete. Events after it are ignored.
    Finished {
        /// Why the model stopped.
        reason: FinishReason,
        /// The tokens used, if the provider reports them.
        usage: Option<Usage>,
    },
}

/// Why a model stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// The model finished its answer.
    Completed,
    /// The output reached its token limit and is cut off.
    OutputLimit,
    /// The model or the provider's filters declined to answer.
    Refused,
}

/// The tokens a request used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Tokens of the request.
    pub input_tokens: u32,
    /// Tokens of the output.
    pub output_tokens: u32,
}

/// A complete response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The model that answered.
    pub model: String,
    /// The output text.
    pub text: String,
    /// Why the model stopped.
    pub finish: FinishReason,
    /// The tokens used, if the provider reports them.
    pub usage: Option<Usage>,
}

impl Response {
    /// Parses the output as JSON into `T`.
    ///
    /// Output that was cut off or refused is rejected, and so is output that
    /// `T` does not accept; types for model output should use
    /// `#[serde(deny_unknown_fields)]`. The result is still untrusted input.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ProviderError> {
        match self.finish {
            FinishReason::Completed => {}
            FinishReason::OutputLimit => {
                return Err(ProviderError::InvalidOutput {
                    reason: "the output was cut off at its token limit".to_owned(),
                });
            }
            FinishReason::Refused => return Err(ProviderError::Refused),
        }
        serde_json::from_str(&self.text).map_err(|e| ProviderError::InvalidOutput {
            reason: format!("it is not the expected JSON ({e})"),
        })
    }
}
