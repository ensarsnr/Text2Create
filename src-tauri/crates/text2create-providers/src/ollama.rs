//! The Ollama adapter for local models (#19, ADR-0026).
//!
//! Ollama is a model server that the user installs and runs on this
//! computer. The adapter only connects to it on this computer, over plain
//! HTTP, and needs no key. Its models are the ones the user has installed,
//! so they are listed when the application asks ([`Ollama::list_models`]):
//! `GET /api/tags` names them, and `POST /api/show` describes each.
//!
//! Requests go to `POST /api/chat` with `stream: true`. The answer arrives
//! as newline-delimited JSON: each line carries a piece of the text in
//! `message.content`, and the last one has `done: true` with the reason the
//! model stopped and the tokens it used. A JSON schema in `format` makes
//! Ollama constrain the output to the schema; the output is still validated
//! like any other model output, because local models often answer with
//! less care than cloud models.
//!
//! Ollama's own error messages are never passed on, like those of other
//! providers: the adapter writes its own.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use text2create_ai::{
    ChatRequest, EventStream, FinishReason, ModelDescriptor, OutputFormat, Provider, ProviderError,
    Role, StreamEvent, StructuredOutput, Usage,
};

use crate::http::{self, Endpoint};

/// Ollama's address when it runs with its default settings. `127.0.0.1` is
/// used instead of `localhost`, which may resolve to the IPv6 address that
/// Ollama does not listen on.
pub const ENDPOINT: &str = "http://127.0.0.1:11434";

/// Checks an address for Ollama and returns it without a trailing slash.
/// Plain HTTP is accepted on this computer and in the user's Tailscale
/// network, whose traffic Tailscale encrypts: an address in `100.64.0.0/10`
/// or `fd7a:115c:a1e0::/48`, or a name under `.ts.net` that resolves only to
/// such addresses (ADR-0026). Any other address must use HTTPS.
pub fn check_endpoint(endpoint: &str) -> Result<String, ProviderError> {
    Ok(Endpoint::parse_allowing(endpoint.trim(), true)?
        .base()
        .to_owned())
}

/// The time limit of one request for the list of models, a model's
/// description, or a connection test. Ollama answers these from disk.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// The largest context of a model, in tokens, that requests use. Ollama
/// reserves memory for the whole context when it loads a model, so the
/// context is limited to what a Mac with 16 GB of memory can usually hold
/// for a small model, even when the model allows more.
pub const MAX_CONTEXT_TOKENS: u32 = 16_384;

/// The context of a model whose description does not state its context.
const DEFAULT_CONTEXT_TOKENS: u32 = 4_096;

/// The most output tokens of a response: half the context, so that the
/// prompt has the other half, and at most this.
const MAX_OUTPUT_TOKENS: u32 = 8_192;

/// The most models that are described.
const MAX_MODELS: usize = 200;

/// The most bytes of the list of models.
const MAX_LIST_BYTES: usize = 1024 * 1024;

/// The most bytes of a model's description, which includes its license and
/// prompt template.
const MAX_SHOW_BYTES: usize = 4 * 1024 * 1024;

/// The most bytes of one line of a streamed response.
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// The most bytes of one streamed response. [`text2create_ai::run`] limits
/// the text separately.
const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

/// An adapter for an Ollama server on this computer.
pub struct Ollama {
    client: Client,
    endpoint: Endpoint,
    models: Vec<ModelDescriptor>,
}

impl fmt::Debug for Ollama {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ollama")
            .field("endpoint", &self.endpoint)
            .field("models", &self.models.len())
            .finish_non_exhaustive()
    }
}

impl Ollama {
    /// An adapter for Ollama at its default address, for these models,
    /// which come from [`Ollama::list_models`].
    pub fn new(models: Vec<ModelDescriptor>) -> Result<Self, ProviderError> {
        Self::with_endpoint(ENDPOINT, models)
    }

    /// An adapter for Ollama at another address ([`check_endpoint`]).
    pub fn with_endpoint(
        endpoint: &str,
        models: Vec<ModelDescriptor>,
    ) -> Result<Self, ProviderError> {
        let endpoint = Endpoint::parse_allowing(endpoint, true)?;
        Ok(Self {
            client: endpoint.client()?,
            endpoint,
            models,
        })
    }

