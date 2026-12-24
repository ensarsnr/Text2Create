//! The application's way to use AI models: registered providers, request
//! validation, and execution (ADR-0023).
//!
//! A request goes through three steps, so that each needs only what it uses:
//!
//! 1. [`Registry::prepare`] finds the chosen provider and model, validates
//!    the request, and checks it against the model's capabilities. Nothing
//!    is read from the key store and nothing is sent yet.
//! 2. [`PreparedRequest::connect`] creates the provider's adapter with its
//!    API key, if the provider needs one. The caller reads the key just
//!    before, and drops it right after.
//! 3. [`ConnectedRequest::run`] runs the request with [`crate::run`]: time
//!    limits, cancellation, the output limit, and the stream are handled
//!    there. Structured output is parsed as JSON.
//!
//! The service is provider-neutral: providers are registered with their
//! models and a function that creates their adapter, and requests name only
//! a provider and model identifier. It sends nothing but the request it is
//! given, never retries, and has no tools: model output is returned as data
//! and never acted on.
//!
//! A provider can also register a connection check, which confirms that the
//! provider accepts the key and offers a model without generating text
//! ([`ProviderRegistration::check_connection`]).
//!
//! Most providers have a fixed list of models. A provider whose models
//! depend on the user's computer, such as a local model server, is
//! registered with [`ProviderRegistration::listed`] instead: it has no models
//! until the application lists them ([`ProviderRegistration::list_models`])
//! and stores the result with [`Registry::set_models`].

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::{
    Cancellation, ChatRequest, FinishReason, Limits, Message, ModelDescriptor, OutputFormat,
    Provider, ProviderError, Usage, check, run,
};

/// The most messages of one request.
pub const MAX_MESSAGES: usize = 256;

/// The most bytes of the instructions, messages, and JSON schema of one
/// request together.
pub const MAX_REQUEST_BYTES: usize = 1 << 20;

/// The output token limit of a request that sets none, or the model's limit
/// if it is lower.
pub const DEFAULT_OUTPUT_TOKENS: u32 = 4_096;

/// The most characters of the name of a structured output.
const MAX_OUTPUT_NAME_CHARS: usize = 64;

/// Whether a provider needs an API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRequirement {
    /// The provider needs an API key, such as a cloud API.
    ApiKey,
    /// The provider needs no key, such as a local model server.
    None,
}

/// Creates the adapter of a provider for one of its models, with the API key
/// if the provider needs one.
type Connector = dyn Fn(Option<&[u8]>, &ModelDescriptor) -> Result<Box<dyn Provider>, ProviderError>
    + Send
    + Sync;

/// A list of models that has been prepared and sends its requests when it is
/// first polled. Dropping it aborts them.
pub type ModelListing =
    Pin<Box<dyn Future<Output = Result<Vec<ModelDescriptor>, ProviderError>> + Send>>;

/// Prepares a list of the models that a provider offers, with the API key
/// if the provider needs one.
type Lister = dyn Fn(Option<&[u8]>) -> Result<ModelListing, ProviderError> + Send + Sync;

/// The most models of a provider.
pub const MAX_MODELS: usize = 500;

/// The most characters of a model identifier.
const MAX_MODEL_ID_CHARS: usize = 200;

/// A connection check that has been prepared and sends its request when it
/// is first polled. Dropping it aborts the request.
pub type ConnectionCheck = Pin<Box<dyn Future<Output = Result<(), ProviderError>> + Send>>;

/// Prepares a connection check of a model, with the API key if the provider
/// needs one.
type Checker = dyn Fn(Option<&[u8]>, &str) -> Result<ConnectionCheck, ProviderError> + Send + Sync;

/// A provider that the application can use.
pub struct ProviderRegistration {
    id: &'static str,
    name: &'static str,
    models: Vec<ModelDescriptor>,
    key: KeyRequirement,
    connect: Arc<Connector>,
    check: Option<Box<Checker>>,
    list: Option<Box<Lister>>,
}

