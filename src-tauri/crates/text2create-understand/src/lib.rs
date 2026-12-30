//! The "Understand" step of Text2Create (ADR-0024): AI features that turn
//! what the user writes into Project IR records.
//!
//! Each feature has a versioned prompt in `prompts/`, a JSON schema for the
//! model's answer, and strict validation of that answer. Its output is a
//! change set for the Project IR's write path, applied with a model
//! interpretation source that records the provider, the model, and digests
//! of the prompt and the response. The features build requests for the AI
//! service of `text2create-ai` and read its responses; they send nothing
//! themselves, and the model's answer is untrusted input that is validated
//! before anything is derived from it.
//!
//! This crate has no Tauri dependency.

pub mod clarification;
pub mod modeling;
pub mod planning;
pub mod requirements;