    /// The models that are installed in Ollama and can answer chat
    /// requests, with their limits and capabilities.
    ///
    /// Models that only compute embeddings are left out. A model whose
    /// description cannot be read is left out as well, so that one broken
    /// model does not hide the others; a failure to reach Ollama fails the
    /// whole list.
    pub async fn list_models(&self) -> Result<Vec<ModelDescriptor>, ProviderError> {
        #[derive(Deserialize)]
        struct Tags {
            models: Vec<Tag>,
        }
        #[derive(Deserialize)]
        struct Tag {
            name: String,
        }
        let mut response = self
            .get_json(self.client.get(self.endpoint.url("/api/tags")), None)
            .await?;
        let tags: Tags = http::read_short(&mut response, MAX_LIST_BYTES)
            .await
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| unexpected_response(&self.endpoint))?;
        let mut models = Vec::new();
        for tag in tags.models.into_iter().take(MAX_MODELS) {
            if let Some(model) = self.describe(&tag.name).await? {
                models.push(model);
            }
        }
        Ok(models)
    }

    /// Checks that Ollama is running and has the model installed, by
    /// reading its description, which loads and generates nothing.
    pub async fn check_connection(&self, model: &str) -> Result<(), ProviderError> {
        match self.describe(model).await? {
            Some(_) => Ok(()),
            None => Err(ProviderError::UnknownModel {
                model: model.to_owned(),
            }),
        }
    }

    /// The descriptor of an installed model, or `None` if it is not
    /// installed, cannot answer chat requests, or its description cannot
    /// be read.
    async fn describe(&self, model: &str) -> Result<Option<ModelDescriptor>, ProviderError> {
        #[derive(Deserialize)]
        struct Show {
            #[serde(default)]
            capabilities: Option<Vec<String>>,
            #[serde(default)]
            model_info: Option<Map<String, Value>>,
        }
        let request = self
            .client
            .post(self.endpoint.url("/api/show"))
            .header(CONTENT_TYPE, "application/json")
            .body(json!({ "model": model }).to_string());
        let mut response = match self.get_json(request, Some(model)).await {
            Ok(response) => response,
            Err(ProviderError::UnknownModel { .. } | ProviderError::InvalidRequest { .. }) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let Some(show) = http::read_short(&mut response, MAX_SHOW_BYTES)
            .await
            .and_then(|b| serde_json::from_slice::<Show>(&b).ok())
        else {
            return Ok(None);
        };
        // Older versions of Ollama do not report capabilities. Their models
        // are taken to be chat models, so an embedding model is listed there
        // and fails when it is used.
        let capabilities = show
            .capabilities
            .unwrap_or_else(|| vec!["completion".to_owned()]);
        if !capabilities.iter().any(|c| c == "completion") {
            return Ok(None);
        }
        let context = show
            .model_info
            .as_ref()
            .and_then(context_length)
            .unwrap_or(DEFAULT_CONTEXT_TOKENS)
            .min(MAX_CONTEXT_TOKENS);
        Ok(Some(ModelDescriptor {
            id: model.to_owned(),
            context_tokens: context,
            max_output_tokens: (context / 2).clamp(1, MAX_OUTPUT_TOKENS),
            structured_output: StructuredOutput::JsonSchema,
            tool_calling: capabilities.iter().any(|c| c == "tools"),
            streaming: true,
        }))
    }

    /// Sends a short request and returns its successful response.
    async fn get_json(
        &self,
        request: RequestBuilder,
        model: Option<&str>,
    ) -> Result<Response, ProviderError> {
        let response = request
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .map_err(|e| self.transport_error(&e, LIST_TIMEOUT))?;
        if response.status().is_success() {
            Ok(response)
        } else {
            Err(status_error(&self.endpoint, response.status(), model))
        }
    }

    /// The HTTP request for a chat request. Nothing is sent yet.
    fn request(&self, request: &ChatRequest) -> Result<RequestBuilder, ProviderError> {
        let model = text2create_ai::check(&self.models, request)?;
        let mut messages = Vec::with_capacity(request.messages.len() + 1);
        if let Some(system) = &request.system {
            messages.push(json!({ "role": "system", "content": system }));
        }
        messages.extend(request.messages.iter().map(|message| {
            let role = match message.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({ "role": role, "content": message.content })
        }));
        let mut body = json!({
            "model": model.id,
            "messages": messages,
            "stream": true,
            "options": {
                "num_predict": request.max_output_tokens,
                // Without it, Ollama uses its own default context and drops
                // the start of longer prompts without saying so.
                "num_ctx": model.context_tokens,
            },
        });
        if let OutputFormat::Json(output) = &request.output {
            body["format"] = output.schema.clone();
        }
        let body = serde_json::to_vec(&body).map_err(|_| ProviderError::InvalidRequest {
            reason: "the request cannot be encoded".to_owned(),
        })?;
        Ok(self
            .client
            .post(self.endpoint.url("/api/chat"))
            .header(CONTENT_TYPE, "application/json")
            .body(body))
    }

    /// The error of a request that failed without a response.
    fn transport_error(&self, error: &reqwest::Error, timeout: Duration) -> ProviderError {
        transport_error(&self.endpoint, error, timeout)
    }
}

