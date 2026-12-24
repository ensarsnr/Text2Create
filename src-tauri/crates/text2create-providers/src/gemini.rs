//! The Gemini adapter (#83, ADR-0027).
//!
//! Requests go to the Gemini API's `streamGenerateContent` method with
//! `alt=sse`, and its server-sent events are read as they arrive. Every
//! event is a partial response: the text of its candidate's parts, and on
//! the last one the finish reason. The response is complete when the server
//! ends the stream after an event with a finish reason.
//!
//! The models are those that Google offers to the API key, listed from
//! `GET /v1beta/models` when the user asks, because their names change
//! often. Only Gemini models that generate text are kept.
//!
//! The key is sent only in the sensitive `x-goog-api-key` header, never in
//! a URL. Gemini's error messages are never passed on; only the HTTP status
//! and short codes such as `invalid_argument` are.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderValue};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use text2create_ai::{
    ChatRequest, EventStream, FinishReason, ModelDescriptor, OutputFormat, Provider, ProviderError,
    Role, StreamEvent, StructuredOutput, Usage,
};

use crate::http::{self, Endpoint};
use crate::sse::SseReader;

/// The Gemini API.
pub const ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta";

/// The time limit of a connection test.
pub const CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The time limit of one page of the model list.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// The header that carries the API key.
const KEY_HEADER: &str = "x-goog-api-key";

/// The most models that are kept from a list.
const MAX_MODELS: usize = 200;

/// The most pages of the model list that are read.
const MAX_LIST_PAGES: usize = 5;

/// The most bytes of one page of the model list.
const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;

/// The most characters of a model identifier, which is part of a URL.
const MAX_MODEL_ID_CHARS: usize = 100;

/// Parts of model identifiers of Gemini models that do not answer with
/// text, such as image, speech, embedding, and live audio models.
const NOT_TEXT_MODELS: &[&str] = &[
    "embedding",
    "image",
    "tts",
    "live",
    "audio",
    "robotics",
    "computer-use",
];

/// The most bytes of one event. An event carries one piece of the output.
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

/// The most bytes of one streamed response, events and their framing
/// included. [`text2create_ai::run`] limits the text separately.
const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// An adapter for the Gemini API with one API key.
///
/// It holds the key in a sensitive header for as long as it exists, so the
/// application creates one for each use, from the key in the Keychain,
/// instead of keeping it.
pub struct Gemini {
    client: Client,
    endpoint: Endpoint,
    key: HeaderValue,
    models: Vec<ModelDescriptor>,
}

impl fmt::Debug for Gemini {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gemini")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl Gemini {
    /// An adapter for the Gemini API that can use these models, which come
    /// from [`Gemini::list_models`]. Listing models and checking the
    /// connection need none.
    pub fn new(api_key: &[u8], models: Vec<ModelDescriptor>) -> Result<Self, ProviderError> {
        Self::with_endpoint(ENDPOINT, api_key, models)
    }

    /// An adapter for another endpoint of the same API: an HTTPS URL, or a
    /// plain HTTP URL on this computer, as used by tests.
    pub fn with_endpoint(
        endpoint: &str,
        api_key: &[u8],
        models: Vec<ModelDescriptor>,
    ) -> Result<Self, ProviderError> {
        let endpoint = Endpoint::parse(endpoint)?;
        Ok(Self {
            client: endpoint.client()?,
            key: http::api_key_header(api_key)?,
            endpoint,
            models,
        })
    }