impl ProviderRegistration {
    /// A provider with an identifier (used in settings and as the key store
    /// account), a name shown to the user, the models of its adapter, and a
    /// function that creates the adapter.
    ///
    /// `connect` receives the API key if `key` is [`KeyRequirement::ApiKey`]
    /// and `None` otherwise. It must not send anything; the adapter sends its
    /// request when its stream is first polled (ADR-0020).
    pub fn new(
        id: &'static str,
        name: &'static str,
        models: Vec<ModelDescriptor>,
        key: KeyRequirement,
        connect: impl Fn(Option<&[u8]>) -> Result<Box<dyn Provider>, ProviderError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            id,
            name,
            models,
            key,
            connect: Arc::new(move |key, _: &ModelDescriptor| connect(key)),
            check: None,
            list: None,
        }
    }

    /// A provider whose models are listed when the application asks for
    /// them, such as a local model server whose models the user installs, or
    /// a cloud API whose models change often. It has no models until
    /// [`Registry::set_models`] stores some.
    ///
    /// `list` prepares a request for the provider's models, with the key as
    /// for `connect`; it must not send anything itself. `connect` is like that of [`ProviderRegistration::new`],
    /// but also receives the descriptor of the requested model, because the
    /// adapter cannot know the models in advance.
    pub fn listed(
        id: &'static str,
        name: &'static str,
        key: KeyRequirement,
        list: impl Fn(Option<&[u8]>) -> Result<ModelListing, ProviderError> + Send + Sync + 'static,
        connect: impl Fn(Option<&[u8]>, &ModelDescriptor) -> Result<Box<dyn Provider>, ProviderError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            id,
            name,
            models: Vec::new(),
            key,
            connect: Arc::new(connect),
            check: None,
            list: Some(Box::new(list)),
        }
    }

    /// Whether the provider's models are listed when the application asks
    /// for them ([`ProviderRegistration::listed`]).
    pub fn lists_models(&self) -> bool {
        self.list.is_some()
    }

    /// Prepares a list of the models that the provider offers now, or
    /// returns `None` if its models are fixed.
    ///
    /// The key is handled as by [`PreparedRequest::connect`]: a provider that
    /// needs one fails with [`AiError::MissingKey`] without it, and a
    /// provider that needs none is not given one. Nothing is sent until the
    /// list is awaited, and the result is not stored: the caller passes it
    /// to [`Registry::set_models`].
    pub fn list_models(&self, key: Option<&[u8]>) -> Option<Result<ModelListing, AiError>> {
        let list = self.list.as_ref()?;
        Some((|| Ok(list(self.key_for(key)?)?))())
    }

    /// Adds a connection check: a function that creates the adapter with the
    /// key, like the one given to [`ProviderRegistration::new`], and returns
    /// a request that checks that the provider accepts the key and offers the
    /// model, without generating text. It must not send anything itself.
    pub fn with_connection_check(
        mut self,
        check: impl Fn(Option<&[u8]>, &str) -> Result<ConnectionCheck, ProviderError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.check = Some(Box::new(check));
        self
    }

    /// Whether the provider has a connection check.
    pub fn can_check_connection(&self) -> bool {
        self.check.is_some()
    }

    /// Prepares a connection check of one of the provider's models, or
    /// returns `None` if the provider has no check.
    ///
    /// The key is handled as by [`PreparedRequest::connect`]: a provider that
    /// needs one fails with [`AiError::MissingKey`] without it, and a
    /// provider that needs none is not given one. An unknown model fails
    /// before the check is created. Nothing is sent until the check is
    /// awaited.
    pub fn check_connection(
        &self,
        model: &str,
        key: Option<&[u8]>,
    ) -> Option<Result<ConnectionCheck, AiError>> {
        let check = self.check.as_ref()?;
        Some((|| {
            if self.model(model).is_none() {
                return Err(ProviderError::UnknownModel {
                    model: model.to_owned(),
                }
                .into());
            }
            Ok(check(self.key_for(key)?, model)?)
        })())
    }

    /// The key to give the adapter: the key if the provider needs one, and
    /// nothing otherwise.
    fn key_for<'k>(&self, key: Option<&'k [u8]>) -> Result<Option<&'k [u8]>, AiError> {
        match self.key {
            KeyRequirement::ApiKey => Ok(Some(key.ok_or(AiError::MissingKey {
                provider: self.name,
            })?)),
            KeyRequirement::None => Ok(None),
        }
    }

    /// The identifier of the provider.
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// The name shown to the user.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The models that can be chosen.
    pub fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }

    /// Whether the provider needs an API key.
    pub fn key(&self) -> KeyRequirement {
        self.key
    }

    /// The model with this identifier.
    pub fn model(&self, id: &str) -> Option<&ModelDescriptor> {
        self.models.iter().find(|m| m.id == id)
    }
}