impl Provider for Ollama {
    fn name(&self) -> &str {
        "Ollama"
    }

    fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }

    /// Nothing is sent until the stream is first polled. Dropping the stream
    /// drops the connection, which makes Ollama stop the response.
    fn start(&self, request: &ChatRequest) -> EventStream {
        let state = State::Start(Box::new(Pending {
            request: self.request(request),
            model: request.model.clone(),
            endpoint: self.endpoint.clone(),
        }));
        Box::pin(futures_util::stream::unfold(state, next))
    }
}

/// The context length in a model's description: the value of
/// `<architecture>.context_length`, as in `llama.context_length`.
fn context_length(info: &Map<String, Value>) -> Option<u32> {
    let architecture = info.get("general.architecture")?.as_str()?;
    let length = info
        .get(&format!("{architecture}.context_length"))?
        .as_u64()?;
    u32::try_from(length).ok().filter(|l| *l > 0)
}

/// The error of a response with an error status. Ollama's message is not
/// read. `model` is the model of a chat request, whose `404` means that the
/// model is not installed.
fn status_error(endpoint: &Endpoint, status: StatusCode, model: Option<&str>) -> ProviderError {
    match status {
        StatusCode::NOT_FOUND => match model {
            Some(model) => ProviderError::UnknownModel {
                model: model.to_owned(),
            },
            None => unexpected_response(endpoint),
        },
        _ if status.is_client_error() => ProviderError::InvalidRequest {
            reason: format!("Ollama rejected it (HTTP {})", status.as_u16()),
        },
        _ if status.is_server_error() => ProviderError::Unavailable {
            reason: format!(
                "Ollama could not run the model (HTTP {}); the model may need more memory than \
                 is free",
                status.as_u16()
            ),
        },
        _ => unexpected_response(endpoint),
    }
}

/// The error of a request that failed without a response, or whose
/// response broke off. A refused connection means that Ollama is not
/// running.
fn transport_error(
    endpoint: &Endpoint,
    error: &reqwest::Error,
    timeout: Duration,
) -> ProviderError {
    if error.is_connect() {
        not_running(endpoint)
    } else {
        http::transport_error(error, timeout)
    }
}

/// The address answers, but not like Ollama.
fn unexpected_response(endpoint: &Endpoint) -> ProviderError {
    ProviderError::Unavailable {
        reason: format!(
            "the server at {} does not answer like Ollama",
            endpoint.base()
        ),
    }
}

fn not_running(endpoint: &Endpoint) -> ProviderError {
    let reason = if endpoint.is_local() {
        format!(
            "Ollama is not running at {}; start the Ollama app or run `ollama serve`, then try \
             again",
            endpoint.base()
        )
    } else {
        format!(
            "Ollama could not be reached at {}; check that the computer is on and connected to \
             Tailscale, and that Ollama listens on the network (`OLLAMA_HOST=0.0.0.0`), then try \
             again",
            endpoint.base()
        )
    };
    ProviderError::Unavailable { reason }
}

/// Where a streamed response is.
enum State {
    /// Not sent yet.
    Start(Box<Pending>),
    /// Reading lines.
    Reading(Box<Reading>),
    /// Finished or failed: the stream ends.
    Done,
}

struct Pending {
    /// The request, or why it cannot be sent.
    request: Result<RequestBuilder, ProviderError>,
    model: String,
    endpoint: Endpoint,
}

struct Reading {
    response: Response,
    /// Bytes of a line that has not ended yet.
    partial: Vec<u8>,
    /// Lines that have arrived and are not read yet.
    lines: VecDeque<Vec<u8>>,
    received: usize,
    endpoint: Endpoint,
    /// The end of the response, when its last line also carried text,
    /// which is passed on first.
    end: Option<Step>,
}

/// What a line means for the stream.
enum Step {
    Ignore,
    Text(String),
    Finished(FinishReason, Option<Usage>),
    Failed(ProviderError),
    /// Text, and then the end of the response.
    TextThen(String, Box<Step>),
}

type Item = Result<StreamEvent, ProviderError>;

