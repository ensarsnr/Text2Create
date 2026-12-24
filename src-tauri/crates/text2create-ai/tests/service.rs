//! Tests of the application service with scripted fake providers: a cloud
//! provider that needs a key and a local provider that needs none. Time is
//! paused, so time limits are reached deterministically.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use text2create_ai::fake::{FakeProvider, Step};
use text2create_ai::service::{
    AiError, AiRequest, AiResponse, DEFAULT_OUTPUT_TOKENS, DuplicateProvider, ErrorKind,
    KeyRequirement, MAX_MESSAGES, MAX_MODELS, MAX_REQUEST_BYTES, ProviderRegistration, Registry,
};
use text2create_ai::{
    Cancellation, Capability, FinishReason, JsonOutput, Limits, Message, ModelDescriptor,
    OutputFormat, ProviderError, StreamEvent, StructuredOutput, Usage,
};

const KEY: &[u8] = b"sk-test-KNOWN-KEY-4f9c2a7e1b";

const LIMITS: Limits = Limits {
    total: Duration::from_secs(60),
    idle: Duration::from_secs(10),
};

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(future)
}

fn model(id: &str, structured_output: StructuredOutput, max_output_tokens: u32) -> ModelDescriptor {
    ModelDescriptor {
        id: id.to_owned(),
        context_tokens: 32_000,
        max_output_tokens,
        structured_output,
        tool_calling: false,
        streaming: true,
    }
}

/// The key each connection received, in order: `(provider, key)`.
type Connections = Arc<Mutex<Vec<(&'static str, Option<Vec<u8>>)>>>;

/// Two registered providers, their fakes, and what their connectors
/// received.
struct Setup {
    registry: Registry,
    cloud: Arc<FakeProvider>,
    local: Arc<FakeProvider>,
    connections: Connections,
}

fn setup() -> Setup {
    let cloud_models = vec![
        model("cloud-schema", StructuredOutput::JsonSchema, 8_000),
        model("cloud-plain", StructuredOutput::None, 2_000),
    ];
    let local_models = vec![model("local-json", StructuredOutput::JsonObject, 8_000)];
    let cloud = Arc::new(FakeProvider::new(cloud_models.clone()));
    let local = Arc::new(FakeProvider::new(local_models.clone()));
    let connections: Connections = Arc::default();

    let mut registry = Registry::new();
    for (id, name, models, key, fake) in [
        (
            "cloud",
            "Cloud",
            cloud_models,
            KeyRequirement::ApiKey,
            &cloud,
        ),
        ("local", "Local", local_models, KeyRequirement::None, &local),
    ] {
        let fake = Arc::clone(fake);
        let connections = Arc::clone(&connections);
        let registration = ProviderRegistration::new(id, name, models, key, move |key| {
            connections
                .lock()
                .unwrap()
                .push((id, key.map(<[u8]>::to_vec)));
            Ok(Box::new(Arc::clone(&fake)))
        });
        registry.register(registration).unwrap();
    }
    Setup {
        registry,
        cloud,
        local,
        connections,
    }
}

impl Setup {
    fn connection_count(&self) -> usize {
        self.connections.lock().unwrap().len()
    }

    /// Prepares, connects, and runs a request, and returns the result with
    /// the pieces of text passed on.
    fn run(
        &self,
        provider: &str,
        model: &str,
        request: AiRequest,
        key: Option<&[u8]>,
        cancel: &Cancellation,
    ) -> (Result<AiResponse, AiError>, Vec<String>) {
        let mut pieces = Vec::new();
        let result = self
            .registry
            .prepare(provider, model, request)
            .and_then(|prepared| prepared.connect(key))
            .map(|connected| {
                block_on(connected.run(LIMITS, cancel, |t| pieces.push(t.to_owned())))
            });
        (result.and_then(|r| r), pieces)
    }
}

fn text_request() -> AiRequest {
    AiRequest {
        system: Some("You help to describe projects.".to_owned()),
        messages: vec![Message::user("A fan controller")],
        output: OutputFormat::Text,
        max_output_tokens: Some(1_000),
    }
}

fn json_request(require_schema: bool) -> AiRequest {
    AiRequest {
        output: OutputFormat::Json(JsonOutput {
            name: "summary".to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": { "title": { "type": "string" } },
                "required": ["title"],
                "additionalProperties": false
            }),
            require_schema,
        }),
        ..text_request()
    }
}

