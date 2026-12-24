//! Adapters for AI providers (ADR-0020, ADR-0022, ADR-0026, ADR-0027).
//!
//! Each adapter implements [`text2create_ai::Provider`] for one provider's
//! HTTP API. All of them use one HTTP client (`reqwest` over rustls), which
//! only speaks HTTPS (plain HTTP only to this computer), follows no
//! redirects, and is limited in time and size; this crate has no Tauri
//! dependency.
//!
//! The Gemini adapter lists the models that Google offers to the API key
//! when the application asks for them, because their names change often.
//!
//! The Ollama adapter talks to a server on this computer over plain HTTP and
//! needs no key; its models are those the user has installed, listed when
//! the application asks for them.
//!
//! Adapters receive an API key when they are created and keep it only in a
//! sensitive request header. They never put it into errors, events, or
//! debug output, and they never pass a provider's error message on.
//!
//! The `test-server` feature provides the `test_server` module, a local HTTP server
//! with scripted replies, so that adapters and their callers are tested
//! without a network connection or API key.

pub mod gemini;
mod http;
pub mod ollama;
pub mod openai;
mod sse;

#[cfg(any(test, feature = "test-server"))]
pub mod test_server;