async fn next(state: State) -> Option<(Item, State)> {
    let mut reading = match state {
        State::Done => return None,
        State::Start(pending) => match pending.request {
            Err(error) => return Some((Err(error), State::Done)),
            Ok(request) => match open(request, &pending.model, pending.endpoint).await {
                Ok(reading) => reading,
                Err(error) => return Some((Err(error), State::Done)),
            },
        },
        State::Reading(reading) => reading,
    };
    loop {
        while let Some(next) = reading.end.take().or_else(|| {
            let line = reading.lines.pop_front()?;
            Some(step(&line))
        }) {
            match next {
                Step::Ignore => {}
                Step::Text(text) => {
                    return Some((Ok(StreamEvent::TextDelta(text)), State::Reading(reading)));
                }
                Step::TextThen(text, end) => {
                    reading.end = Some(*end);
                    return Some((Ok(StreamEvent::TextDelta(text)), State::Reading(reading)));
                }
                Step::Finished(reason, usage) => {
                    return Some((Ok(StreamEvent::Finished { reason, usage }), State::Done));
                }
                Step::Failed(error) => return Some((Err(error), State::Done)),
            }
        }
        match reading.response.chunk().await {
            Ok(None) => {
                // A last line without a line break.
                if reading.partial.iter().any(|b| !b.is_ascii_whitespace()) {
                    let line = std::mem::take(&mut reading.partial);
                    reading.lines.push_back(line);
                    continue;
                }
                // The response ended without its last line; `run` reports it.
                return None;
            }
            Ok(Some(bytes)) => {
                reading.received += bytes.len();
                if reading.received > MAX_STREAM_BYTES || reading.feed(&bytes).is_err() {
                    return Some((Err(too_large()), State::Done));
                }
            }
            Err(error) => {
                // Only the connection's own time limit applies here; `run`
                // applies the limits of the request.
                let error = transport_error(&reading.endpoint, &error, http::CONNECT_TIMEOUT);
                return Some((Err(error), State::Done));
            }
        }
    }
}

/// Sends the request and checks that a stream of lines comes back.
async fn open(
    request: RequestBuilder,
    model: &str,
    endpoint: Endpoint,
) -> Result<Box<Reading>, ProviderError> {
    let response = request
        .send()
        .await
        .map_err(|e| transport_error(&endpoint, &e, http::CONNECT_TIMEOUT))?;
    let status = response.status();
    if !status.is_success() {
        return Err(status_error(&endpoint, status, Some(model)));
    }
    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let v = v.trim_start();
            v.starts_with("application/x-ndjson") || v.starts_with("application/json")
        });
    if !is_json {
        return Err(unexpected_response(&endpoint));
    }
    Ok(Box::new(Reading {
        response,
        partial: Vec::new(),
        lines: VecDeque::new(),
        received: 0,
        endpoint,
        end: None,
    }))
}

impl Reading {
    /// Splits the bytes into complete lines. Fails if a line is longer
    /// than allowed.
    fn feed(&mut self, bytes: &[u8]) -> Result<(), ()> {
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.partial);
                if line.iter().any(|b| !b.is_ascii_whitespace()) {
                    self.lines.push_back(line);
                }
            } else {
                if self.partial.len() == MAX_LINE_BYTES {
                    return Err(());
                }
                self.partial.push(byte);
            }
        }
        Ok(())
    }
}

/// The fields of a streamed line that the adapter uses. Other fields, such
/// as `thinking`, are ignored, so new fields do not break it.
#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    message: Option<LineMessage>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    done_reason: Option<String>,
    #[serde(default)]
    prompt_eval_count: Option<u64>,
    #[serde(default)]
    eval_count: Option<u64>,
    /// Ollama's message when the response failed. It is not passed on.
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct LineMessage {
    #[serde(default)]
    content: Option<String>,
}

fn step(line: &[u8]) -> Step {
    let Ok(line) = serde_json::from_slice::<Line>(line) else {
        return Step::Failed(ProviderError::Unavailable {
            reason: "Ollama sent a response that cannot be read".to_owned(),
        });
    };
    if line.error.is_some() {
        return Step::Failed(ProviderError::Unavailable {
            reason: "Ollama stopped the response with an error".to_owned(),
        });
    }
    if !line.done {
        return match line.message.and_then(|m| m.content) {
            Some(text) if !text.is_empty() => Step::Text(text),
            _ => Step::Ignore,
        };
    }
    let text = line
        .message
        .and_then(|m| m.content)
        .filter(|t| !t.is_empty());
    let usage = line.eval_count.map(|output| Usage {
        input_tokens: u32::try_from(line.prompt_eval_count.unwrap_or(0)).unwrap_or(u32::MAX),
        output_tokens: u32::try_from(output).unwrap_or(u32::MAX),
    });
    let end = match line.done_reason.as_deref() {
        None | Some("stop") => Step::Finished(FinishReason::Completed, usage),
        Some("length") => Step::Finished(FinishReason::OutputLimit, usage),
        Some(_) => Step::Failed(ProviderError::InvalidOutput {
            reason: "the model did not finish its answer".to_owned(),
        }),
    };
    // The last line may also carry text, which comes first.
    match text {
        Some(text) => Step::TextThen(text, Box::new(end)),
        None => end,
    }
}

fn too_large() -> ProviderError {
    ProviderError::InvalidOutput {
        reason: "the response is larger than allowed".to_owned(),
    }
}