fn finished(reason: FinishReason) -> Step {
    Step::Event(StreamEvent::Finished {
        reason,
        usage: None,
    })
}

#[test]
fn providers_are_registered_once_and_listed_in_order() {
    let Setup { mut registry, .. } = setup();
    let ids: Vec<_> = registry.providers().iter().map(|p| p.id()).collect();
    assert_eq!(ids, ["cloud", "local"]);
    let cloud = registry.provider("cloud").unwrap();
    assert_eq!(cloud.name(), "Cloud");
    assert_eq!(cloud.key(), KeyRequirement::ApiKey);
    assert_eq!(cloud.models().len(), 2);
    assert!(cloud.model("cloud-plain").is_some());
    assert!(cloud.model("local-json").is_none());
    assert!(registry.provider("Cloud").is_none());

    let again =
        ProviderRegistration::new("cloud", "Other", Vec::new(), KeyRequirement::None, |_| {
            Err(ProviderError::Authentication)
        });
    assert_eq!(registry.register(again), Err(DuplicateProvider("cloud")));
    assert_eq!(registry.providers().len(), 2);
    assert_eq!(registry.provider("cloud").unwrap().name(), "Cloud");
}

#[test]
fn requests_are_routed_to_the_chosen_provider_with_its_key() {
    let setup = setup();
    setup.cloud.push_text(["from cloud"]);
    setup.local.push_text(["from local"]);
    let cancel = Cancellation::new();

    let (cloud, _) = setup.run("cloud", "cloud-plain", text_request(), Some(KEY), &cancel);
    let cloud = cloud.unwrap();
    assert_eq!(
        (cloud.provider, cloud.model.as_str(), cloud.text.as_str()),
        ("cloud", "cloud-plain", "from cloud")
    );
    // A provider without a key is not given one, even if the caller has one.
    let (local, _) = setup.run("local", "local-json", text_request(), Some(KEY), &cancel);
    let local = local.unwrap();
    assert_eq!(
        (local.provider, local.model.as_str(), local.text.as_str()),
        ("local", "local-json", "from local")
    );

    assert_eq!(
        *setup.connections.lock().unwrap(),
        [("cloud", Some(KEY.to_vec())), ("local", None)]
    );
    let models = |fake: &FakeProvider| -> Vec<String> {
        fake.requests().into_iter().map(|r| r.model).collect()
    };
    assert_eq!(models(&setup.cloud), ["cloud-plain"]);
    assert_eq!(models(&setup.local), ["local-json"]);
}

#[test]
fn text_is_streamed_and_the_request_is_normalized() {
    let setup = setup();
    setup.cloud.push_text(["Hel", "lo"]);
    let request = AiRequest {
        system: Some(" \n".to_owned()),
        max_output_tokens: None,
        ..text_request()
    };
    let (result, pieces) = setup.run(
        "cloud",
        "cloud-schema",
        request,
        Some(KEY),
        &Cancellation::new(),
    );
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(
        result.unwrap(),
        AiResponse {
            provider: "cloud",
            model: "cloud-schema".to_owned(),
            text: "Hello".to_owned(),
            json: None,
            finish: FinishReason::Completed,
            usage: Some(Usage {
                input_tokens: 10,
                output_tokens: 2
            }),
        }
    );
    let sent = &setup.cloud.requests()[0];
    // Blank instructions are left out, and the default output limit is used.
    assert_eq!(sent.system, None);
    assert_eq!(sent.max_output_tokens, DEFAULT_OUTPUT_TOKENS);
    assert_eq!(sent.messages, [Message::user("A fan controller")]);
    assert_eq!(setup.cloud.open_responses(), 0);

    // The default is lowered to the model's limit, and a set limit is kept.
    for (model, max, expected) in [
        ("cloud-plain", None, 2_000),
        ("cloud-schema", Some(7_000), 7_000),
    ] {
        let request = AiRequest {
            max_output_tokens: max,
            ..text_request()
        };
        let prepared = setup.registry.prepare("cloud", model, request).unwrap();
        assert_eq!(prepared.request().max_output_tokens, expected);
        assert_eq!((prepared.provider(), prepared.model()), ("cloud", model));
        assert!(prepared.needs_key());
    }
}