impl fmt::Debug for ProviderRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderRegistration")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("models", &self.models)
            .field("key", &self.key)
            .field("connection_check", &self.check.is_some())
            .field("lists_models", &self.list.is_some())
            .finish_non_exhaustive()
    }
}

/// The providers the application can use.
#[derive(Debug, Default)]
pub struct Registry {
    providers: Vec<ProviderRegistration>,
}

/// A provider was registered twice.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a provider with the identifier `{0}` is already registered")]
pub struct DuplicateProvider(pub &'static str);

impl Registry {
    /// A registry without providers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a provider. Identifiers must be unique.
    pub fn register(&mut self, provider: ProviderRegistration) -> Result<(), DuplicateProvider> {
        if self.provider(provider.id).is_some() {
            return Err(DuplicateProvider(provider.id));
        }
        self.providers.push(provider);
        Ok(())
    }

    /// The providers, in the order they were registered.
    pub fn providers(&self) -> &[ProviderRegistration] {
        &self.providers
    }

    /// The provider with this identifier.
    pub fn provider(&self, id: &str) -> Option<&ProviderRegistration> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Replaces the models of a provider whose models are listed
    /// ([`ProviderRegistration::listed`]), and returns the models that were
    /// kept.
    ///
    /// The descriptors come from outside the application, so they are
    /// checked: a model without an identifier or with an identifier longer
    /// than 200 characters or with control characters, a model whose
    /// output limit is zero or larger than its context, and a repeated
    /// identifier are left out, and at most [`MAX_MODELS`] are kept.
    /// Returns `None`, and changes nothing, for an unknown provider or one
    /// with a fixed list of models.
    pub fn set_models(
        &mut self,
        provider: &str,
        models: Vec<ModelDescriptor>,
    ) -> Option<&[ModelDescriptor]> {
        let registration = self
            .providers
            .iter_mut()
            .find(|p| p.id == provider && p.list.is_some())?;
        let mut kept: Vec<ModelDescriptor> = Vec::new();
        for model in models {
            if kept.len() == MAX_MODELS {
                break;
            }
            let valid_id = !model.id.is_empty()
                && model.id.chars().count() <= MAX_MODEL_ID_CHARS
                && !model.id.chars().any(char::is_control);
            let valid_limits =
                model.max_output_tokens > 0 && model.max_output_tokens <= model.context_tokens;
            if valid_id && valid_limits && !kept.iter().any(|m| m.id == model.id) {
                kept.push(model);
            }
        }
        registration.models = kept;
        Some(&registration.models)
    }

    /// Validates a request for a model of a provider.
    ///
    /// Refuses an unknown provider or model, a request that is empty, too
    /// large, or malformed, and a request that needs a capability the model
    /// lacks ([`check`]). Nothing is read from the key store and nothing is
    /// sent.
    pub fn prepare(
        &self,
        provider: &str,
        model: &str,
        request: AiRequest,
    ) -> Result<PreparedRequest, AiError> {
        let registration = self.provider(provider).ok_or(AiError::UnknownProvider)?;
        let descriptor = registration
            .model(model)
            .ok_or_else(|| ProviderError::UnknownModel {
                model: model.to_owned(),
            })?;
        let request = normalize(request, descriptor)?;
        check(&registration.models, &request)?;
        Ok(PreparedRequest {
            provider: registration.id,
            name: registration.name,
            key: registration.key,
            connect: Arc::clone(&registration.connect),
            model: descriptor.clone(),
            request,
        })
    }
}

/// A request of the application, for whichever model is chosen.
#[derive(Debug, Clone, PartialEq)]
pub struct AiRequest {
    /// Instructions for the model. Blank instructions are left out.
    pub system: Option<String>,
    /// The conversation, oldest first, ending with the user's message.
    pub messages: Vec<Message>,
    /// The form of the output.
    pub output: OutputFormat,
    /// The most output tokens, or `None` for [`DEFAULT_OUTPUT_TOKENS`] (at
    /// most the model's limit).
    pub max_output_tokens: Option<u32>,
}

fn invalid(reason: &str) -> ProviderError {
    ProviderError::InvalidRequest {
        reason: reason.to_owned(),
    }
}

/// Turns an application request into a request to `model`, refusing
/// malformed and oversized requests.
fn normalize(request: AiRequest, model: &ModelDescriptor) -> Result<ChatRequest, ProviderError> {
    if request.messages.is_empty() {
        return Err(invalid("it has no messages"));
    }
    if request.messages.len() > MAX_MESSAGES {
        return Err(ProviderError::InvalidRequest {
            reason: format!("it has more than {MAX_MESSAGES} messages"),
        });
    }
    if request.messages.iter().any(|m| m.content.trim().is_empty()) {
        return Err(invalid("a message is empty"));
    }
    let system = request.system.filter(|s| !s.trim().is_empty());
    let mut bytes = system.as_ref().map_or(0, String::len);
    for message in &request.messages {
        bytes = bytes.saturating_add(message.content.len());
    }
    if let OutputFormat::Json(json) = &request.output {
        let name = &json.name;
        if name.is_empty()
            || name.chars().count() > MAX_OUTPUT_NAME_CHARS
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(ProviderError::InvalidRequest {
                reason: format!(
                    "the output name must have 1 to {MAX_OUTPUT_NAME_CHARS} letters, digits, \
                     `_`, or `-`"
                ),
            });
        }
        bytes = bytes.saturating_add(json.schema.to_string().len());
    }
    if bytes > MAX_REQUEST_BYTES {
        return Err(ProviderError::InvalidRequest {
            reason: format!("it is larger than {} KiB", MAX_REQUEST_BYTES / 1024),
        });
    }
    Ok(ChatRequest {
        model: model.id.clone(),
        system,
        messages: request.messages,
        output: request.output,
        max_output_tokens: request
            .max_output_tokens
            .unwrap_or(DEFAULT_OUTPUT_TOKENS.min(model.max_output_tokens)),
    })
}

