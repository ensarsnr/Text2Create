//! Tests of the Gemini adapter against a local server with responses shaped
//! like the Gemini API's. They need no network connection and no API key.

use std::future::Future;
use std::net::TcpListener;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use text2create_ai::{
    Cancellation, ChatRequest, FinishReason, JsonOutput, Limits, Message, ModelDescriptor,
    OutputFormat, Provider, ProviderError, Response, StreamEvent, StructuredOutput, Usage, run,
};
use text2create_providers::gemini::Gemini;
use text2create_providers::test_server::{Reply, TestServer};

const KEY: &str = "AIza-test-KNOWN-KEY-4f9c2a7e1b";
const MODEL: &str = "gemini-test-flash";

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn model() -> ModelDescriptor {
    ModelDescriptor {
        id: MODEL.to_owned(),
        context_tokens: 1_114_112,
        max_output_tokens: 65_536,
        structured_output: StructuredOutput::JsonSchema,
        tool_calling: true,
        streaming: true,
    }
}

fn adapter(server: &TestServer) -> Gemini {
    Gemini::with_endpoint(server.url(), KEY.as_bytes(), vec![model()]).unwrap()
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

fn json_request() -> ChatRequest {
    ChatRequest {
        output: OutputFormat::Json(JsonOutput {
            name: "greeting".to_owned(),
            schema: json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"],
                "additionalProperties": false,
            }),
            require_schema: true,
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

/// A streamed chunk with the text of one part.
fn part(text: &str) -> String {
    json!({
        "candidates": [{ "content": { "role": "model", "parts": [{ "text": text }] }, "index": 0 }],
        "modelVersion": MODEL,
    })
    .to_string()
}

/// The last chunk: a finish reason, the last text, and the token counts.
fn finish(text: &str, reason: &str) -> String {
    json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": text }] },
            "finishReason": reason,
            "index": 0,
        }],
        "usageMetadata": {
            "promptTokenCount": 12,
            "candidatesTokenCount": 3,
            "thoughtsTokenCount": 40,
            "totalTokenCount": 55,
        },
    })
    .to_string()
}

