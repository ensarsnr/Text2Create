//! Tests of the OpenAI adapter against a local server with recorded-style
//! responses. They need no network connection and no API key.

use std::future::Future;
use std::net::TcpListener;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use text2create_ai::{
    Cancellation, ChatRequest, FinishReason, JsonOutput, Limits, Message, OutputFormat, Provider,
    ProviderError, Response, StreamEvent, StructuredOutput, Usage, run,
};
use text2create_providers::openai::{self, OpenAi};
use text2create_providers::test_server::{Reply, TestServer};

const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";
const MODEL: &str = "gpt-6.2-sol";

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn adapter(server: &TestServer) -> OpenAi {
    OpenAi::with_endpoint(server.url(), KEY.as_bytes()).unwrap()
}

fn text_request() -> ChatRequest {
    ChatRequest {
        model: MODEL.to_owned(),
        system: Some("Answer briefly.".to_owned()),
        messages: vec![
            Message::user("Hi"),
            Message::assistant("Hello."),
            Message::user("Say hello."),
        ],
        output: OutputFormat::Text,
        max_output_tokens: 500,
    }
}

fn json_request(require_schema: bool) -> ChatRequest {
    ChatRequest {
        output: OutputFormat::Json(JsonOutput {
            name: "greeting".to_owned(),
            schema: json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"],
                "additionalProperties": false,
            }),
            require_schema,
        }),
        ..text_request()
    }
}

/// Runs a request against one scripted reply and returns its result, the
/// text pieces in the order they arrived, and the server.
fn run_with(
    reply: Reply,
    request: &ChatRequest,
) -> (Result<Response, ProviderError>, Vec<String>, TestServer) {
    let server = TestServer::start(vec![reply]);
    let provider = adapter(&server);
    let mut pieces = Vec::new();
    let result = block_on(run(
        &provider,
        request,
        Limits::default(),
        &Cancellation::new(),
        |t| pieces.push(t.to_owned()),
    ));
    (result, pieces, server)
}

fn error_of(reply: Reply) -> ProviderError {
    run_with(reply, &text_request()).0.unwrap_err()
}

fn delta(text: &str) -> String {
    json!({
        "type": "response.output_text.delta",
        "item_id": "msg_1",
        "output_index": 0,
        "content_index": 0,
        "delta": text,
        "logprobs": [],
        "sequence_number": 3,
    })
    .to_string()
}

fn completed(input: u64, output: u64) -> String {
    json!({
        "type": "response.completed",
        "sequence_number": 9,
        "response": {
            "id": "resp_1",
            "object": "response",
            "status": "completed",
            "model": MODEL,
            "output": [],
            "usage": {
                "input_tokens": input,
                "input_tokens_details": { "cached_tokens": 0 },
                "output_tokens": output,
                "output_tokens_details": { "reasoning_tokens": 0 },
                "total_tokens": input + output,
            },
        },
    })
    .to_string()
}

const CREATED: &str = r#"{"type":"response.created","sequence_number":0,"response":{"id":"resp_1","status":"in_progress","output":[]}}"#;
const IN_PROGRESS: &str = r#"{"type":"response.in_progress","sequence_number":1,"response":{"id":"resp_1","status":"in_progress"}}"#;