    /// The Gemini models that the API key can use to generate text.
    ///
    /// Each model is described with the limits that Google reports: its
    /// context is its input and output limits together. Models that do not
    /// generate content, and other models than Gemini (such as Gemma, whose
    /// models have no structured output), are left out.
    pub async fn list_models(&self) -> Result<Vec<ModelDescriptor>, ProviderError> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            models: Vec<Listed>,
            #[serde(default, rename = "nextPageToken")]
            next: Option<String>,
        }
        let mut models = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let mut query = vec![("pageSize", "1000")];
            if let Some(token) = &token {
                query.push(("pageToken", token));
            }
            let mut response = self
                .client
                .get(self.url("/models", &query)?)
                .header(KEY_HEADER, self.key.clone())
                .timeout(LIST_TIMEOUT)
                .send()
                .await
                .map_err(|e| http::transport_error(&e, LIST_TIMEOUT))?;
            if !response.status().is_success() {
                return Err(status_error(response, None).await);
            }
            let page: Page = http::read_short(&mut response, MAX_LIST_BYTES)
                .await
                .and_then(|b| serde_json::from_slice(&b).ok())
                .ok_or_else(unexpected_response)?;
            models.extend(page.models.into_iter().filter_map(Listed::descriptor));
            token = page.next.filter(|t| !t.is_empty());
            if token.is_none() || models.len() >= MAX_MODELS {
                break;
            }
        }
        models.truncate(MAX_MODELS);
        Ok(models)
    }

    /// Checks that Gemini accepts the API key and offers a model, by
    /// retrieving the model's description (`GET /v1beta/models/<id>`), which
    /// generates nothing.
    pub async fn check_connection(&self, model: &str) -> Result<(), ProviderError> {
        if !valid_model_id(model) {
            return Err(ProviderError::UnknownModel {
                model: model.to_owned(),
            });
        }
        let mut response = self
            .client
            .get(self.endpoint.url(&format!("/models/{model}")))
            .header(KEY_HEADER, self.key.clone())
            .timeout(CONNECTION_TEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| http::transport_error(&e, CONNECTION_TEST_TIMEOUT))?;
        if !response.status().is_success() {
            return Err(status_error(response, Some(model)).await);
        }
        let body = http::read_short(&mut response, http::MAX_SHORT_BODY_BYTES).await;
        match body.and_then(|b| serde_json::from_slice::<Listed>(&b).ok()) {
            Some(found) if found.name.strip_prefix("models/") == Some(model) => Ok(()),
            _ => Err(unexpected_response()),
        }
    }

    /// The HTTP request for a chat request. Nothing is sent yet.
    fn request(&self, request: &ChatRequest) -> Result<RequestBuilder, ProviderError> {
        let model = text2create_ai::check(&self.models, request)?;
        if !valid_model_id(&model.id) {
            return Err(ProviderError::UnknownModel {
                model: model.id.clone(),
            });
        }
        let mut config = json!({ "maxOutputTokens": request.max_output_tokens });
        if let OutputFormat::Json(output) = &request.output {
            config["responseMimeType"] = json!("application/json");
            match model.structured_output {
                StructuredOutput::JsonSchema => {
                    config["responseJsonSchema"] = output.schema.clone();
                }
                // `check` refuses JSON requests to models without
                // structured output.
                StructuredOutput::JsonObject | StructuredOutput::None => {}
            }
        }
        let contents: Vec<Value> = request
            .messages
            .iter()
            .map(|message| {
                let role = match message.role {
                    Role::User => "user",
                    Role::Assistant => "model",
                };
                json!({ "role": role, "parts": [{ "text": message.content }] })
            })
            .collect();
        let mut body = json!({ "contents": contents, "generationConfig": config });
        if let Some(system) = &request.system {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
        let body = serde_json::to_vec(&body).map_err(|_| ProviderError::InvalidRequest {
            reason: "the request cannot be encoded".to_owned(),
        })?;
        Ok(self
            .client
            .post(self.url(
                &format!("/models/{}:streamGenerateContent", model.id),
                &[("alt", "sse")],
            )?)
            .header(KEY_HEADER, self.key.clone())
            .header(CONTENT_TYPE, "application/json")
            .header("accept", "text/event-stream")
            .body(body))
    }
}

impl Gemini {
    /// The URL of a path below the endpoint with a query, whose values are
    /// encoded.
    fn url(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, ProviderError> {
        let mut url = Url::parse(&self.endpoint.url(path)).map_err(|_| unexpected_response())?;
        url.query_pairs_mut().extend_pairs(query);
        Ok(url)
    }
}

impl Provider for Gemini {
    fn name(&self) -> &str {
        "Gemini"
    }

    fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }

    /// Nothing is sent until the stream is first polled. Dropping the stream
    /// drops the connection, which stops the response.
    fn start(&self, request: &ChatRequest) -> EventStream {
        let state = State::Start(Box::new(Pending {
            request: self.request(request),
            model: request.model.clone(),
        }));
        Box::pin(futures_util::stream::unfold(state, next))
    }
}