#[test]
fn text_is_streamed_and_the_request_follows_the_gemini_api() {
    let thought = json!({
        "candidates": [{ "content": { "parts": [{ "text": "Thinking about it", "thought": true }] } }],
    })
    .to_string();
    let (result, pieces, server) = run_with(
        Reply::events(&[&thought, &part("Hel"), &part("lo"), &finish("!", "STOP")]),
        &text_request(),
    );
    let response = result.unwrap();
    // The summary of the model's thinking is not output.
    assert_eq!(response.text, "Hello!");
    assert_eq!(pieces, ["Hel", "lo", "!"]);
    assert_eq!(response.finish, FinishReason::Completed);
    assert_eq!(
        response.usage,
        Some(Usage {
            input_tokens: 12,
            output_tokens: 43,
        })
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let sent = &requests[0];
    assert_eq!(sent.method, "POST");
    assert_eq!(
        sent.path,
        format!("/v1/models/{MODEL}:streamGenerateContent?alt=sse")
    );
    // The key is only in its header, never in the URL.
    assert_eq!(sent.header("x-goog-api-key"), Some(KEY));
    assert!(!sent.path.contains(KEY));
    assert_eq!(sent.header("authorization"), None);
    assert_eq!(sent.header("content-type"), Some("application/json"));
    assert_eq!(
        sent.json(),
        json!({
            "contents": [
                { "role": "user", "parts": [{ "text": "Hi" }] },
                { "role": "model", "parts": [{ "text": "Hello." }] },
                { "role": "user", "parts": [{ "text": "Say hello." }] },
            ],
            "systemInstruction": { "parts": [{ "text": "Answer briefly." }] },
            "generationConfig": { "maxOutputTokens": 500 },
        })
    );
}

#[test]
fn json_output_is_requested_with_the_schema_and_parsed() {
    let (result, _, server) = run_with(
        Reply::events(&[&part("{\"text\":"), &finish("\"Hello\"}", "STOP")]),
        &json_request(),
    );
    #[derive(Deserialize, Debug, PartialEq)]
    struct Greeting {
        text: String,
    }
    assert_eq!(
        result.unwrap().json::<Greeting>().unwrap(),
        Greeting {
            text: "Hello".to_owned()
        }
    );
    let config = &server.requests()[0].json()["generationConfig"];
    assert_eq!(config["responseMimeType"], "application/json");
    assert_eq!(
        config["responseJsonSchema"],
        json!({
            "type": "object",
            "properties": { "text": { "type": "string" } },
            "required": ["text"],
            "additionalProperties": false,
        })
    );

    // Output that does not match the schema is rejected locally.
    let (result, _, _) = run_with(
        Reply::events(&[&finish("{\"other\":1}", "STOP")]),
        &json_request(),
    );
    assert!(matches!(
        result.unwrap().json::<Greeting>(),
        Err(ProviderError::InvalidOutput { .. })
    ));
}

#[test]
fn finish_reasons_and_blocked_prompts_are_reported() {
    let (result, _, _) = run_with(
        Reply::events(&[&part("Cut"), &finish(" off", "MAX_TOKENS")]),
        &text_request(),
    );
    let response = result.unwrap();
    assert_eq!(response.text, "Cut off");
    assert_eq!(response.finish, FinishReason::OutputLimit);

    for reason in ["SAFETY", "RECITATION", "PROHIBITED_CONTENT", "SPII"] {
        let (result, _, _) = run_with(Reply::events(&[&finish("", reason)]), &text_request());
        assert_eq!(result.unwrap().finish, FinishReason::Refused, "{reason}");
    }

    let blocked = json!({
        "promptFeedback": { "blockReason": "SAFETY" },
        "usageMetadata": { "promptTokenCount": 7 },
    })
    .to_string();
    let (result, _, _) = run_with(Reply::events(&[&blocked]), &json_request());
    let response = result.unwrap();
    assert_eq!(response.finish, FinishReason::Refused);
    assert_eq!(
        response.json::<serde_json::Value>(),
        Err(ProviderError::Refused)
    );

    for reason in ["MALFORMED_FUNCTION_CALL", "OTHER", "SOMETHING_NEW"] {
        let (result, _, _) = run_with(Reply::events(&[&finish("x", reason)]), &text_request());
        assert_eq!(
            result.unwrap_err(),
            ProviderError::InvalidOutput {
                reason: "the model did not finish its answer".to_owned()
            },
            "{reason}"
        );
    }

    // A stream that ends without a finish reason is incomplete.
    let (result, _, _) = run_with(Reply::events(&[&part("Hel")]), &text_request());
    assert!(matches!(
        result.unwrap_err(),
        ProviderError::Unavailable { .. }
    ));
}

/// A Google API error body with a message that must not be shown.
fn error_body(code: u16, status: &str, details: serde_json::Value) -> String {
    json!({
        "error": {
            "code": code,
            "message": format!("Secret detail: API key {KEY} is wrong"),
            "status": status,
            "details": details,
        }
    })
    .to_string()
}

#[test]
fn http_errors_are_mapped_without_geminis_messages() {
    let invalid_key = error_body(
        400,
        "INVALID_ARGUMENT",
        json!([{ "@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "API_KEY_INVALID" }]),
    );
    assert_eq!(
        error_of(Reply::json(400, &invalid_key)),
        ProviderError::Authentication
    );
    for status in [401, 403] {
        let body = error_body(status, "PERMISSION_DENIED", json!([]));
        assert_eq!(
            error_of(Reply::json(status, &body)),
            ProviderError::Authentication
        );
    }

    let rate = error_body(
        429,
        "RESOURCE_EXHAUSTED",
        json!([{ "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "35s" }]),
    );
    assert_eq!(
        error_of(Reply::json(429, &rate)),
        ProviderError::RateLimited {
            retry_after: Some(Duration::from_secs(35))
        }
    );
    assert_eq!(
        error_of(Reply::json_with(429, &[("retry-after", "3")], &rate)),
        ProviderError::RateLimited {
            retry_after: Some(Duration::from_secs(3))
        }
    );
    let quota = json!({ "error": { "code": "quota_exceeded", "message": "no" } }).to_string();
    assert_eq!(
        error_of(Reply::json_with(429, &[("retry-after", "3")], &quota)),
        ProviderError::RateLimited { retry_after: None }
    );

    assert_eq!(
        error_of(Reply::json(404, &error_body(404, "NOT_FOUND", json!([])))),
        ProviderError::UnknownModel {
            model: MODEL.to_owned()
        }
    );
    assert_eq!(
        error_of(Reply::json(
            400,
            &error_body(400, "FAILED_PRECONDITION", json!([]))
        )),
        ProviderError::InvalidRequest {
            reason: "the Gemini API is not available for this API key or region \
                     (failed_precondition)"
                .to_owned()
        }
    );
    assert_eq!(
        error_of(Reply::json(
            400,
            &error_body(400, "INVALID_ARGUMENT", json!([]))
        )),
        ProviderError::InvalidRequest {
            reason: "Gemini rejected it (invalid_argument)".to_owned()
        }
    );
    assert_eq!(
        error_of(Reply::json(503, &error_body(503, "UNAVAILABLE", json!([])))),
        ProviderError::Unavailable {
            reason: "Gemini had a server error or is overloaded (HTTP 503)".to_owned()
        }
    );
    // An unreadable error body still gives the error of its status.
    assert_eq!(
        error_of(Reply::json(400, "not json")),
        ProviderError::InvalidRequest {
            reason: "Gemini rejected it".to_owned()
        }
    );

    for reply in [
        Reply::json(400, &invalid_key),
        Reply::json(400, &error_body(400, "INVALID_ARGUMENT", json!([]))),
        Reply::json(503, &error_body(503, "UNAVAILABLE", json!([]))),
    ] {
        let error = error_of(reply).to_string();
        assert!(!error.contains("Secret"), "{error}");
        assert!(!error.contains(KEY), "{error}");
    }
}

#[test]
fn errors_during_the_stream_are_mapped() {
    let error = json!({ "error": { "code": 429, "status": "RESOURCE_EXHAUSTED", "message": "x" } })
        .to_string();
    let (result, pieces, _) = run_with(Reply::events(&[&part("Hel"), &error]), &text_request());
    assert_eq!(pieces, ["Hel"]);
    assert_eq!(
        result.unwrap_err(),
        ProviderError::RateLimited { retry_after: None }
    );

    let error =
        json!({ "error": { "code": 500, "status": "INTERNAL", "message": "Secret" } }).to_string();
    let (result, _, _) = run_with(Reply::events(&[&error]), &text_request());
    assert_eq!(
        result.unwrap_err(),
        ProviderError::Unavailable {
            reason: "Gemini could not complete the response (internal)".to_owned()
        }
    );
}

#[test]
fn broken_or_unexpected_responses_fail_clearly() {
    let unreadable = ProviderError::Unavailable {
        reason: "Gemini sent a response that cannot be read".to_owned(),
    };
    let (result, _, _) = run_with(Reply::events(&["not json"]), &text_request());
    assert_eq!(result.unwrap_err(), unreadable);
    // A successful response that is not a stream of events.
    assert_eq!(error_of(Reply::json(200, "{}")), unreadable);
    // Unknown fields and chunks without candidates are ignored.
    let (result, _, _) = run_with(
        Reply::events(&[
            "{\"modelVersion\":\"x\",\"somethingNew\":true}",
            &part("Hi"),
            &finish("", "STOP"),
        ]),
        &text_request(),
    );
    assert_eq!(result.unwrap().text, "Hi");
}

#[test]
fn models_are_listed_with_their_limits_and_only_text_models_are_kept() {
    let listed = |name: &str, methods: &[&str]| {
        json!({
            "name": format!("models/{name}"),
            "displayName": name,
            "inputTokenLimit": 1_048_576,
            "outputTokenLimit": 65_536,
            "supportedGenerationMethods": methods,
            "thinking": true,
        })
    };
    let generate = ["generateContent", "countTokens"];
    let first = json!({
        "models": [
            listed("gemini-test-flash", &generate),
            listed("gemini-embedding-test", &["embedContent"]),
            listed("gemini-test-flash-image", &generate),
            listed("gemini-test-flash-tts", &generate),
            listed("gemma-test-27b", &generate),
            listed("gemini-test-live", &["bidiGenerateContent"]),
            listed("Gemini-Upper", &generate),
        ],
        "nextPageToken": "page two/+=",
    })
    .to_string();
    let second = json!({
        "models": [
            listed("gemini-test-pro", &generate),
            { "name": "models/gemini-no-limits", "supportedGenerationMethods": generate },
        ],
    })
    .to_string();
    let server = TestServer::start(vec![Reply::json(200, &first), Reply::json(200, &second)]);
    let lister = Gemini::with_endpoint(server.url(), KEY.as_bytes(), Vec::new()).unwrap();
    let models = block_on(lister.list_models()).unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["gemini-test-flash", "gemini-test-pro"]);
    assert_eq!(models[0], model());

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/models?pageSize=1000");
    assert_eq!(
        requests[1].path,
        "/v1/models?pageSize=1000&pageToken=page+two%2F%2B%3D"
    );
    for request in &requests {
        assert_eq!(request.header("x-goog-api-key"), Some(KEY));
        assert!(!request.path.contains(KEY));
    }

    // An invalid key and an unreadable list fail clearly.
    let invalid_key = error_body(
        400,
        "INVALID_ARGUMENT",
        json!([{ "reason": "API_KEY_INVALID" }]),
    );
    let server = TestServer::start(vec![
        Reply::json(400, &invalid_key),
        Reply::json(200, "[1, 2]"),
    ]);
    let lister = Gemini::with_endpoint(server.url(), KEY.as_bytes(), Vec::new()).unwrap();
    assert_eq!(
        block_on(lister.list_models()).unwrap_err(),
        ProviderError::Authentication
    );
    assert_eq!(
        block_on(lister.list_models()).unwrap_err(),
        ProviderError::Unavailable {
            reason: "Gemini sent a response that cannot be read".to_owned()
        }
    );
}

#[test]
fn the_connection_test_retrieves_the_model_without_generating() {
    let found = json!({
        "name": format!("models/{MODEL}"),
        "inputTokenLimit": 1_048_576,
        "outputTokenLimit": 65_536,
        "supportedGenerationMethods": ["generateContent"],
    })
    .to_string();
    let other = json!({ "name": "models/gemini-other" }).to_string();
    let server = TestServer::start(vec![
        Reply::json(200, &found),
        Reply::json(200, &other),
        Reply::json(404, &error_body(404, "NOT_FOUND", json!([]))),
    ]);
    let checker = Gemini::with_endpoint(server.url(), KEY.as_bytes(), Vec::new()).unwrap();
    block_on(checker.check_connection(MODEL)).unwrap();
    assert!(matches!(
        block_on(checker.check_connection(MODEL)).unwrap_err(),
        ProviderError::Unavailable { .. }
    ));
    assert_eq!(
        block_on(checker.check_connection(MODEL)).unwrap_err(),
        ProviderError::UnknownModel {
            model: MODEL.to_owned()
        }
    );
    let requests = server.requests();
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, format!("/v1/models/{MODEL}"));
    assert_eq!(requests[0].header("x-goog-api-key"), Some(KEY));

    // Identifiers that do not fit into a URL path are refused unsent.
    for id in ["../files", "gemini-x?key=1", "Gemini", ""] {
        assert_eq!(
            block_on(checker.check_connection(id)).unwrap_err(),
            ProviderError::UnknownModel {
                model: id.to_owned()
            }
        );
    }
    assert_eq!(server.requests().len(), 3);
}

fn held_stream() -> Reply {
    Reply::Events {
        chunks: vec![format!("data: {}\n\n", part("Hel")).into_bytes()],
        hold: true,
    }
}

/// Waits until the server sees the client close the connection, while the
/// runtime still exists.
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
fn cancelling_or_dropping_a_request_closes_its_connection() {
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

    let server = TestServer::start(vec![held_stream()]);
    let provider = adapter(&server);
    block_on(async {
        use futures_util::StreamExt;
        let mut events = provider.start(&text_request());
        assert_eq!(
            events.next().await.unwrap().unwrap(),
            StreamEvent::TextDelta("Hel".to_owned())
        );
        assert!(!server.has_closed());
        drop(events);
        assert!(closed(&server).await);
    });
}

#[test]
fn nothing_is_sent_for_unknown_models_and_unreachable_servers_are_reported() {
    let server = TestServer::start(vec![]);
    let provider = adapter(&server);
    let request = ChatRequest {
        model: "gemini-unlisted".to_owned(),
        ..text_request()
    };
    let result = block_on(run(
        &provider,
        &request,
        Limits::default(),
        &Cancellation::new(),
        |_| {},
    ));
    assert!(matches!(
        result.unwrap_err(),
        ProviderError::UnknownModel { .. }
    ));
    assert!(server.requests().is_empty());

    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let provider = Gemini::with_endpoint(
        &format!("http://127.0.0.1:{port}/v1"),
        KEY.as_bytes(),
        vec![model()],
    )
    .unwrap();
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
}

#[test]
fn the_key_is_not_shown_and_invalid_keys_are_refused() {
    let server = TestServer::start(vec![]);
    let provider = adapter(&server);
    let debug = format!("{provider:?}");
    assert!(!debug.contains(KEY), "{debug}");
    for key in [&b""[..], b"AIza key", b"AIza\n"] {
        assert_eq!(
            Gemini::with_endpoint(server.url(), key, Vec::new()).unwrap_err(),
            ProviderError::Authentication
        );
    }
    // Plain HTTP is only used on this computer.
    assert!(matches!(
        Gemini::with_endpoint(
            "http://generativelanguage.googleapis.com/v1beta",
            b"k",
            Vec::new()
        )
        .unwrap_err(),
        ProviderError::InvalidRequest { .. }
    ));
}