#[test]
fn text_that_was_cut_off_or_refused_is_returned_with_its_reason() {
    let setup = setup();
    for reason in [FinishReason::OutputLimit, FinishReason::Refused] {
        setup.cloud.push([
            Step::Event(StreamEvent::TextDelta("partial".to_owned())),
            finished(reason),
        ]);
        let (result, _) = setup.run(
            "cloud",
            "cloud-plain",
            text_request(),
            Some(KEY),
            &Cancellation::new(),
        );
        let response = result.unwrap();
        assert_eq!(
            (response.text.as_str(), response.finish),
            ("partial", reason)
        );
    }
}

#[test]
fn structured_output_is_parsed_and_unusable_output_is_rejected() {
    let setup = setup();
    let cancel = Cancellation::new();
    setup.cloud.push_text(["{\"title\":", " \"Fan\"}"]);
    let (result, _) = setup.run(
        "cloud",
        "cloud-schema",
        json_request(true),
        Some(KEY),
        &cancel,
    );
    let response = result.unwrap();
    assert_eq!(response.json, Some(serde_json::json!({ "title": "Fan" })));
    assert_eq!(response.text, "{\"title\": \"Fan\"}");

    // A model with valid JSON only is accepted when the schema is not
    // required.
    setup.local.push_text(["[1, 2]"]);
    let (result, _) = setup.run("local", "local-json", json_request(false), None, &cancel);
    assert_eq!(result.unwrap().json, Some(serde_json::json!([1, 2])));

    let unusable = [
        (
            vec![
                Step::Event(StreamEvent::TextDelta("{\"title\"".to_owned())),
                finished(FinishReason::Completed),
            ],
            ErrorKind::InvalidOutput,
        ),
        (
            vec![
                Step::Event(StreamEvent::TextDelta("{\"title\":".to_owned())),
                finished(FinishReason::OutputLimit),
            ],
            ErrorKind::InvalidOutput,
        ),
        (vec![finished(FinishReason::Refused)], ErrorKind::Refused),
    ];
    for (steps, kind) in unusable {
        setup.cloud.push(steps);
        let (result, _) = setup.run(
            "cloud",
            "cloud-schema",
            json_request(true),
            Some(KEY),
            &cancel,
        );
        assert_eq!(result.unwrap_err().kind(), kind);
    }
    assert_eq!(setup.cloud.open_responses(), 0);
}

#[test]
fn unsupported_capabilities_are_rejected_before_anything_is_sent() {
    let setup = setup();
    let cases = [
        (
            "cloud",
            "cloud-plain",
            json_request(false),
            Capability::JsonOutput,
        ),
        (
            "local",
            "local-json",
            json_request(true),
            Capability::JsonSchema,
        ),
    ];
    for (provider, model, request, capability) in cases {
        let error = setup
            .registry
            .prepare(provider, model, request)
            .unwrap_err();
        assert_eq!(
            error,
            AiError::Provider(ProviderError::Unsupported {
                model: model.to_owned(),
                capability
            })
        );
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert!(!error.is_retryable());
    }
    assert_eq!(setup.connection_count(), 0);
    assert!(setup.cloud.requests().is_empty());
    assert!(setup.local.requests().is_empty());
}