#[test]
fn text_is_streamed_and_the_request_follows_the_responses_api() {
    let reply = Reply::Events {
        chunks: vec![
            format!("event: response.created\ndata: {CREATED}\n\n").into_bytes(),
            format!("event: response.in_progress\ndata: {IN_PROGRESS}\n\n").into_bytes(),
            format!(
                "event: response.output_text.delta\ndata: {}\n\n",
                delta("Hel")
            )
            .into_bytes(),
            // An event split across two chunks.
            format!("data: {}", delta("lo")).into_bytes(),
            b"\n\n".to_vec(),
            br#"data: {"type":"response.output_text.done","text":"Hello","sequence_number":5}"#
                .to_vec(),
            b"\n\n: comment\n\n".to_vec(),
            format!("data: {}\n\n", completed(12, 2)).into_bytes(),
        ],
        hold: false,
    };
    let (result, pieces, server) = run_with(reply, &text_request());
    let response = result.unwrap();
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(response.text, "Hello");
    assert_eq!(response.finish, FinishReason::Completed);
    assert_eq!(
        response.usage,
        Some(Usage {
            input_tokens: 12,
            output_tokens: 2
        })
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/v1/responses")
    );
    assert_eq!(
        request.header("authorization"),
        Some(&*format!("Bearer {KEY}"))
    );
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.header("accept"), Some("text/event-stream"));
    assert_eq!(
        request.json(),
        json!({
            "model": MODEL,
            "instructions": "Answer briefly.",
            "input": [
                { "role": "user", "content": "Hi" },
                { "role": "assistant", "content": "Hello." },
                { "role": "user", "content": "Say hello." },
            ],
            "max_output_tokens": 500,
            "stream": true,
            "store": false,
            "text": { "format": { "type": "text" } },
        })
    );
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Greeting {
    text: String,
}

#[test]
fn json_output_is_requested_with_the_schema_and_parsed() {
    for require_schema in [false, true] {
        let reply = Reply::events(&[
            CREATED,
            &delta("{\"text\":"),
            &delta("\"hi\"}"),
            &completed(30, 6),
        ]);
        let (result, _, server) = run_with(reply, &json_request(require_schema));
        let response = result.unwrap();
        assert_eq!(
            response.json::<Greeting>().unwrap(),
            Greeting {
                text: "hi".to_owned()
            }
        );
        let body = server.requests()[0].json();
        assert_eq!(
            body["text"]["format"],
            json!({
                "type": "json_schema",
                "name": "greeting",
                "schema": json_request(true).output_schema(),
                "strict": require_schema,
            })
        );
    }
}

trait OutputSchema {
    fn output_schema(&self) -> serde_json::Value;
}

impl OutputSchema for ChatRequest {
    fn output_schema(&self) -> serde_json::Value {
        match &self.output {
            OutputFormat::Json(json) => json.schema.clone(),
            OutputFormat::Text => panic!("not a JSON request"),
        }
    }
}

#[test]
fn json_that_does_not_match_is_rejected_by_local_validation() {
    let reply = Reply::events(&[&delta("{\"text\":1,\"extra\":true}"), &completed(1, 1)]);
    let response = run_with(reply, &json_request(true)).0.unwrap();
    assert!(matches!(
        response.json::<Greeting>(),
        Err(ProviderError::InvalidOutput { .. })
    ));
}

#[test]
fn refusals_and_incomplete_responses_are_reported() {
    let refusal = r#"{"type":"response.refusal.delta","delta":"I can't help with that.","item_id":"m","output_index":0,"content_index":0,"sequence_number":2}"#;
    let response = run_with(
        Reply::events(&[refusal, &completed(5, 5)]),
        &json_request(true),
    )
    .0
    .unwrap();
    assert_eq!(response.finish, FinishReason::Refused);
    assert_eq!(response.text, "");
    assert_eq!(response.json::<Greeting>(), Err(ProviderError::Refused));

    let incomplete = |reason: &str| {
        json!({
            "type": "response.incomplete",
            "sequence_number": 4,
            "response": { "status": "incomplete", "incomplete_details": { "reason": reason } },
        })
        .to_string()
    };
    let response = run_with(
        Reply::events(&[&delta("{\"te"), &incomplete("max_output_tokens")]),
        &json_request(true),
    )
    .0
    .unwrap();
    assert_eq!(response.finish, FinishReason::OutputLimit);
    assert!(matches!(
        response.json::<Greeting>(),
        Err(ProviderError::InvalidOutput { .. })
    ));
    let response = run_with(
        Reply::events(&[&incomplete("content_filter")]),
        &text_request(),
    )
    .0
    .unwrap();
    assert_eq!(response.finish, FinishReason::Refused);
    assert!(matches!(
        error_of(Reply::events(&[&incomplete("reasoning_deadline_exceeded")])),
        ProviderError::InvalidOutput { .. }
    ));
}