/// A validated request whose adapter has not been created yet.
pub struct PreparedRequest {
    provider: &'static str,
    name: &'static str,
    key: KeyRequirement,
    connect: Arc<Connector>,
    model: ModelDescriptor,
    request: ChatRequest,
}

impl PreparedRequest {
    /// The identifier of the provider.
    pub fn provider(&self) -> &'static str {
        self.provider
    }

    /// The model.
    pub fn model(&self) -> &str {
        &self.request.model
    }

    /// The request as it will be sent to the adapter.
    pub fn request(&self) -> &ChatRequest {
        &self.request
    }

    /// Whether [`PreparedRequest::connect`] needs an API key.
    pub fn needs_key(&self) -> bool {
        self.key == KeyRequirement::ApiKey
    }

    /// Creates the provider's adapter. A provider that needs a key fails
    /// with [`AiError::MissingKey`] without one; a provider that needs none
    /// is not given one. Nothing is sent.
    pub fn connect(self, key: Option<&[u8]>) -> Result<ConnectedRequest, AiError> {
        let key = match self.key {
            KeyRequirement::ApiKey => Some(key.ok_or(AiError::MissingKey {
                provider: self.name,
            })?),
            KeyRequirement::None => None,
        };
        let adapter = (self.connect)(key, &self.model)?;
        Ok(ConnectedRequest {
            provider: self.provider,
            adapter,
            request: self.request,
        })
    }
}

impl fmt::Debug for PreparedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedRequest")
            .field("provider", &self.provider)
            .field("model", &self.request.model)
            .finish_non_exhaustive()
    }
}

/// A request with its adapter, ready to run.
pub struct ConnectedRequest {
    provider: &'static str,
    adapter: Box<dyn Provider>,
    request: ChatRequest,
}