#[test]
fn invalid_requests_are_rejected_before_a_key_is_needed() {
    let setup = setup();
    let schema_request = |name: &str, schema: serde_json::Value| AiRequest {
        output: OutputFormat::Json(JsonOutput {
            name: name.to_owned(),
            schema,
            require_schema: true,
        }),
        ..text_request()
    };
    let schema = serde_json::json!({ "type": "object" });
    let cases: Vec<(&str, &str, AiRequest, ErrorKind)> = vec![
        (
            "other",
            "cloud-plain",
            text_request(),
            ErrorKind::NotConfigured,
        ),
        (
            "cloud",
            "local-json",
            text_request(),
            ErrorKind::UnknownModel,
        ),
        ("cloud", "", text_request(), ErrorKind::UnknownModel),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                messages: Vec::new(),
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                messages: vec![Message::user(" \n ")],
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                messages: vec![Message::user("Hi"), Message::assistant("Hello")],
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                messages: vec![Message::user("x"); MAX_MESSAGES + 1],
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                messages: vec![Message::user("x".repeat(MAX_REQUEST_BYTES + 1))],
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                system: Some("x".repeat(MAX_REQUEST_BYTES)),
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                max_output_tokens: Some(0),
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-plain",
            AiRequest {
                max_output_tokens: Some(2_001),
                ..text_request()
            },
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-schema",
            schema_request("", schema.clone()),
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-schema",
            schema_request("a summary", schema.clone()),
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-schema",
            schema_request(&"a".repeat(65), schema.clone()),
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-schema",
            schema_request("summary", serde_json::json!(["not", "an", "object"])),
            ErrorKind::InvalidRequest,
        ),
        (
            "cloud",
            "cloud-schema",
            schema_request(
                "summary",
                serde_json::json!({ "description": "x".repeat(MAX_REQUEST_BYTES) }),
            ),
            ErrorKind::InvalidRequest,
        ),
    ];
    for (provider, model, request, kind) in cases {
        let error = setup
            .registry
            .prepare(provider, model, request)
            .unwrap_err();
        assert_eq!(error.kind(), kind, "{provider} {model}: {error}");
        assert!(!error.is_retryable());
    }
    // The longest valid name and a request at the size limit pass.
    let longest = schema_request(&"a-_9".repeat(16), schema);
    assert!(
        setup
            .registry
            .prepare("cloud", "cloud-schema", longest)
            .is_ok()
    );
    let largest = AiRequest {
        system: None,
        messages: vec![Message::user("x".repeat(MAX_REQUEST_BYTES))],
        ..text_request()
    };
    assert!(
        setup
            .registry
            .prepare("cloud", "cloud-plain", largest)
            .is_ok()
    );

    // An unknown provider is not repeated in the error.
    let error = setup
        .registry
        .prepare("sk-unknown", "m", text_request())
        .unwrap_err();
    assert_eq!(error, AiError::UnknownProvider);
    assert!(!error.to_string().contains("sk-unknown"));

    assert_eq!(setup.connection_count(), 0);
    assert!(setup.cloud.requests().is_empty());
}

#[test]
fn a_provider_that_needs_a_key_is_not_connected_without_one() {
    let setup = setup();
    let prepared = setup
        .registry
        .prepare("cloud", "cloud-plain", text_request())
        .unwrap();
    let error = prepared.connect(None).unwrap_err();
    assert_eq!(error, AiError::MissingKey { provider: "Cloud" });
    assert_eq!(error.kind(), ErrorKind::NotConfigured);
    assert_eq!(error.to_string(), "no API key is stored for Cloud");
    assert_eq!(setup.connection_count(), 0);

    // A connector that refuses the key is reported like the provider would.
    let mut registry = Registry::new();
    registry
        .register(ProviderRegistration::new(
            "strict",
            "Strict",
            vec![model("m", StructuredOutput::None, 100)],
            KeyRequirement::ApiKey,
            |_| Err(ProviderError::Authentication),
        ))
        .unwrap();
    let prepared = registry
        .prepare(
            "strict",
            "m",
            AiRequest {
                max_output_tokens: None,
                ..text_request()
            },
        )
        .unwrap();
    assert!(!format!("{prepared:?}").contains("KNOWN-KEY"));
    let error = prepared.connect(Some(KEY)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Authentication);
}

