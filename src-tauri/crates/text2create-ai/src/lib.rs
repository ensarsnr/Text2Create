//! The provider-neutral interface to AI models (ADR-0007, ADR-0020).
//!
//! Every AI request of Text2Create goes through a [`Provider`]: an adapter
//! for one provider (a cloud API or a local model server) that describes its
//! models with [`ModelDescriptor`]s and answers a [`ChatRequest`] with a
//! stream of [`StreamEvent`]s. This crate has no provider adapters, no HTTP
//! client, and no Tauri dependency; adapters live in their own modules or
//! crates and are written against this interface.
//!
//! Callers do not read a provider's stream themselves. They call [`run`],
//! which:
//!
//! 1. checks the request against the model's capabilities with [`check`],
//!    so a missing capability fails clearly before anything is sent;
//! 2. reads the stream and passes text to the caller as it arrives;
//! 3. enforces the [`Limits`] of the request and stops at once when its
//!    [`Cancellation`] is cancelled; in every case the stream is dropped,
//!    which aborts the request;
//! 4. returns the complete [`Response`].
//!
//! The application does not call adapters directly either. It registers
//! them in a [`service::Registry`] and sends its requests through the
//! [`service`] module, which finds the chosen provider and model, validates
//! the request before any key is read or anything is sent, creates the
//! adapter with its key, and runs the request with [`run`] (ADR-0023).
//!
//! Model output is untrusted input. [`Response::json`] parses structured
//! output strictly into a Rust type and rejects output that was cut off or
//! refused; the result must still be validated like any other input (for
//! changes to a project, by the Project IR) before it is used.
//!
//! API keys are not part of this interface: adapters receive them when they
//! are created and must never put them into requests to the frontend,
//! [`ProviderError`]s, events, logs, or prompts.

mod cancel;
mod error;
mod model;
mod request;
mod run;
pub mod service;

#[cfg(any(test, feature = "fake"))]
pub mod fake;

use std::pin::Pin;

pub use cancel::Cancellation;
pub use error::{Capability, ProviderError};
pub use model::{ModelDescriptor, StructuredOutput};
pub use request::{
    ChatRequest, FinishReason, JsonOutput, Message, OutputFormat, Response, Role, StreamEvent,
    Usage,
};
pub use run::{Limits, MAX_OUTPUT_BYTES_PER_TOKEN, check, run};

/// The events of one response, ending with [`StreamEvent::Finished`] or an
/// error.
pub type EventStream =
    Pin<Box<dyn futures_core::Stream<Item = Result<StreamEvent, ProviderError>> + Send>>;

/// An adapter for one AI provider.
///
/// The trait is object safe, so the application can hold the configured
/// providers as `Box<dyn Provider>`.
pub trait Provider: Send + Sync {
    /// A short, readable name of the provider, such as `OpenAI` or `Ollama`.
    fn name(&self) -> &str;

    /// The models this adapter supports, with their capabilities. The list is
    /// static: it does not query the provider.
    fn models(&self) -> &[ModelDescriptor];

    /// Starts a request and returns its events.
    ///
    /// [`run`] calls this only for requests that passed [`check`]. Nothing
    /// may be sent before the stream is first polled, and dropping the stream
    /// must abort the request. A model without streaming yields its whole
    /// text as one [`StreamEvent::TextDelta`]. Errors must not contain API
    /// keys, request headers, or response bodies verbatim.
    fn start(&self, request: &ChatRequest) -> EventStream;
}
