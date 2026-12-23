//! The OpenAI adapter (#18, ADR-0022).
//!
//! Requests go to the Responses API (`POST /v1/responses`) with
//! `stream: true`, and its server-sent events are read as they arrive:
//! `response.output_text.delta` carries the text, and the response ends with
//! `response.completed`, `response.incomplete`, `response.failed`, or an
//! `error` event. Responses are not stored by OpenAI (`store: false`).
//!
//! Error messages are written here. Messages from OpenAI are never passed
//! on, because they can repeat part of the API key or of the request; only
//! short error codes such as `invalid_json_schema` are.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use text2create_ai::{
    ChatRequest, EventStream, FinishReason, ModelDescriptor, OutputFormat, Provider, ProviderError,
    Role, StreamEvent, StructuredOutput, Usage,
};

use crate::http::{self, Endpoint};
use crate::sse::SseReader;

/// The API of OpenAI.
pub const ENDPOINT: &str = "https://api.openai.com/v1";

/// The time limit of a connection test.
pub const CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The most bytes of one event. `response.completed` repeats the whole
/// output, which is at most 128,000 tokens.
const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

/// The most bytes of one streamed response, events and their framing
/// included. [`text2create_ai::run`] limits the text separately.
const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// The models of the adapter.
///
/// These are the current models that OpenAI's model overview recommends.
/// Their limits and capabilities are taken from their model pages
/// (`https://developers.openai.com/api/docs/models/<id>`), read on
/// 2026-12-17: a context window of 1,050,000 tokens (at most 922,000 of them
/// input), at most 128,000 output tokens, and support for Structured
/// Outputs, streaming, function calling, and the Responses API. They are
/// reasoning models: their output limit also covers reasoning tokens.
pub fn models() -> Vec<ModelDescriptor> {
    [
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6.1-terra",
        "gpt-6-luna",
    ]
    .into_iter()
    .map(|id| ModelDescriptor {
        id: id.to_owned(),
        context_tokens: 1_050_000,
        max_output_tokens: 128_000,
        structured_output: StructuredOutput::JsonSchema,
        tool_calling: true,
        streaming: true,
    })
    .collect()
}

/// An adapter for OpenAI with one API key.
///
/// It holds the key in a sensitive `Authorization` header for as long as it
/// exists, so the application creates one for each use, from the key in the
/// Keychain, instead of keeping it.
pub struct OpenAi {
    client: Client,
    endpoint: Endpoint,
    authorization: HeaderValue,
    models: Vec<ModelDescriptor>,
}

impl fmt::Debug for OpenAi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAi")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

impl OpenAi {
    /// An adapter for the OpenAI API.
    pub fn new(api_key: &[u8]) -> Result<Self, ProviderError> {
        Self::with_endpoint(ENDPOINT, api_key)
    }

    /// An adapter for another endpoint of the same API: an HTTPS URL, or a
    /// plain HTTP URL on this computer, as used by tests.
    pub fn with_endpoint(endpoint: &str, api_key: &[u8]) -> Result<Self, ProviderError> {
        let endpoint = Endpoint::parse(endpoint)?;
        Ok(Self {
            client: endpoint.client()?,
            authorization: http::bearer(api_key)?,
            endpoint,
            models: models(),
        })
    }

    /// Checks that OpenAI accepts the API key and offers a model, by
    /// retrieving the model's description (`GET /v1/models/<id>`), which
    /// generates nothing.
    pub async fn check_connection(&self, model: &str) -> Result<(), ProviderError> {
        let model = self.models.iter().find(|m| m.id == model).ok_or_else(|| {
            ProviderError::UnknownModel {
                model: model.to_owned(),
            }
        })?;
        let mut response = self
            .client
            .get(self.endpoint.url(&format!("/models/{}", model.id)))
            .header(AUTHORIZATION, self.authorization.clone())
            .timeout(CONNECTION_TEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| http::transport_error(&e, CONNECTION_TEST_TIMEOUT))?;
        if !response.status().is_success() {
            return Err(status_error(response, &model.id).await);
        }
        #[derive(Deserialize)]
        struct Model {
            id: String,
        }
        let body = http::read_short(&mut response, http::MAX_SHORT_BODY_BYTES).await;
        match body.and_then(|b| serde_json::from_slice::<Model>(&b).ok()) {
            Some(found) if found.id == model.id => Ok(()),
            _ => Err(unexpected_response()),
        }
    }