/// An error body like OpenAI's. Its message repeats part of the key, as
/// OpenAI's messages about wrong keys do; it must never be shown.
fn error_body(code: &str, kind: &str) -> String {
    json!({
        "error": {
            "message": format!("Incorrect API key provided: {KEY}. Request header: Bearer {KEY}"),
            "type": kind,
            "param": null,
            "code": code,
        }
    })
    .to_string()
}

#[test]
fn http_errors_are_mapped_to_the_common_errors() {
    let cases: Vec<(Reply, ProviderError)> = vec![
        (
            Reply::json(401, &error_body("invalid_api_key", "invalid_request_error")),
            ProviderError::Authentication,
        ),
        (
            Reply::json(403, &error_body("unsupported_country_region_territory", "")),
            ProviderError::Authentication,
        ),
        (
            Reply::json_with(
                429,
                &[("retry-after", "7")],
                &error_body("rate_limit_exceeded", "requests"),
            ),
            ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(7)),
            },
        ),
        (
            // Waiting does not help with an exhausted quota.
            Reply::json_with(
                429,
                &[("retry-after", "7")],
                &error_body("insufficient_quota", "insufficient_quota"),
            ),
            ProviderError::RateLimited { retry_after: None },
        ),
        (
            Reply::json(
                400,
                &error_body("invalid_json_schema", "invalid_request_error"),
            ),
            ProviderError::InvalidRequest {
                reason: "OpenAI rejected it (invalid_json_schema)".to_owned(),
            },
        ),
        (
            // A code that is not an identifier is not shown.
            Reply::json(
                400,
                &error_body("Bad key sk-test-KNOWN-KEY", "invalid_request_error"),
            ),
            ProviderError::InvalidRequest {
                reason: "OpenAI rejected it".to_owned(),
            },
        ),
        (
            Reply::json(404, &error_body("model_not_found", "invalid_request_error")),
            ProviderError::UnknownModel {
                model: MODEL.to_owned(),
            },
        ),
        (
            Reply::json(400, &error_body("model_not_found", "invalid_request_error")),
            ProviderError::UnknownModel {
                model: MODEL.to_owned(),
            },
        ),
        (
            Reply::json(400, &error_body("invalid_prompt", "invalid_request_error")),
            ProviderError::Refused,
        ),
        (
            Reply::json(500, &error_body("server_error", "server_error")),
            ProviderError::Unavailable {
                reason: "OpenAI had a server error (HTTP 500)".to_owned(),
            },
        ),
        (
            Reply::json_with(
                503,
                &[("retry-after", "2")],
                &error_body("server_is_overloaded", "service_unavailable_error"),
            ),
            ProviderError::Unavailable {
                reason: "OpenAI had a server error (HTTP 503)".to_owned(),
            },
        ),
        (
            // A body that is not OpenAI's error format.
            Reply::Full {
                status: 502,
                headers: vec![],
                body: format!("<html>Bad gateway {KEY}</html>").into_bytes(),
            },
            ProviderError::Unavailable {
                reason: "OpenAI had a server error (HTTP 502)".to_owned(),
            },
        ),
    ];
    for (reply, expected) in cases {
        let error = error_of(reply);
        assert_eq!(error, expected);
        assert!(!error.to_string().contains("KNOWN-KEY"), "{error}");
    }
    assert!(
        ProviderError::Unavailable {
            reason: String::new()
        }
        .is_retryable()
    );
    assert!(!ProviderError::Authentication.is_retryable());
}

