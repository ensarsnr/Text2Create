//! AI requests from the frontend (ADR-0023).
//!
//! The frontend sends a provider-neutral request with `run_ai_request`: the
//! instructions, the conversation, the output form, and an output limit. The
//! core uses the model chosen in the AI settings, validates the request,
//! reads the provider's key from the Keychain only to create its adapter,
//! and streams the text back on a channel. The result, or an error with a
//! stable kind, is the command's return value. `cancel_ai_request` stops a
//! running request.
//!
//! Neither the key nor the provider's own messages reach the frontend. The
//! output is returned as data: nothing in it is executed, and it changes no
//! project; features that use it go through the Project IR's validation and
//! the user's approval like any other change.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use text2create_ai::service::{AiError, AiRequest, AiResponse, ErrorKind};
use text2create_ai::{Cancellation, FinishReason, JsonOutput, Limits, Message, OutputFormat, Role};

use crate::ai_settings::{AiSettingsState, PrepareError};

/// The most requests that can run at the same time.
pub const MAX_RUNNING: usize = 4;

/// The most characters of a request identifier.
const MAX_ID_CHARS: usize = 64;

/// A request from the frontend. It names no provider or model: the model
/// chosen in the AI settings answers it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiRequestInput {
    pub system: Option<String>,
    pub messages: Vec<MessageInput>,
    pub output: OutputInput,
    /// `None` for the default limit.
    pub max_output_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageInput {
    pub role: RoleInput,
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleInput {
    User,
    Assistant,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputInput {
    /// A struct variant, so that unknown fields are refused here too.
    Text {},
    Json {
        name: String,
        schema: serde_json::Value,
        require_schema: bool,
    },
}

impl From<AiRequestInput> for AiRequest {
    fn from(input: AiRequestInput) -> Self {
        AiRequest {
            system: input.system,
            messages: input
                .messages
                .into_iter()
                .map(|m| Message {
                    role: match m.role {
                        RoleInput::User => Role::User,
                        RoleInput::Assistant => Role::Assistant,
                    },
                    content: m.content,
                })
                .collect(),
            output: match input.output {
                OutputInput::Text {} => OutputFormat::Text,
                OutputInput::Json {
                    name,
                    schema,
                    require_schema,
                } => OutputFormat::Json(JsonOutput {
                    name,
                    schema,
                    require_schema,
                }),
            },
            max_output_tokens: input.max_output_tokens,
        }
    }
}

/// An event of a running request, sent on its channel.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AiEvent {
    /// The request was accepted and is sent to this provider and model.
    Started { provider: String, model: String },
    /// The next piece of the output text.
    Text { delta: String },
}

/// The result of a request.
#[derive(Debug, PartialEq, Serialize)]
pub struct AiResult {
    pub provider: String,
    pub model: String,
    pub text: String,
    /// The parsed output of a structured request. It is untrusted input.
    pub json: Option<serde_json::Value>,
    /// `completed`, `output_limit`, or `refused`.
    pub finish: &'static str,
    pub usage: Option<UsageView>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct UsageView {
    pub input_tokens: u32,
    pub output_tokens: u32,
}

impl From<AiResponse> for AiResult {
    fn from(response: AiResponse) -> Self {
        Self {
            provider: response.provider.to_owned(),
            model: response.model,
            text: response.text,
            json: response.json,
            finish: match response.finish {
                FinishReason::Completed => "completed",
                FinishReason::OutputLimit => "output_limit",
                FinishReason::Refused => "refused",
            },
            usage: response.usage.map(|u| UsageView {
                input_tokens: u.input_tokens,
                output_tokens: u.output_tokens,
            }),
        }
    }
}

/// Why a request failed, for the frontend.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AiFailure {
    /// A stable kind: the kinds of [`ErrorKind`], `key_store` when the
    /// Keychain cannot be read, and `busy` when the request cannot be
    /// started now.
    pub kind: &'static str,
    /// A message for the user.
    pub message: String,
    /// Whether sending the same request again later may succeed.
    pub retryable: bool,
    /// How long the provider asked to wait, if it said so.
    pub retry_after_seconds: Option<u64>,
}

impl AiFailure {
    pub(crate) fn new(kind: &'static str, message: String) -> Self {
        Self {
            kind,
            message,
            retryable: false,
            retry_after_seconds: None,
        }
    }

    fn busy(message: &str) -> Self {
        Self {
            retryable: true,
            ..Self::new("busy", message.to_owned())
        }
    }
}

impl From<AiError> for AiFailure {
    fn from(error: AiError) -> Self {
        let message = match error.kind() {
            ErrorKind::Cancelled => "The AI request was cancelled.".to_owned(),
            _ => format!("The AI request failed: {error}."),
        };
        Self {
            kind: error.kind().as_str(),
            message,
            retryable: error.is_retryable(),
            retry_after_seconds: error.retry_after().map(|d| d.as_secs().max(1)),
        }
    }
}

impl From<PrepareError> for AiFailure {
    fn from(error: PrepareError) -> Self {
        match error {
            PrepareError::NoModelChosen => Self::new(
                ErrorKind::NotConfigured.as_str(),
                "No AI model is chosen. Choose one in the AI settings.".to_owned(),
            ),
            PrepareError::KeyStore(failure) => Self::new(
                "key_store",
                format!("The API key could not be read from the Keychain ({failure})."),
            ),
            PrepareError::Ai(error) => error.into(),
        }
    }
}

/// The cancellations of the running requests, by identifier.
#[derive(Default)]
pub struct RunningRequests(Mutex<HashMap<String, Cancellation>>);

impl RunningRequests {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Cancellation>> {
        // The map stays consistent when a holder panics: every change is a
        // single insert or removal.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Registers a request; removed again when the guard is dropped.
    fn start(&self, id: &str) -> Result<Running<'_>, AiFailure> {
        let mut running = self.lock();
        if running.contains_key(id) {
            return Err(AiFailure::busy(
                "A request with this identifier is already running.",
            ));
        }
        if running.len() >= MAX_RUNNING {
            return Err(AiFailure::busy(
                "Too many AI requests are running. Wait for one to finish.",
            ));
        }
        let cancel = Cancellation::new();
        running.insert(id.to_owned(), cancel.clone());
        Ok(Running {
            requests: self,
            id: id.to_owned(),
            cancel,
        })
    }

    /// Cancels a running request. Returns whether one was found.
    pub fn cancel(&self, id: &str) -> bool {
        match self.lock().get(id) {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.lock().len()
    }
}

struct Running<'a> {
    requests: &'a RunningRequests,
    id: String,
    cancel: Cancellation,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.requests.lock().remove(&self.id);
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_CHARS
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Runs a request with the chosen model. `send` passes an event to the
/// frontend and returns whether it could; when it cannot, the frontend is
/// gone and the request is cancelled.
pub async fn execute(
    settings: &AiSettingsState,
    running: &RunningRequests,
    id: &str,
    input: AiRequestInput,
    limits: Limits,
    send: impl FnMut(AiEvent) -> bool,
) -> Result<AiResult, AiFailure> {
    run_request(settings, running, id, input.into(), limits, send)
        .await
        .map(AiResult::from)
}

/// Runs a request of the core with the chosen model, like [`execute`], and
/// returns the service's response. Used by the AI features.
pub async fn run_request(
    settings: &AiSettingsState,
    running: &RunningRequests,
    id: &str,
    request: AiRequest,
    limits: Limits,
    mut send: impl FnMut(AiEvent) -> bool,
) -> Result<AiResponse, AiFailure> {
    if !valid_id(id) {
        return Err(AiFailure::new(
            ErrorKind::InvalidRequest.as_str(),
            format!(
                "The request identifier must have 1 to {MAX_ID_CHARS} letters, digits, or `-`."
            ),
        ));
    }
    let guard = running.start(id)?;
    let connected = {
        let settings = settings.lock().map_err(|_| {
            AiFailure::new("unavailable", "The settings are unavailable.".to_owned())
        })?;
        settings.prepare_request(request)?
    };
    let cancel = guard.cancel.clone();
    if !send(AiEvent::Started {
        provider: connected.provider().to_owned(),
        model: connected.model().to_owned(),
    }) {
        cancel.cancel();
    }
    let response = connected
        .run(limits, &cancel, |delta| {
            if !send(AiEvent::Text {
                delta: delta.to_owned(),
            }) {
                cancel.cancel();
            }
        })
        .await?;
    drop(guard);
    Ok(response)
}

/// Runs an AI request with the model chosen in the settings and streams its
/// text on `events`. Returns the complete result, or an [`AiFailure`].
#[tauri::command]
pub async fn run_ai_request(
    settings: tauri::State<'_, AiSettingsState>,
    running: tauri::State<'_, RunningRequests>,
    id: String,
    request: AiRequestInput,
    events: Channel<AiEvent>,
) -> Result<AiResult, AiFailure> {
    execute(
        &settings,
        &running,
        &id,
        request,
        Limits::default(),
        |event| events.send(event).is_ok(),
    )
    .await
}

/// Cancels a running AI request. Returns whether one was running.
#[tauri::command]
pub fn cancel_ai_request(running: tauri::State<'_, RunningRequests>, id: String) -> bool {
    running.cancel(&id)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Duration;

    use text2create_ai::fake::{FakeProvider, Step};
    use text2create_ai::service::{KeyRequirement, ProviderRegistration, Registry};
    use text2create_ai::{ProviderError, StreamEvent};

    use super::*;
    use crate::ai_settings::AiSettingsService;
    use crate::ai_settings::tests::TempDir;
    use crate::secrets::memory::MemoryStore;
    use crate::secrets::{ApiKey, SecretStore};

    const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";

    const LIMITS: Limits = Limits {
        total: Duration::from_secs(30),
        idle: Duration::from_secs(10),
    };

    struct Setup {
        settings: AiSettingsState,
        running: RunningRequests,
        store: MemoryStore,
        fake: Arc<FakeProvider>,
        /// The keys the connector received.
        keys: Arc<StdMutex<Vec<Vec<u8>>>>,
        _dir: TempDir,
    }

    /// A service with one fake provider, `cloud`, whose model is chosen.
    /// The key is stored if `with_key`.
    fn setup(name: &str, with_key: bool) -> Setup {
        let dir = TempDir::new(&format!("requests-{name}"));
        let fake = Arc::new(FakeProvider::new(vec![FakeProvider::model("cloud-model")]));
        let keys = Arc::new(StdMutex::new(Vec::new()));
        let mut registry = Registry::new();
        let (connected, received) = (Arc::clone(&fake), Arc::clone(&keys));
        registry
            .register(ProviderRegistration::new(
                "cloud",
                "Cloud",
                vec![FakeProvider::model("cloud-model")],
                KeyRequirement::ApiKey,
                move |key| {
                    received.lock().unwrap().push(key.unwrap().to_vec());
                    Ok(Box::new(Arc::clone(&connected)))
                },
            ))
            .unwrap();
        let store = MemoryStore::default();
        let service = AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), registry);
        service.select_model("cloud", "cloud-model").unwrap();
        if with_key {
            let key = ApiKey::parse(KEY.to_owned()).unwrap();
            service.save_key("cloud", key).unwrap();
        }
        Setup {
            settings: Mutex::new(service),
            running: RunningRequests::default(),
            store,
            fake,
            keys,
            _dir: dir,
        }
    }

    /// The request as the frontend sends it.
    fn input(value: serde_json::Value) -> AiRequestInput {
        serde_json::from_value(value).unwrap()
    }

    fn text_input() -> AiRequestInput {
        input(serde_json::json!({
            "system": "You help to describe projects.",
            "messages": [
                { "role": "user", "content": "A fan controller" },
                { "role": "assistant", "content": "For which room?" },
                { "role": "user", "content": "A greenhouse" }
            ],
            "output": { "type": "text" },
            "max_output_tokens": null
        }))
    }

    impl Setup {
        /// Runs a request and returns the result with the events sent.
        fn run(
            &self,
            id: &str,
            input: AiRequestInput,
        ) -> (Result<AiResult, AiFailure>, Vec<AiEvent>) {
            let mut events = Vec::new();
            let result = tauri::async_runtime::block_on(execute(
                &self.settings,
                &self.running,
                id,
                input,
                LIMITS,
                |event| {
                    events.push(event);
                    true
                },
            ));
            (result, events)
        }
    }

    fn text(delta: &str) -> AiEvent {
        AiEvent::Text {
            delta: delta.to_owned(),
        }
    }

    fn started() -> AiEvent {
        AiEvent::Started {
            provider: "cloud".to_owned(),
            model: "cloud-model".to_owned(),
        }
    }

    #[test]
    fn a_request_is_streamed_with_the_chosen_model_and_the_stored_key() {
        let setup = setup("stream", true);
        setup.fake.push_text(["Hel", "lo"]);
        let (result, events) = setup.run("request-1", text_input());
        assert_eq!(
            result.unwrap(),
            AiResult {
                provider: "cloud".to_owned(),
                model: "cloud-model".to_owned(),
                text: "Hello".to_owned(),
                json: None,
                finish: "completed",
                usage: Some(UsageView {
                    input_tokens: 10,
                    output_tokens: 2
                }),
            }
        );
        assert_eq!(events, [started(), text("Hel"), text("lo")]);
        assert_eq!(*setup.keys.lock().unwrap(), [KEY.as_bytes().to_vec()]);

        let sent = &setup.fake.requests()[0];
        assert_eq!(sent.model, "cloud-model");
        assert_eq!(
            sent.system.as_deref(),
            Some("You help to describe projects.")
        );
        assert_eq!(
            sent.messages,
            [
                Message::user("A fan controller"),
                Message::assistant("For which room?"),
                Message::user("A greenhouse")
            ]
        );
        assert_eq!(setup.running.count(), 0);
        assert_eq!(setup.fake.open_responses(), 0);
    }

    #[test]
    fn structured_output_is_returned_as_json() {
        let setup = setup("json", true);
        setup.fake.push_text(["{\"title\": \"Fan\"}"]);
        let request = input(serde_json::json!({
            "system": null,
            "messages": [{ "role": "user", "content": "Summarize" }],
            "output": {
                "type": "json",
                "name": "summary",
                "schema": { "type": "object" },
                "require_schema": true
            },
            "max_output_tokens": 500
        }));
        let (result, _) = setup.run("json", request);
        let result = result.unwrap();
        assert_eq!(result.json, Some(serde_json::json!({ "title": "Fan" })));
        assert_eq!(setup.fake.requests()[0].max_output_tokens, 500);

        setup.fake.push_text(["not json"]);
        let request = input(serde_json::json!({
            "system": null,
            "messages": [{ "role": "user", "content": "Summarize" }],
            "output": { "type": "json", "name": "summary", "schema": {}, "require_schema": false },
            "max_output_tokens": null
        }));
        let (result, _) = setup.run("json", request);
        assert_eq!(result.unwrap_err().kind, "invalid_output");
    }

    #[test]
    fn requests_without_a_chosen_model_or_key_fail_before_anything_is_sent() {
        let setup = setup("unconfigured", false);
        let (result, events) = setup.run("no-key", text_input());
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "not_configured");
        assert_eq!(
            failure.message,
            "The AI request failed: no API key is stored for Cloud."
        );
        assert!(events.is_empty());

        // Without a chosen model, as after removing its provider.
        let dir = TempDir::new("requests-no-model");
        let service = AiSettingsService::new(
            Box::new(MemoryStore::default()),
            dir.0.clone(),
            Registry::new(),
        );
        let settings = Mutex::new(service);
        let failure = tauri::async_runtime::block_on(execute(
            &settings,
            &setup.running,
            "no-model",
            text_input(),
            LIMITS,
            |_| true,
        ))
        .unwrap_err();
        assert_eq!(failure.kind, "not_configured");
        assert_eq!(
            failure.message,
            "No AI model is chosen. Choose one in the AI settings."
        );

        assert!(setup.keys.lock().unwrap().is_empty());
        assert!(setup.fake.requests().is_empty());
        assert_eq!(setup.running.count(), 0);
    }

    #[test]
    fn invalid_requests_are_refused_before_the_keychain_is_read() {
        let setup = setup("invalid", true);
        // Every Keychain operation fails, so a request that reaches it fails
        // with `key_store`.
        setup.store.0.lock().unwrap().fail = Some(-25308);
        let invalid = [
            serde_json::json!({ "system": null, "messages": [], "output": { "type": "text" }, "max_output_tokens": null }),
            serde_json::json!({ "system": null, "messages": [{ "role": "assistant", "content": "Hi" }], "output": { "type": "text" }, "max_output_tokens": null }),
            serde_json::json!({ "system": null, "messages": [{ "role": "user", "content": "Hi" }], "output": { "type": "text" }, "max_output_tokens": 0 }),
            serde_json::json!({ "system": null, "messages": [{ "role": "user", "content": "Hi" }], "output": { "type": "json", "name": "a b", "schema": {}, "require_schema": true }, "max_output_tokens": null }),
        ];
        for request in invalid {
            let (result, events) = setup.run("invalid", input(request));
            assert_eq!(result.unwrap_err().kind, "invalid_request");
            assert!(events.is_empty());
        }
        let (result, _) = setup.run("valid", text_input());
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "key_store");
        assert_eq!(
            failure.message,
            "The API key could not be read from the Keychain (Keychain error -25308)."
        );
        assert!(setup.keys.lock().unwrap().is_empty());
        assert!(setup.fake.requests().is_empty());

        // Malformed input is refused when it is read.
        for value in [
            serde_json::json!({ "messages": [], "output": { "type": "text" }, "max_output_tokens": null, "system": null, "provider": "other" }),
            serde_json::json!({ "system": null, "messages": [{ "role": "system", "content": "Hi" }], "output": { "type": "text" }, "max_output_tokens": null }),
            serde_json::json!({ "system": null, "messages": [], "output": { "type": "tools" }, "max_output_tokens": null }),
            serde_json::json!({ "system": null, "messages": [], "output": { "type": "text", "name": "x" }, "max_output_tokens": null }),
        ] {
            assert!(
                serde_json::from_value::<AiRequestInput>(value.clone()).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn identifiers_must_be_valid_and_unique_and_few_requests_run_at_once() {
        let setup = setup("ids", true);
        for id in ["", "a b", "../x", &"a".repeat(MAX_ID_CHARS + 1), "ä"] {
            let (result, _) = setup.run(id, text_input());
            assert_eq!(result.unwrap_err().kind, "invalid_request", "{id:?}");
        }

        let guards: Vec<_> = (0..MAX_RUNNING)
            .map(|i| setup.running.start(&format!("running-{i}")).unwrap())
            .collect();
        let (result, _) = setup.run("running-0", text_input());
        let failure = result.unwrap_err();
        assert_eq!((failure.kind, failure.retryable), ("busy", true));
        assert!(
            failure.message.contains("already running"),
            "{}",
            failure.message
        );
        let (result, _) = setup.run("another", text_input());
        assert!(result.unwrap_err().message.contains("Too many"));
        drop(guards);
        assert_eq!(setup.running.count(), 0);
        assert!(setup.fake.requests().is_empty());
    }

    /// Runs a request that hangs on another thread and returns once it has
    /// started. Text events are refused unless `accept_text`, as by a
    /// frontend that is gone.
    fn start_hanging(
        setup: &Arc<Setup>,
        id: &'static str,
        accept_text: bool,
    ) -> std::thread::JoinHandle<(Result<AiResult, AiFailure>, Vec<AiEvent>)> {
        setup.fake.push([
            Step::Event(StreamEvent::TextDelta("first".to_owned())),
            Step::Hang,
        ]);
        let runner = Arc::clone(setup);
        let handle = std::thread::spawn(move || {
            let mut events = Vec::new();
            let result = tauri::async_runtime::block_on(execute(
                &runner.settings,
                &runner.running,
                id,
                text_input(),
                LIMITS,
                |event| {
                    let accept = accept_text || matches!(event, AiEvent::Started { .. });
                    events.push(event);
                    accept
                },
            ));
            (result, events)
        });
        let waited = std::time::Instant::now();
        while setup.fake.requests().is_empty() {
            assert!(waited.elapsed() < Duration::from_secs(5), "not started");
            std::thread::sleep(Duration::from_millis(5));
        }
        handle
    }

    #[test]
    fn a_running_request_can_be_cancelled() {
        let setup = Arc::new(setup("cancel", true));
        let handle = start_hanging(&setup, "to-cancel", true);
        assert!(!setup.running.cancel("other"));
        assert!(setup.running.cancel("to-cancel"));
        let (result, events) = handle.join().unwrap();
        let failure = result.unwrap_err();
        assert_eq!(
            failure,
            AiFailure {
                kind: "cancelled",
                message: "The AI request was cancelled.".to_owned(),
                retryable: false,
                retry_after_seconds: None,
            }
        );
        assert_eq!(events, [started(), text("first")]);
        assert_eq!(setup.fake.open_responses(), 0);
        assert_eq!(setup.running.count(), 0);
        assert!(!setup.running.cancel("to-cancel"));
    }

    #[test]
    fn a_request_whose_frontend_is_gone_is_cancelled() {
        let setup = Arc::new(setup("gone", true));
        let handle = start_hanging(&setup, "gone", false);
        let (result, events) = handle.join().unwrap();
        assert_eq!(result.unwrap_err().kind, "cancelled");
        assert_eq!(events, [started(), text("first")]);
        assert_eq!(setup.fake.open_responses(), 0);
        assert_eq!(setup.running.count(), 0);

        // A request whose frontend is gone before it starts is not sent.
        let failure = tauri::async_runtime::block_on(execute(
            &setup.settings,
            &setup.running,
            "gone-early",
            text_input(),
            LIMITS,
            |_| false,
        ))
        .unwrap_err();
        assert_eq!(failure.kind, "cancelled");
        assert_eq!(setup.fake.requests().len(), 1);
    }

    #[test]
    fn time_limits_and_provider_errors_are_reported_safely() {
        let setup = setup("errors", true);
        setup.fake.push([Step::Hang]);
        let limits = Limits {
            total: Duration::from_secs(5),
            idle: Duration::from_millis(50),
        };
        let failure = tauri::async_runtime::block_on(execute(
            &setup.settings,
            &setup.running,
            "slow",
            text_input(),
            limits,
            |_| true,
        ))
        .unwrap_err();
        assert_eq!((failure.kind, failure.retryable), ("timed_out", true));
        assert_eq!(setup.fake.open_responses(), 0);

        setup.fake.push([Step::Fail(ProviderError::RateLimited {
            retry_after: Some(Duration::from_millis(1_500)),
        })]);
        let (result, _) = setup.run("limited", text_input());
        assert_eq!(
            result.unwrap_err(),
            AiFailure {
                kind: "rate_limited",
                message: "The AI request failed: the provider limits requests at the moment; \
                          try again in 1 seconds."
                    .to_owned(),
                retryable: true,
                retry_after_seconds: Some(1),
            }
        );
        setup.fake.push([Step::Fail(ProviderError::Authentication)]);
        let (result, _) = setup.run("rejected", text_input());
        assert_eq!(result.unwrap_err().kind, "authentication");
        // Each request was sent once; none was retried.
        assert_eq!(setup.fake.requests().len(), 3);
    }

    /// The key reaches the adapter and nothing else: no event, result, or
    /// failure, and no file. The application has no logging yet.
    #[test]
    fn the_key_appears_in_no_event_result_or_failure() {
        let setup = setup("leaks", true);
        let mut outputs = Vec::new();
        let mut record = |(result, events): (Result<AiResult, AiFailure>, Vec<AiEvent>)| {
            outputs.push(serde_json::to_string(&events).unwrap());
            outputs.push(match result {
                Ok(result) => serde_json::to_string(&result).unwrap(),
                Err(failure) => serde_json::to_string(&failure).unwrap(),
            });
        };
        setup.fake.push_text(["fine"]);
        record(setup.run("ok", text_input()));
        setup.fake.push([Step::Fail(ProviderError::Authentication)]);
        record(setup.run("rejected", text_input()));
        record(setup.run(KEY, text_input()));
        setup.store.0.lock().unwrap().fail = Some(-25293);
        record(setup.run("keychain", text_input()));
        setup.store.0.lock().unwrap().fail = None;
        setup.store.delete("cloud").unwrap();
        record(setup.run("missing", text_input()));

        // The identifier that looks like a key is valid, so that request
        // reached the adapter too; identifiers are not repeated.
        assert_eq!(setup.keys.lock().unwrap().len(), 3);
        assert_eq!(outputs.len(), 10);
        for output in &outputs {
            assert!(!output.contains("KNOWN-KEY"), "{output}");
        }
        for entry in std::fs::read_dir(&setup._dir.0).unwrap() {
            let content = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&content).contains("KNOWN-KEY"));
        }
    }
}