#[test]
fn cancellation_stops_a_running_request_and_drops_its_response() {
    let setup = setup();
    setup.cloud.push([
        Step::Event(StreamEvent::TextDelta("first".to_owned())),
        Step::Hang,
    ]);
    let cancel = Cancellation::new();
    let connected = setup
        .registry
        .prepare("cloud", "cloud-plain", text_request())
        .unwrap()
        .connect(Some(KEY))
        .unwrap();
    let mut pieces = Vec::new();
    let result = block_on(async {
        let canceller = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            canceller.cancel();
        });
        connected
            .run(LIMITS, &cancel, |t| pieces.push(t.to_owned()))
            .await
    });
    let error = result.unwrap_err();
    assert_eq!(error, AiError::Provider(ProviderError::Cancelled));
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_eq!(pieces, ["first"]);
    assert_eq!(setup.cloud.open_responses(), 0);

    // A request that is cancelled before it runs is not started.
    let (result, _) = setup.run("cloud", "cloud-plain", text_request(), Some(KEY), &cancel);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(setup.cloud.requests().len(), 1);
}

#[test]
fn time_limits_stop_requests_that_take_too_long() {
    let setup = setup();
    setup.cloud.push([Step::Hang]);
    setup.cloud.push([
        Step::Event(StreamEvent::TextDelta("slow".to_owned())),
        Step::Wait(Duration::from_secs(9)),
        Step::Event(StreamEvent::TextDelta("er".to_owned())),
        Step::Wait(Duration::from_secs(9)),
        Step::Hang,
    ]);
    let cancel = Cancellation::new();
    let start = |setup: &Setup| {
        setup
            .registry
            .prepare("cloud", "cloud-plain", text_request())
            .unwrap()
            .connect(Some(KEY))
            .unwrap()
    };

    let connected = start(&setup);
    let error = block_on(connected.run(LIMITS, &cancel, |_| {})).unwrap_err();
    assert_eq!(
        error,
        AiError::Provider(ProviderError::TimedOut { after: LIMITS.idle })
    );
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert!(error.is_retryable());

    let connected = start(&setup);
    let limits = Limits {
        total: Duration::from_secs(15),
        idle: Duration::from_secs(10),
    };
    let error = block_on(connected.run(limits, &cancel, |_| {})).unwrap_err();
    assert_eq!(
        error,
        AiError::Provider(ProviderError::TimedOut {
            after: Duration::from_secs(15)
        })
    );
    assert_eq!(setup.cloud.open_responses(), 0);
}

