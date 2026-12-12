//! Capability descriptors of models.

/// A model and what it can do, as declared by its adapter.
///
/// Differences between models are stated here rather than hidden: callers
/// choose a model that has the capabilities a task needs, and [`crate::check`]
/// refuses requests that need a capability the model lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDescriptor {
    /// The provider's identifier of the model, as sent in requests.
    pub id: String,
    /// The number of input and output tokens together that the model accepts.
    pub context_tokens: u32,
    /// The most output tokens of one response.
    pub max_output_tokens: u32,
    /// How far the provider guarantees structured output.
    pub structured_output: StructuredOutput,
    /// Whether the model can call tools. Tool requests are not part of the
    /// interface yet.
    pub tool_calling: bool,
    /// Whether the provider streams the output. Without streaming, the whole
    /// text arrives at once.
    pub streaming: bool,
}

/// How far a provider guarantees the form of structured output. Output is
/// validated in every case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructuredOutput {
    /// No JSON output: the model can only be asked for JSON in the prompt,
    /// which is not enough for structured requests.
    None,
    /// The provider guarantees syntactically valid JSON, but not that it
    /// matches the schema.
    JsonObject,
    /// The provider constrains the output to the requested JSON schema.
    JsonSchema,
}