impl ConnectedRequest {
    /// The identifier of the provider.
    pub fn provider(&self) -> &'static str {
        self.provider
    }

    /// The model.
    pub fn model(&self) -> &str {
        &self.request.model
    }

    /// Runs the request with [`crate::run`] and returns the response. Each
    /// piece of text is passed to `on_text` as it arrives.
    ///
    /// The request is sent once and never retried. For structured output,
    /// the text is parsed as JSON; output that was cut off, refused, or is
    /// not JSON fails. The JSON is not checked against the schema here:
    /// features parse it into their own types and validate it before use.
    pub async fn run(
        self,
        limits: Limits,
        cancel: &Cancellation,
        on_text: impl FnMut(&str),
    ) -> Result<AiResponse, AiError> {
        let response = run(&*self.adapter, &self.request, limits, cancel, on_text).await?;
        let json = match self.request.output {
            OutputFormat::Text => None,
            OutputFormat::Json(_) => Some(response.json::<serde_json::Value>()?),
        };
        Ok(AiResponse {
            provider: self.provider,
            model: response.model,
            text: response.text,
            json,
            finish: response.finish,
            usage: response.usage,
        })
    }
}

impl fmt::Debug for ConnectedRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectedRequest")
            .field("provider", &self.provider)
            .field("model", &self.request.model)
            .finish_non_exhaustive()
    }
}

/// A complete response.
#[derive(Debug, Clone, PartialEq)]
pub struct AiResponse {
    /// The identifier of the provider that answered.
    pub provider: &'static str,
    /// The model that answered.
    pub model: String,
    /// The output text.
    pub text: String,
    /// The parsed output of a structured request. It is untrusted input.
    pub json: Option<serde_json::Value>,
    /// Why the model stopped. Structured output is always
    /// [`FinishReason::Completed`]; text can be cut off or refused.
    pub finish: FinishReason,
    /// The tokens used, if the provider reports them.
    pub usage: Option<Usage>,
}

/// Why a request of the application failed.
///
/// Messages are written for the user and contain no API keys, request
/// headers, or provider responses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AiError {
    /// The provider is not registered. The requested identifier is not
    /// repeated.
    #[error("this provider is not available")]
    UnknownProvider,
    /// The provider needs an API key and none is stored.
    #[error("no API key is stored for {provider}")]
    MissingKey {
        /// The name of the provider.
        provider: &'static str,
    },
    /// The provider, or the request for it, failed.
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

/// The kind of an [`AiError`], for callers that react to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The provider or its key is not set up.
    NotConfigured,
    /// The API key was not accepted.
    Authentication,
    /// The provider limits requests.
    RateLimited,
    /// A time limit was reached.
    TimedOut,
    /// The request was cancelled.
    Cancelled,
    /// The output cannot be used.
    InvalidOutput,
    /// The model declined to answer.
    Refused,
    /// The provider cannot be reached or failed.
    Unavailable,
    /// The request is not valid.
    InvalidRequest,
    /// The model is not available.
    UnknownModel,
    /// The model lacks a capability the request needs.
    Unsupported,
}

impl ErrorKind {
    /// A stable identifier, such as `rate_limited`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Authentication => "authentication",
            Self::RateLimited => "rate_limited",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::InvalidOutput => "invalid_output",
            Self::Refused => "refused",
            Self::Unavailable => "unavailable",
            Self::InvalidRequest => "invalid_request",
            Self::UnknownModel => "unknown_model",
            Self::Unsupported => "unsupported",
        }
    }
}

impl AiError {
    /// The kind of the error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::UnknownProvider | Self::MissingKey { .. } => ErrorKind::NotConfigured,
            Self::Provider(error) => match error {
                ProviderError::Authentication => ErrorKind::Authentication,
                ProviderError::RateLimited { .. } => ErrorKind::RateLimited,
                ProviderError::TimedOut { .. } => ErrorKind::TimedOut,
                ProviderError::Cancelled => ErrorKind::Cancelled,
                ProviderError::InvalidOutput { .. } => ErrorKind::InvalidOutput,
                ProviderError::Refused => ErrorKind::Refused,
                ProviderError::Unavailable { .. } => ErrorKind::Unavailable,
                ProviderError::InvalidRequest { .. } => ErrorKind::InvalidRequest,
                ProviderError::UnknownModel { .. } => ErrorKind::UnknownModel,
                ProviderError::Unsupported { .. } => ErrorKind::Unsupported,
            },
        }
    }

    /// Whether the same request may succeed when the user sends it again
    /// later. The service never retries by itself.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Provider(error) if error.is_retryable())
    }

    /// How long the provider asked to wait, if it said so.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Provider(ProviderError::RateLimited { retry_after }) => *retry_after,
            _ => None,
        }
    }
}