#[test]
fn provider_errors_keep_their_kind_and_are_not_retried() {
    let setup = setup();
    let wait = Duration::from_secs(20);
    let cases = [
        (
            ProviderError::Authentication,
            ErrorKind::Authentication,
            false,
            None,
        ),
        (
            ProviderError::RateLimited {
                retry_after: Some(wait),
            },
            ErrorKind::RateLimited,
            true,
            Some(wait),
        ),
        (
            ProviderError::RateLimited { retry_after: None },
            ErrorKind::RateLimited,
            true,
            None,
        ),
        (
            ProviderError::Unavailable {
                reason: "it failed".to_owned(),
            },
            ErrorKind::Unavailable,
            true,
            None,
        ),
        (
            ProviderError::InvalidRequest {
                reason: "it was rejected".to_owned(),
            },
            ErrorKind::InvalidRequest,
            false,
            None,
        ),
        (
            ProviderError::InvalidOutput {
                reason: "it is broken".to_owned(),
            },
            ErrorKind::InvalidOutput,
            false,
            None,
        ),
        (ProviderError::Refused, ErrorKind::Refused, false, None),
        (
            ProviderError::UnknownModel {
                model: "cloud-plain".to_owned(),
            },
            ErrorKind::UnknownModel,
            false,
            None,
        ),
    ];
    let count = cases.len();
    for (provider_error, kind, retryable, retry_after) in cases {
        setup.cloud.push([Step::Fail(provider_error.clone())]);
        let (result, _) = setup.run(
            "cloud",
            "cloud-plain",
            text_request(),
            Some(KEY),
            &Cancellation::new(),
        );
        let error = result.unwrap_err();
        assert_eq!(error, AiError::Provider(provider_error.clone()));
        assert_eq!(error.to_string(), provider_error.to_string());
        assert_eq!(error.kind(), kind);
        assert_eq!(error.is_retryable(), retryable);
        assert_eq!(error.retry_after(), retry_after);
    }
    // Each request was sent once, also the retryable ones.
    assert_eq!(setup.cloud.requests().len(), count);
    assert_eq!(setup.connection_count(), count);

    // A response that ends without finishing is reported as unavailable.
    setup
        .cloud
        .push([Step::Event(StreamEvent::TextDelta("cut".to_owned()))]);
    let (result, _) = setup.run(
        "cloud",
        "cloud-plain",
        text_request(),
        Some(KEY),
        &Cancellation::new(),
    );
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Unavailable);

    let kinds = [
        (ErrorKind::NotConfigured, "not_configured"),
        (ErrorKind::Authentication, "authentication"),
        (ErrorKind::RateLimited, "rate_limited"),
        (ErrorKind::TimedOut, "timed_out"),
        (ErrorKind::Cancelled, "cancelled"),
        (ErrorKind::InvalidOutput, "invalid_output"),
        (ErrorKind::Refused, "refused"),
        (ErrorKind::Unavailable, "unavailable"),
        (ErrorKind::InvalidRequest, "invalid_request"),
        (ErrorKind::UnknownModel, "unknown_model"),
        (ErrorKind::Unsupported, "unsupported"),
    ];
    for (kind, name) in kinds {
        assert_eq!(kind.as_str(), name);
    }
}

#[test]
fn the_key_appears_in_no_response_error_or_debug_output() {
    let setup = setup();
    let cancel = Cancellation::new();
    let mut outputs = vec![format!("{:?}", setup.registry)];
    let prepared = setup
        .registry
        .prepare("cloud", "cloud-plain", text_request())
        .unwrap();
    outputs.push(format!("{prepared:?}"));
    let connected = prepared.connect(Some(KEY)).unwrap();
    outputs.push(format!("{connected:?}"));
    setup.cloud.push_text(["fine"]);
    outputs.push(format!(
        "{:?}",
        block_on(connected.run(LIMITS, &cancel, |_| {}))
    ));
    setup
        .cloud
        .push([Step::Fail(ProviderError::Authentication)]);
    let (result, pieces) = setup.run("cloud", "cloud-plain", text_request(), Some(KEY), &cancel);
    outputs.push(format!("{result:?} {pieces:?}"));
    outputs.push(result.unwrap_err().to_string());

    // The key did reach the adapter.
    assert_eq!(setup.connections.lock().unwrap()[0].1.as_deref(), Some(KEY));
    for output in outputs {
        assert!(!output.contains("KNOWN-KEY"), "{output}");
    }
}