/// A model of the model list. Other fields are ignored.
#[derive(Deserialize)]
struct Listed {
    /// `models/<id>`.
    name: String,
    #[serde(default, rename = "inputTokenLimit")]
    input_tokens: u32,
    #[serde(default, rename = "outputTokenLimit")]
    output_tokens: u32,
    #[serde(default, rename = "supportedGenerationMethods")]
    methods: Vec<String>,
}

impl Listed {
    fn descriptor(self) -> Option<ModelDescriptor> {
        let id = self.name.strip_prefix("models/")?;
        let usable = valid_model_id(id)
            && id.starts_with("gemini-")
            && !NOT_TEXT_MODELS.iter().any(|part| id.contains(part))
            && self.methods.iter().any(|m| m == "generateContent")
            && self.input_tokens > 0
            && self.output_tokens > 0;
        usable.then(|| ModelDescriptor {
            id: id.to_owned(),
            context_tokens: self.input_tokens.saturating_add(self.output_tokens),
            max_output_tokens: self.output_tokens,
            structured_output: StructuredOutput::JsonSchema,
            tool_calling: true,
            streaming: true,
        })
    }
}

/// Model identifiers that can be put into a URL path as they are:
/// lowercase letters, digits, `.`, `_`, and `-`.
fn valid_model_id(id: &str) -> bool {
    (1..=MAX_MODEL_ID_CHARS).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// Where a streamed response is.
enum State {
    /// Not sent yet.
    Start(Box<Pending>),
    /// Reading events.
    Reading(Box<Reading>),
    /// Finished or failed: the stream ends.
    Done,
}

struct Pending {
    /// The request, or why it cannot be sent.
    request: Result<RequestBuilder, ProviderError>,
    model: String,
}

struct Reading {
    response: Response,
    reader: SseReader,
    events: VecDeque<Vec<u8>>,
    received: usize,
    /// The finish reason, once an event has given one. The response ends
    /// when the server ends the stream.
    finish: Option<FinishReason>,
    /// The latest token counts.
    usage: Option<Usage>,
}

/// What an event means for the stream.
enum Step {
    Ignore,
    Text(String),
    Failed(ProviderError),
}

type Item = Result<StreamEvent, ProviderError>;

async fn next(state: State) -> Option<(Item, State)> {
    let mut reading = match state {
        State::Done => return None,
        State::Start(pending) => match pending.request {
            Err(error) => return Some((Err(error), State::Done)),
            Ok(request) => match open(request, &pending.model).await {
                Ok(reading) => reading,
                Err(error) => return Some((Err(error), State::Done)),
            },
        },
        State::Reading(reading) => reading,
    };
    loop {
        while let Some(data) = reading.events.pop_front() {
            match reading.step(&data) {
                Step::Ignore => {}
                Step::Text(text) => {
                    return Some((Ok(StreamEvent::TextDelta(text)), State::Reading(reading)));
                }
                Step::Failed(error) => return Some((Err(error), State::Done)),
            }
        }
        match reading.response.chunk().await {
            Ok(None) => {
                // Without a finish reason the response ended too early;
                // `run` reports it.
                let reason = reading.finish?;
                let usage = reading.usage;
                return Some((Ok(StreamEvent::Finished { reason, usage }), State::Done));
            }
            Ok(Some(bytes)) => {
                reading.received += bytes.len();
                if reading.received > MAX_STREAM_BYTES {
                    return Some((Err(too_large()), State::Done));
                }
                if reading.reader.feed(&bytes, &mut reading.events).is_err() {
                    return Some((Err(too_large()), State::Done));
                }
            }
            Err(error) => {
                // Only the connection's own time limit applies here; `run`
                // applies the limits of the request.
                return Some((
                    Err(http::transport_error(&error, http::CONNECT_TIMEOUT)),
                    State::Done,
                ));
            }
        }
    }
}

/// Sends the request and checks that a stream of events comes back.
async fn open(request: RequestBuilder, model: &str) -> Result<Box<Reading>, ProviderError> {
    let response = request
        .send()
        .await
        .map_err(|e| http::transport_error(&e, http::CONNECT_TIMEOUT))?;
    if !response.status().is_success() {
        return Err(status_error(response, Some(model)).await);
    }
    let is_stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim_start().starts_with("text/event-stream"));
    if !is_stream {
        return Err(unexpected_response());
    }
    Ok(Box::new(Reading {
        response,
        reader: SseReader::new(MAX_EVENT_BYTES),
        events: VecDeque::new(),
        received: 0,
        finish: None,
        usage: None,
    }))
}