#[test]
fn errors_during_the_stream_are_mapped() {
    let failed = |code: &str| {
        json!({
            "type": "response.failed",
            "sequence_number": 3,
            "response": {
                "status": "failed",
                "error": { "code": code, "message": format!("details {KEY}") },
            },
        })
        .to_string()
    };
    let error_event = |code: &str| {
        json!({ "type": "error", "code": code, "message": format!("details {KEY}"), "param": null, "sequence_number": 2 })
            .to_string()
    };
    let cases = [
        (
            failed("server_error"),
            ProviderError::Unavailable {
                reason: "OpenAI could not complete the response (server_error)".to_owned(),
            },
        ),
        (
            failed("rate_limit_exceeded"),
            ProviderError::RateLimited { retry_after: None },
        ),
        (failed("bio_policy"), ProviderError::Refused),
        (
            error_event("rate_limit_exceeded"),
            ProviderError::RateLimited { retry_after: None },
        ),
        (
            error_event("insufficient_quota"),
            ProviderError::RateLimited { retry_after: None },
        ),
        (
            error_event("something_new"),
            ProviderError::Unavailable {
                reason: "OpenAI could not complete the response (something_new)".to_owned(),
            },
        ),
    ];
    for (event, expected) in cases {
        let (result, pieces, _) = run_with(
            Reply::events(&[CREATED, &delta("Hi"), &event]),
            &text_request(),
        );
        assert_eq!(pieces, ["Hi"]);
        let error = result.unwrap_err();
        assert_eq!(error, expected);
        assert!(!error.to_string().contains("KNOWN-KEY"));
    }
}