#[test]
fn connection_checks_get_the_key_and_a_known_model() {
    let checks: Connections = Arc::default();
    let recorded = Arc::clone(&checks);
    let with_check = ProviderRegistration::new(
        "cloud",
        "Cloud",
        vec![model("cloud-plain", StructuredOutput::None, 2_000)],
        KeyRequirement::ApiKey,
        |_| Err(ProviderError::Authentication),
    )
    .with_connection_check(move |key, model| {
        recorded
            .lock()
            .unwrap()
            .push(("cloud", key.map(<[u8]>::to_vec)));
        let accepted = model == "cloud-plain";
        Ok(Box::pin(async move {
            if accepted {
                Ok(())
            } else {
                Err(ProviderError::Authentication)
            }
        }))
    });
    assert!(with_check.can_check_connection());
    assert!(format!("{with_check:?}").contains("connection_check: true"));

    let check = with_check
        .check_connection("cloud-plain", Some(KEY))
        .unwrap();
    assert_eq!(block_on(check.unwrap()), Ok(()));
    assert_eq!(*checks.lock().unwrap(), [("cloud", Some(KEY.to_vec()))]);

    // Without a key, or for an unknown model, no check is created.
    let error = with_check.check_connection("cloud-plain", None).unwrap();
    assert_eq!(error.err(), Some(AiError::MissingKey { provider: "Cloud" }));
    let error = with_check.check_connection("other", Some(KEY)).unwrap();
    assert_eq!(error.err().map(|e| e.kind()), Some(ErrorKind::UnknownModel));
    assert_eq!(checks.lock().unwrap().len(), 1);

    // A provider without a key requirement is not given one.
    let local = ProviderRegistration::new(
        "local",
        "Local",
        vec![model("local-json", StructuredOutput::JsonObject, 8_000)],
        KeyRequirement::None,
        |_| Err(ProviderError::Authentication),
    )
    .with_connection_check(|key, _| {
        assert!(key.is_none());
        Ok(Box::pin(async { Ok(()) }))
    });
    let check = local.check_connection("local-json", Some(KEY)).unwrap();
    assert_eq!(block_on(check.unwrap()), Ok(()));

    // Providers without a check say so.
    let Setup { registry, .. } = setup();
    let cloud = registry.provider("cloud").unwrap();
    assert!(!cloud.can_check_connection());
    assert!(cloud.check_connection("cloud-plain", Some(KEY)).is_none());
}

#[test]
fn listed_providers_get_their_models_when_they_are_listed() {
    let connected: Arc<Mutex<Vec<ModelDescriptor>>> = Arc::default();
    let listings = Arc::new(Mutex::new(0));
    let (recorded, counted) = (Arc::clone(&connected), Arc::clone(&listings));
    let registration = ProviderRegistration::listed(
        "server",
        "Server",
        KeyRequirement::None,
        move |key| {
            // A provider that needs no key is not given one.
            assert!(key.is_none());
            *counted.lock().unwrap() += 1;
            Ok(Box::pin(async {
                Ok(vec![
                    model("small", StructuredOutput::JsonSchema, 2_000),
                    model("large", StructuredOutput::JsonSchema, 8_000),
                ])
            }))
        },
        move |key, model| {
            assert!(key.is_none());
            recorded.lock().unwrap().push(model.clone());
            // The adapter of a listed provider learns the model from here.
            let fake = FakeProvider::new(vec![model.clone()]);
            fake.push([
                Step::Event(StreamEvent::TextDelta("Hi".to_owned())),
                finished(FinishReason::Completed),
            ]);
            Ok(Box::new(fake))
        },
    );
    assert!(registration.lists_models());
    assert!(registration.models().is_empty());
    assert!(format!("{registration:?}").contains("lists_models: true"));
    let mut registry = Registry::new();
    registry.register(registration).unwrap();

    // Without listed models, nothing can be requested.
    let error = registry
        .prepare("server", "small", text_request())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownModel);

    // Preparing a listing sends nothing; the caller stores the result.
    let listing = registry
        .provider("server")
        .unwrap()
        .list_models(Some(KEY))
        .unwrap()
        .unwrap();
    assert_eq!(*listings.lock().unwrap(), 1);
    let models = block_on(listing).unwrap();
    let kept = registry.set_models("server", models).unwrap();
    assert_eq!(kept.len(), 2);

    let response = registry
        .prepare("server", "large", text_request())
        .and_then(|prepared| prepared.connect(Some(KEY)))
        .map(|connected| block_on(connected.run(LIMITS, &Cancellation::new(), |_| {})))
        .unwrap()
        .unwrap();
    assert_eq!(response.text, "Hi");
    assert_eq!(connected.lock().unwrap()[0].id, "large");
    assert_eq!(connected.lock().unwrap()[0].max_output_tokens, 8_000);

    // Models are replaced, not merged: a model that is gone cannot be used.
    registry
        .set_models(
            "server",
            vec![model("small", StructuredOutput::JsonSchema, 2_000)],
        )
        .unwrap();
    let error = registry
        .prepare("server", "large", text_request())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownModel);
}