    /// The HTTP request for a chat request. Nothing is sent yet.
    fn request(&self, request: &ChatRequest) -> Result<RequestBuilder, ProviderError> {
        let model = text2create_ai::check(&self.models, request)?;
        let format = match &request.output {
            OutputFormat::Text => json!({ "type": "text" }),
            OutputFormat::Json(output) => {
                if !valid_format_name(&output.name) {
                    return Err(ProviderError::InvalidRequest {
                        reason: "the output name must be 1 to 64 letters, digits, `_`, or `-`"
                            .to_owned(),
                    });
                }
                match model.structured_output {
                    StructuredOutput::JsonSchema => json!({
                        "type": "json_schema",
                        "name": output.name,
                        "schema": output.schema,
                        "strict": output.require_schema,
                    }),
                    // `check` refuses JSON requests to models without
                    // structured output.
                    StructuredOutput::JsonObject | StructuredOutput::None => {
                        json!({ "type": "json_object" })
                    }
                }
            }
        };
        let input: Vec<Value> = request
            .messages
            .iter()
            .map(|message| {
                let role = match message.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                json!({ "role": role, "content": message.content })
            })
            .collect();
        let mut body = json!({
            "model": model.id,
            "input": input,
            "max_output_tokens": request.max_output_tokens,
            "stream": true,
            "store": false,
            "text": { "format": format },
        });
        if let Some(system) = &request.system {
            body["instructions"] = Value::String(system.clone());
        }
        let body = serde_json::to_vec(&body).map_err(|_| ProviderError::InvalidRequest {
            reason: "the request cannot be encoded".to_owned(),
        })?;
        Ok(self
            .client
            .post(self.endpoint.url("/responses"))
            .header(AUTHORIZATION, self.authorization.clone())
            .header(CONTENT_TYPE, "application/json")
            .header("accept", "text/event-stream")
            .body(body))
    }
}

impl Provider for OpenAi {
    fn name(&self) -> &str {
        "OpenAI"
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

/// Names of structured output: `a-z`, `A-Z`, `0-9`, `_`, and `-`, at most 64.
fn valid_format_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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
    refused: bool,
}

/// What an event means for the stream.
enum Step {
    Ignore,
    Text(String),
    Finished(FinishReason, Option<Usage>),
    Failed(ProviderError),
    /// `[DONE]`: the stream ends here.
    End,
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
                Step::Finished(reason, usage) => {
                    return Some((Ok(StreamEvent::Finished { reason, usage }), State::Done));
                }
                Step::Failed(error) => return Some((Err(error), State::Done)),
                Step::End => return None,
            }
        }
        match reading.response.chunk().await {
            // The response ended without its last event; `run` reports it.
            Ok(None) => return None,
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
        return Err(status_error(response, model).await);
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
        refused: false,
    }))
}

/// The fields of streaming events that the adapter uses. Other fields are
/// ignored, so new fields do not break it.
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    response: Option<ResponseBody>,
    /// The code of an `error` event.
    #[serde(default)]
    code: Option<String>,
}

#[derive(Deserialize)]
struct ResponseBody {
    #[serde(default)]
    usage: Option<UsageBody>,
    #[serde(default)]
    incomplete_details: Option<Incomplete>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Deserialize)]
struct UsageBody {
    input_tokens: u64,
    output_tokens: u64,
}