#[test]
fn broken_or_unexpected_responses_fail_clearly() {
    let unreadable = ProviderError::Unavailable {
        reason: "OpenAI sent a response that cannot be read".to_owned(),
    };
    let ended = ProviderError::Unavailable {
        reason: "the response ended before it was complete".to_owned(),
    };
    let cases = [
        (Reply::events(&[CREATED, "{not json"]), unreadable.clone()),
        (
            Reply::events(&[r#"{"type":"response.output_text.delta"}"#]),
            unreadable.clone(),
        ),
        (Reply::events(&[r#"{"no_type":true}"#]), unreadable.clone()),
        // A successful status without a stream of events.
        (
            Reply::json(200, r#"{"output_text":"Hello"}"#),
            unreadable.clone(),
        ),
        // The stream ends without its last event.
        (Reply::events(&[CREATED, &delta("Hel")]), ended.clone()),
        (Reply::events(&[CREATED, "[DONE]"]), ended.clone()),
        (
            Reply::Events {
                chunks: vec![],
                hold: false,
            },
            ended,
        ),
    ];
    for (reply, expected) in cases {
        assert_eq!(error_of(reply), expected);
    }
}

#[test]
fn unknown_events_are_ignored() {
    let reply = Reply::events(&[
        CREATED,
        r#"{"type":"response.output_item.added","item":{"type":"reasoning"}}"#,
        r#"{"type":"response.reasoning_summary_text.delta","delta":"thinking"}"#,
        r#"{"type":"response.something_new","delta":"not output"}"#,
        &delta("Hello"),
        &completed(1, 1),
    ]);
    let response = run_with(reply, &text_request()).0.unwrap();
    assert_eq!(response.text, "Hello");
}

/// A stream that sends one piece of text and then stays open, as a slow
/// model does.
fn held_stream() -> Reply {
    Reply::Events {
        chunks: vec![format!("data: {CREATED}\n\ndata: {}\n\n", delta("Hel")).into_bytes()],
        hold: true,
    }
}

/// Waits until the server sees the client close the connection. This runs
/// while the runtime still exists: when a runtime is dropped, it closes
/// every connection, which would hide a request that was not stopped.
async fn closed(server: &TestServer) -> bool {
    for _ in 0..500 {
        if server.has_closed() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[test]
fn cancelling_a_request_closes_its_connection() {
    let server = TestServer::start(vec![held_stream()]);
    let provider = adapter(&server);
    let cancel = Cancellation::new();
    block_on(async {
        let result = run(
            &provider,
            &text_request(),
            Limits::default(),
            &cancel,
            |_| cancel.cancel(),
        )
        .await;
        assert_eq!(result.unwrap_err(), ProviderError::Cancelled);
        assert!(closed(&server).await);
    });
}

#[test]
fn a_request_that_times_out_closes_its_connection() {
    let server = TestServer::start(vec![held_stream()]);
    let provider = adapter(&server);
    let limits = Limits {
        total: Duration::from_secs(60),
        idle: Duration::from_millis(300),
    };
    block_on(async {
        let result = run(
            &provider,
            &text_request(),
            limits,
            &Cancellation::new(),
            |_| {},
        )
        .await;
        assert_eq!(
            result.unwrap_err(),
            ProviderError::TimedOut {
                after: Duration::from_millis(300)
            }
        );
        assert!(closed(&server).await);
    });
}

#[test]
fn dropping_the_stream_closes_the_connection() {
    let server = TestServer::start(vec![held_stream()]);
    let provider = adapter(&server);
    block_on(async {
        let mut events = provider.start(&text_request());
        let first = std::future::poll_fn(|cx| events.as_mut().poll_next(cx)).await;
        assert_eq!(
            first.unwrap().unwrap(),
            StreamEvent::TextDelta("Hel".to_owned())
        );
        assert!(!server.has_closed());
        drop(events);
        assert!(closed(&server).await);
    });
}

#[test]
fn redirects_are_not_followed() {
    let elsewhere = TestServer::start(vec![Reply::events(&[&delta("x"), &completed(1, 1)])]);
    let server = TestServer::start(vec![Reply::Full {
        status: 307,
        headers: vec![(
            "location".to_owned(),
            format!("{}/responses", elsewhere.url()),
        )],
        body: Vec::new(),
    }]);
    let provider = adapter(&server);
    let result = block_on(run(
        &provider,
        &text_request(),
        Limits::default(),
        &Cancellation::new(),
        |_| {},
    ));
    assert_eq!(
        result.unwrap_err(),
        ProviderError::Unavailable {
            reason: "OpenAI sent a response that cannot be read".to_owned()
        }
    );
    assert_eq!(server.requests().len(), 1);
    std::thread::sleep(Duration::from_millis(100));
    assert!(elsewhere.requests().is_empty());
}

#[test]
fn an_event_larger_than_the_limit_stops_the_response() {
    let huge = format!(
        "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"{}\"}}\n\n",
        "a".repeat(8 * 1024 * 1024)
    );
    let reply = Reply::Events {
        chunks: vec![huge.into_bytes()],
        hold: false,
    };
    let request = ChatRequest {
        max_output_tokens: 128_000,
        ..text_request()
    };
    let (result, pieces, _) = run_with(reply, &request);
    assert!(pieces.is_empty());
    assert_eq!(
        result.unwrap_err(),
        ProviderError::InvalidOutput {
            reason: "the response is larger than allowed".to_owned()
        }
    );
}

#[test]
fn nothing_is_sent_before_the_stream_is_polled_or_for_invalid_requests() {
    let server = TestServer::start(vec![held_stream()]);
    let provider = adapter(&server);
    drop(provider.start(&text_request()));

    let unknown = ChatRequest {
        model: "gpt-unknown".to_owned(),
        ..text_request()
    };
    let bad_name = match json_request(true) {
        ChatRequest {
            output: OutputFormat::Json(mut output),
            ..
        } => {
            output.name = "a name with spaces".to_owned();
            ChatRequest {
                output: OutputFormat::Json(output),
                ..text_request()
            }
        }
        _ => unreachable!(),
    };
    block_on(async {
        for request in [unknown, bad_name] {
            let mut events = provider.start(&request);
            let first = std::future::poll_fn(|cx| events.as_mut().poll_next(cx)).await;
            assert!(matches!(
                first,
                Some(Err(
                    ProviderError::UnknownModel { .. } | ProviderError::InvalidRequest { .. }
                ))
            ));
            let rest = std::future::poll_fn(|cx| events.as_mut().poll_next(cx)).await;
            assert!(rest.is_none());
        }
    });
    std::thread::sleep(Duration::from_millis(100));
    assert!(server.requests().is_empty());
}

#[test]
fn an_unreachable_server_is_reported() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let provider =
        OpenAi::with_endpoint(&format!("http://127.0.0.1:{port}/v1"), KEY.as_bytes()).unwrap();
    let result = block_on(run(
        &provider,
        &text_request(),
        Limits::default(),
        &Cancellation::new(),
        |_| {},
    ));
    assert_eq!(
        result.unwrap_err(),
        ProviderError::Unavailable {
            reason: "it could not be reached; check the internet connection".to_owned()
        }
    );
    let error = block_on(provider.check_connection(MODEL)).unwrap_err();
    assert!(matches!(error, ProviderError::Unavailable { .. }));
}

#[test]
fn the_connection_test_retrieves_the_model_without_generating() {
    let model = r#"{"id":"gpt-6.2-sol","object":"model","created":1686935002,"owned_by":"openai","shutdown_date":null}"#;
    let server = TestServer::start(vec![
        Reply::json(200, model),
        Reply::json(401, &error_body("invalid_api_key", "invalid_request_error")),
        Reply::json(404, &error_body("model_not_found", "invalid_request_error")),
        Reply::json(200, r#"{"id":"gpt-other","object":"model"}"#),
        Reply::json(200, "not json"),
        Reply::json_with(
            429,
            &[("retry-after", "3")],
            &error_body("rate_limit_exceeded", ""),
        ),
    ]);
    let provider = adapter(&server);
    block_on(async {
        provider.check_connection(MODEL).await.unwrap();
        assert_eq!(
            provider.check_connection(MODEL).await,
            Err(ProviderError::Authentication)
        );
        assert_eq!(
            provider.check_connection(MODEL).await,
            Err(ProviderError::UnknownModel {
                model: MODEL.to_owned()
            })
        );
        for _ in 0..2 {
            assert!(matches!(
                provider.check_connection(MODEL).await,
                Err(ProviderError::Unavailable { .. })
            ));
        }
        assert_eq!(
            provider.check_connection(MODEL).await,
            Err(ProviderError::RateLimited {
                retry_after: Some(Duration::from_secs(3))
            })
        );
        // A model that the adapter does not describe is not requested.
        assert_eq!(
            provider.check_connection("gpt-unknown").await,
            Err(ProviderError::UnknownModel {
                model: "gpt-unknown".to_owned()
            })
        );
    });
    let requests = server.requests();
    assert_eq!(requests.len(), 6);
    for request in &requests {
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/v1/models/gpt-6.2-sol");
        assert_eq!(
            request.header("authorization"),
            Some(&*format!("Bearer {KEY}"))
        );
        assert!(request.body.is_empty());
    }
}

#[test]
fn the_key_is_not_shown_in_debug_output() {
    let provider = OpenAi::new(KEY.as_bytes()).unwrap();
    let debug = format!("{provider:?}");
    assert!(!debug.contains("KNOWN-KEY"), "{debug}");
    assert!(debug.contains("api.openai.com"), "{debug}");
    assert_eq!(
        OpenAi::new(b"sk with space").unwrap_err(),
        ProviderError::Authentication
    );
    assert!(matches!(
        OpenAi::with_endpoint("http://api.openai.com/v1", KEY.as_bytes()),
        Err(ProviderError::InvalidRequest { .. })
    ));
}

#[test]
fn the_models_are_the_documented_current_models() {
    let models = openai::models();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "gpt-6.3-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6-luna"
        ]
    );
    for model in &models {
        assert_eq!(model.context_tokens, 1_050_000);
        assert_eq!(model.max_output_tokens, 128_000);
        assert_eq!(model.structured_output, StructuredOutput::JsonSchema);
        assert!(model.streaming && model.tool_calling);
    }
    let provider = OpenAi::new(KEY.as_bytes()).unwrap();
    assert_eq!(provider.name(), "OpenAI");
    assert_eq!(provider.models(), models.as_slice());
}