/// The fields of a streamed response that the adapter uses. Other fields
/// are ignored, so new fields do not break it.
#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(default, rename = "promptFeedback")]
    prompt_feedback: Option<PromptFeedback>,
    #[serde(default, rename = "usageMetadata")]
    usage: Option<UsageBody>,
    /// An error inside the stream.
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Candidate {
    #[serde(default)]
    content: Option<Content>,
    #[serde(default, rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    #[serde(default)]
    text: Option<String>,
    /// Whether the part is a summary of the model's thinking, which is not
    /// output.
    #[serde(default)]
    thought: bool,
}

#[derive(Deserialize)]
struct PromptFeedback {
    #[serde(default, rename = "blockReason")]
    block_reason: Option<String>,
}

#[derive(Deserialize)]
struct UsageBody {
    #[serde(default, rename = "promptTokenCount")]
    prompt: u64,
    #[serde(default, rename = "candidatesTokenCount")]
    candidates: u64,
    #[serde(default, rename = "thoughtsTokenCount")]
    thoughts: u64,
}

/// Finish reasons of answers that Google's filters stopped.
const REFUSED_REASONS: &[&str] = &[
    "SAFETY",
    "RECITATION",
    "BLOCKLIST",
    "PROHIBITED_CONTENT",
    "SPII",
    "IMAGE_SAFETY",
    "IMAGE_PROHIBITED_CONTENT",
    "IMAGE_RECITATION",
];

impl Reading {
    fn step(&mut self, data: &[u8]) -> Step {
        let Ok(chunk) = serde_json::from_slice::<Chunk>(data) else {
            return Step::Failed(unexpected_response());
        };
        if let Some(error) = chunk.error {
            return Step::Failed(stream_error(&error));
        }
        if let Some(usage) = chunk.usage {
            // Thinking tokens count toward the output limit.
            self.usage = Some(Usage {
                input_tokens: u32::try_from(usage.prompt).unwrap_or(u32::MAX),
                output_tokens: u32::try_from(usage.candidates.saturating_add(usage.thoughts))
                    .unwrap_or(u32::MAX),
            });
        }
        if chunk.prompt_feedback.and_then(|f| f.block_reason).is_some() {
            // The prompt was blocked: there is no answer.
            self.finish = Some(FinishReason::Refused);
            return Step::Ignore;
        }
        let Some(candidate) = chunk.candidates.into_iter().next() else {
            return Step::Ignore;
        };
        if let Some(reason) = candidate.finish_reason.as_deref() {
            self.finish = Some(match reason {
                "STOP" => FinishReason::Completed,
                "MAX_TOKENS" => FinishReason::OutputLimit,
                r if REFUSED_REASONS.contains(&r) => FinishReason::Refused,
                _ => {
                    return Step::Failed(ProviderError::InvalidOutput {
                        reason: "the model did not finish its answer".to_owned(),
                    });
                }
            });
        }
        let text: String = candidate
            .content
            .into_iter()
            .flat_map(|c| c.parts)
            .filter(|p| !p.thought)
            .filter_map(|p| p.text)
            .collect();
        if text.is_empty() {
            Step::Ignore
        } else {
            Step::Text(text)
        }
    }
}

/// The parts of a Google API error that are used: its status, such as
/// `INVALID_ARGUMENT`, or a code in words, the reasons of its details, such
/// as `API_KEY_INVALID`, and a retry delay. The message is never read.
struct ErrorInfo {
    code: Option<String>,
    reasons: Vec<String>,
    retry_after: Option<Duration>,
}