#[derive(Deserialize)]
struct Incomplete {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    code: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

impl Reading {
    fn step(&mut self, data: &[u8]) -> Step {
        if data == b"[DONE]" {
            return Step::End;
        }
        let Ok(event) = serde_json::from_slice::<Event>(data) else {
            return Step::Failed(unexpected_response());
        };
        match event.kind.as_str() {
            "response.output_text.delta" => match event.delta {
                Some(text) if !text.is_empty() => Step::Text(text),
                Some(_) => Step::Ignore,
                None => Step::Failed(unexpected_response()),
            },
            // The text of a refusal is not output; the response is refused
            // when it completes.
            "response.refusal.delta" | "response.refusal.done" => {
                self.refused = true;
                Step::Ignore
            }
            "response.completed" => {
                let usage = event.response.and_then(|r| r.usage).map(|u| Usage {
                    input_tokens: u32::try_from(u.input_tokens).unwrap_or(u32::MAX),
                    output_tokens: u32::try_from(u.output_tokens).unwrap_or(u32::MAX),
                });
                let reason = if self.refused {
                    FinishReason::Refused
                } else {
                    FinishReason::Completed
                };
                Step::Finished(reason, usage)
            }
            "response.incomplete" => {
                let reason = event
                    .response
                    .and_then(|r| r.incomplete_details)
                    .and_then(|d| d.reason);
                match reason.as_deref() {
                    Some("max_output_tokens") => Step::Finished(FinishReason::OutputLimit, None),
                    Some("content_filter") => Step::Finished(FinishReason::Refused, None),
                    _ => Step::Failed(ProviderError::InvalidOutput {
                        reason: "the model did not finish its answer".to_owned(),
                    }),
                }
            }
            "response.failed" => {
                let error = event.response.and_then(|r| r.error);
                let code = error.as_ref().and_then(|e| e.code.as_deref());
                Step::Failed(stream_error(code))
            }
            "error" => Step::Failed(stream_error(event.code.as_deref())),
            _ => Step::Ignore,
        }
    }
}

/// Codes of requests that OpenAI declined for its usage policies.
const REFUSAL_CODES: &[&str] = &[
    "invalid_prompt",
    "bio_policy",
    "misalignment_policy_violation",
];

/// Codes of exhausted quotas, credits, and spending limits. Waiting does not
/// help with these, so no delay is reported.
const QUOTA_CODES: &[&str] = &[
    "insufficient_quota",
    "credit_balance_exhausted",
    "organization_spend_limit_exceeded",
    "project_spend_limit_exceeded",
    "api_key_spend_limit_exceeded",
    "organization_usage_limit_exceeded",
];

/// The error of a response that failed while it was streamed.
fn stream_error(code: Option<&str>) -> ProviderError {
    match code {
        Some(c) if REFUSAL_CODES.contains(&c) => ProviderError::Refused,
        Some("rate_limit_exceeded") => ProviderError::RateLimited { retry_after: None },
        Some(c) if QUOTA_CODES.contains(&c) => ProviderError::RateLimited { retry_after: None },
        Some("model_not_found") => ProviderError::InvalidRequest {
            reason: "the model is not available to this API key".to_owned(),
        },
        code => ProviderError::Unavailable {
            reason: with_code("OpenAI could not complete the response", code),
        },
    }
}

/// The error of a response with an error status. Only the status, the
/// retry headers, and the error code and type are read.
async fn status_error(mut response: Response, model: &str) -> ProviderError {
    #[derive(Deserialize)]
    struct Body {
        error: ErrorBody,
    }
    let status = response.status();
    let retry_after = http::retry_after(response.headers());
    let error = http::read_short(&mut response, http::MAX_SHORT_BODY_BYTES)
        .await
        .and_then(|b| serde_json::from_slice::<Body>(&b).ok())
        .map(|b| b.error);
    let code = error.as_ref().and_then(|e| e.code.as_deref());
    let kind = error.as_ref().and_then(|e| e.kind.as_deref());
    let is = |names: &[&str]| {
        [code, kind]
            .into_iter()
            .flatten()
            .any(|c| names.contains(&c))
    };
    match status {
        _ if is(REFUSAL_CODES) => ProviderError::Refused,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication,
        StatusCode::TOO_MANY_REQUESTS if is(QUOTA_CODES) => {
            ProviderError::RateLimited { retry_after: None }
        }
        StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimited { retry_after },
        _ if status == StatusCode::NOT_FOUND || is(&["model_not_found"]) => {
            ProviderError::UnknownModel {
                model: model.to_owned(),
            }
        }
        _ if status.is_client_error() => ProviderError::InvalidRequest {
            reason: with_code("OpenAI rejected it", code),
        },
        _ if status.is_server_error() => ProviderError::Unavailable {
            reason: format!("OpenAI had a server error (HTTP {})", status.as_u16()),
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
        reason: "OpenAI sent a response that cannot be read".to_owned(),
    }
}

fn too_large() -> ProviderError {
    ProviderError::InvalidOutput {
        reason: "the response is larger than allowed".to_owned(),
    }
}