#[test]
fn listed_models_are_checked_before_they_are_stored() {
    let mut registry = Registry::new();
    registry
        .register(ProviderRegistration::listed(
            "server",
            "Server",
            KeyRequirement::None,
            |_| Ok(Box::pin(async { Ok(Vec::new()) })),
            |_, _| Err(ProviderError::Authentication),
        ))
        .unwrap();
    let mut zero_output = model("zero-output", StructuredOutput::JsonSchema, 0);
    zero_output.max_output_tokens = 0;
    let mut too_large = model("too-large", StructuredOutput::JsonSchema, 8_000);
    too_large.context_tokens = 4_000;
    let kept = registry
        .set_models(
            "server",
            vec![
                model("valid", StructuredOutput::JsonSchema, 2_000),
                model("", StructuredOutput::JsonSchema, 2_000),
                model("line\nbreak", StructuredOutput::JsonSchema, 2_000),
                model(&"x".repeat(201), StructuredOutput::JsonSchema, 2_000),
                zero_output,
                too_large,
                model("valid", StructuredOutput::None, 1_000),
            ],
        )
        .unwrap();
    let ids: Vec<&str> = kept.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["valid"]);
    assert_eq!(kept[0].structured_output, StructuredOutput::JsonSchema);

    let many = (0..MAX_MODELS + 5)
        .map(|i| model(&format!("model-{i}"), StructuredOutput::JsonSchema, 2_000))
        .collect();
    assert_eq!(
        registry.set_models("server", many).unwrap().len(),
        MAX_MODELS
    );

    // Providers with fixed models, and unknown providers, are not changed.
    let Setup { mut registry, .. } = setup();
    assert!(registry.set_models("cloud", Vec::new()).is_none());
    assert!(registry.set_models("missing", Vec::new()).is_none());
    assert_eq!(registry.provider("cloud").unwrap().models().len(), 2);
    assert!(!registry.provider("cloud").unwrap().lists_models());
    assert!(
        registry
            .provider("cloud")
            .unwrap()
            .list_models(Some(KEY))
            .is_none()
    );
}

#[test]
fn listed_providers_with_keys_list_their_models_with_the_key() {
    let keys: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let seen = Arc::clone(&keys);
    let registration = ProviderRegistration::listed(
        "keyed",
        "Keyed",
        KeyRequirement::ApiKey,
        move |key| {
            seen.lock().unwrap().push(key.unwrap().to_vec());
            Ok(Box::pin(async {
                Ok(vec![model("listed", StructuredOutput::JsonSchema, 2_000)])
            }))
        },
        |_, _| Err(ProviderError::Authentication),
    );
    let Err(error) = registration.list_models(None).unwrap() else {
        panic!("a listing without the key was prepared");
    };
    assert!(matches!(error, AiError::MissingKey { provider: "Keyed" }));
    assert!(keys.lock().unwrap().is_empty());

    let listing = registration.list_models(Some(KEY)).unwrap().unwrap();
    assert_eq!(*keys.lock().unwrap(), [KEY.to_vec()]);
    assert_eq!(block_on(listing).unwrap()[0].id, "listed");
}