impl ErrorInfo {
    fn read(error: &Value) -> Self {
        let text = |value: &Value| value.as_str().map(str::to_ascii_lowercase);
        let code = error
            .get("status")
            .and_then(text)
            .or_else(|| error.get("code").and_then(text));
        let details = error
            .get("details")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let reasons = details
            .iter()
            .filter_map(|d| d.get("reason").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        // A `google.rpc.RetryInfo` detail, such as `"retryDelay": "35s"`.
        let retry_after = details
            .iter()
            .filter_map(|d| d.get("retryDelay").and_then(Value::as_str))
            .find_map(|d| d.strip_suffix('s')?.parse::<f64>().ok())
            .filter(|s| s.is_finite() && (0.0..=3600.0).contains(s))
            .map(Duration::from_secs_f64);
        Self {
            code,
            reasons,
            retry_after,
        }
    }

    fn is(&self, names: &[&str]) -> bool {
        self.code.as_deref().is_some_and(|c| names.contains(&c))
    }

    fn has_reason(&self, reason: &str) -> bool {
        self.reasons.iter().any(|r| r == reason)
    }
}

/// Codes of exhausted quotas. Waiting does not help with these, so no delay
/// is reported.
const QUOTA_CODES: &[&str] = &["quota_exceeded", "payment_required"];

/// The error of a response that failed while it was streamed.
fn stream_error(error: &Value) -> ProviderError {
    let info = ErrorInfo::read(error);
    if info.is(&[
        "resource_exhausted",
        "rate_limit_exceeded",
        "too_many_requests",
    ]) {
        ProviderError::RateLimited {
            retry_after: info.retry_after,
        }
    } else if info.is(QUOTA_CODES) {
        ProviderError::RateLimited { retry_after: None }
    } else {
        ProviderError::Unavailable {
            reason: with_code(
                "Gemini could not complete the response",
                info.code.as_deref(),
            ),
        }
    }
}

/// The error of a response with an error status. Only the status, the
/// retry headers, and the error's codes are read.
async fn status_error(mut response: Response, model: Option<&str>) -> ProviderError {
    let status = response.status();
    let retry_after = http::retry_after(response.headers());
    let info = http::read_short(&mut response, http::MAX_SHORT_BODY_BYTES)
        .await
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|body| body.get("error").map(ErrorInfo::read))
        .unwrap_or(ErrorInfo {
            code: None,
            reasons: Vec::new(),
            retry_after: None,
        });
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication,
        // Gemini answers an invalid key with `400 INVALID_ARGUMENT` and the
        // reason `API_KEY_INVALID`.
        _ if info.has_reason("API_KEY_INVALID")
            || info.is(&["unauthenticated", "authentication"]) =>
        {
            ProviderError::Authentication
        }
        StatusCode::TOO_MANY_REQUESTS | StatusCode::PAYMENT_REQUIRED if info.is(QUOTA_CODES) => {
            ProviderError::RateLimited { retry_after: None }
        }
        StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimited {
            retry_after: retry_after.or(info.retry_after),
        },
        StatusCode::NOT_FOUND => match model {
            Some(model) => ProviderError::UnknownModel {
                model: model.to_owned(),
            },
            None => unexpected_response(),
        },
        _ if info.is(&["failed_precondition"]) => ProviderError::InvalidRequest {
            reason: "the Gemini API is not available for this API key or region \
                     (failed_precondition)"
                .to_owned(),
        },
        _ if status.is_client_error() => ProviderError::InvalidRequest {
            reason: with_code("Gemini rejected it", info.code.as_deref()),
        },
        _ if status.is_server_error() => ProviderError::Unavailable {
            reason: format!(
                "Gemini had a server error or is overloaded (HTTP {})",
                status.as_u16()
            ),
        },
        _ => unexpected_response(),
    }
}

fn with_code(text: &str, code: Option<&str>) -> String {
    match http::safe_code(code) {
        Some(code) => format!("{text} ({code})"),
        None => text.to_owned(),
    }
}

fn unexpected_response() -> ProviderError {
    ProviderError::Unavailable {
        reason: "Gemini sent a response that cannot be read".to_owned(),
    }
}

fn too_large() -> ProviderError {
    ProviderError::InvalidOutput {
        reason: "the response is larger than allowed".to_owned(),
    }
}
