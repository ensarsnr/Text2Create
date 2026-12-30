//! Tests of the Ollama adapter against a local server with responses in
//! the form of Ollama's API. They need no Ollama installation.

use std::future::Future;
use std::net::TcpListener;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use text2create_ai::{
    Cancellation, ChatRequest, FinishReason, JsonOutput, Limits, Message, ModelDescriptor,
    OutputFormat, Provider, ProviderError, Response, StreamEvent, StructuredOutput, Usage, run,
};
use text2create_providers::ollama::{self, MAX_CONTEXT_TOKENS, Ollama};
use text2create_providers::test_server::{Reply, TestServer};

const MODEL: &str = "llama3.2:latest";

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn descriptor() -> ModelDescriptor {
    ModelDescriptor {
        id: MODEL.to_owned(),
        context_tokens: 8_192,
        max_output_tokens: 4_096,
        structured_output: StructuredOutput::JsonSchema,
        tool_calling: true,
        streaming: true,
    }
}

fn adapter(server: &TestServer) -> Ollama {
    Ollama::with_endpoint(server.url(), vec![descriptor()]).unwrap()
}

/// An address on this computer where nothing listens.
fn closed_port() -> String {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    format!("http://127.0.0.1:{port}")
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

fn chunk(text: &str) -> String {
    json!({
        "model": MODEL,
        "created_at": "2026-12-24T10:00:00.000Z",
        "message": { "role": "assistant", "content": text, "images": null },
        "done": false,
    })
    .to_string()
}

fn done(reason: &str) -> String {
    json!({
        "model": MODEL,
        "created_at": "2026-12-24T10:00:01.000Z",
        "message": { "role": "assistant", "content": "" },
        "done": true,
        "done_reason": reason,
        "total_duration": 4_935_886_791u64,
        "load_duration": 534_986_708u64,
        "prompt_eval_count": 26,
        "prompt_eval_duration": 107_345_000u64,
        "eval_count": 3,
        "eval_duration": 4_289_432_000u64,
    })
    .to_string()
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

#[test]
fn text_is_streamed_and_the_request_follows_the_chat_api() {
    let reply = Reply::Lines {
        chunks: vec![
            format!("{}\n", chunk("Hel")).into_bytes(),
            // A line split across two chunks.
            chunk("lo").as_bytes()[..20].to_vec(),
            format!("{}\n\n", &chunk("lo")[20..]).into_bytes(),
            format!("{}\n", done("stop")).into_bytes(),
        ],
        hold: false,
    };
    let (result, pieces, server) = run_with(reply, &text_request());
    let response = result.unwrap();
    assert_eq!(response.text, "Hello");
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(response.finish, FinishReason::Completed);
    assert_eq!(
        response.usage,
        Some(Usage {
            input_tokens: 26,
            output_tokens: 3
        })
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/api/chat");
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.header("authorization"), None);
    assert_eq!(
        request.json(),
        json!({
            "model": MODEL,
            "messages": [
                { "role": "system", "content": "Answer briefly." },
                { "role": "user", "content": "Hi" },
                { "role": "assistant", "content": "Hello." },
                { "role": "user", "content": "Say hello." },
            ],
            "stream": true,
            "options": { "num_predict": 500, "num_ctx": 8_192 },
        })
    );
}

#[test]
fn structured_output_sends_the_schema_and_is_parsed() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Greeting {
        text: String,
    }
    let reply = Reply::lines(&[&chunk("{\"text\":"), &chunk("\"hi\"}"), &done("stop")]);
    let request = json_request();
    let (result, _, server) = run_with(reply, &request);
    let greeting: Greeting = result.unwrap().json().unwrap();
    assert_eq!(
        greeting,
        Greeting {
            text: "hi".to_owned()
        }
    );
    let OutputFormat::Json(output) = &request.output else {
        unreachable!()
    };
    assert_eq!(server.requests()[0].json()["format"], output.schema);
}

#[test]
fn the_reason_a_model_stopped_is_reported() {
    let (result, _, _) = run_with(
        Reply::lines(&[&chunk("{\"te"), &done("length")]),
        &json_request(),
    );
    let response = result.unwrap();
    assert_eq!(response.finish, FinishReason::OutputLimit);
    // Output that was cut off is not used as JSON.
    assert!(response.json::<serde_json::Value>().is_err());

    // Text on the last line comes before the end.
    let last = json!({
        "message": { "role": "assistant", "content": "Hi" },
        "done": true,
        "done_reason": "stop",
    })
    .to_string();
    let (result, pieces, _) = run_with(Reply::lines(&[&last]), &text_request());
    assert_eq!(result.unwrap().text, "Hi");
    assert_eq!(pieces, ["Hi"]);

    // A final line without a reason or usage completes the answer.
    let (result, _, _) = run_with(
        Reply::lines(&[&chunk("Hi"), r#"{"done":true}"#]),
        &text_request(),
    );
    let response = result.unwrap();
    assert_eq!(response.finish, FinishReason::Completed);
    assert_eq!(response.usage, None);

    // Another reason means the model did not finish.
    assert!(matches!(
        error_of(Reply::lines(&[&chunk("Hi"), &done("unload")])),
        ProviderError::InvalidOutput { .. }
    ));
}

#[test]
fn ollama_errors_are_mapped_without_its_messages() {
    let secret = "model requires more system memory (12.5 GiB) than is available /Users/someone";

    // An error in the stream.
    let error = error_of(Reply::lines(&[
        &chunk("Hi"),
        &json!({ "error": secret }).to_string(),
    ]));
    assert!(matches!(error, ProviderError::Unavailable { .. }));
    assert!(!error.to_string().contains("GiB"), "{error}");

    // A model that is not installed.
    let error = error_of(Reply::json(
        404,
        &json!({ "error": format!("model '{MODEL}' not found") }).to_string(),
    ));
    assert_eq!(
        error,
        ProviderError::UnknownModel {
            model: MODEL.to_owned()
        }
    );

    // A model that cannot be loaded.
    let error = error_of(Reply::json(500, &json!({ "error": secret }).to_string()));
    let ProviderError::Unavailable { reason } = &error else {
        panic!("{error:?}");
    };
    assert!(
        reason.contains("HTTP 500") && reason.contains("memory"),
        "{reason}"
    );
    assert!(!reason.contains("GiB"), "{reason}");

    let error = error_of(Reply::json(400, &json!({ "error": secret }).to_string()));
    assert!(matches!(error, ProviderError::InvalidRequest { .. }));
    assert!(!error.to_string().contains("GiB"), "{error}");

    // A line that is not JSON, and a server that does not answer like
    // Ollama.
    assert!(matches!(
        error_of(Reply::lines(&["not json"])),
        ProviderError::Unavailable { .. }
    ));
    let error = error_of(Reply::Full {
        status: 200,
        headers: vec![("content-type".to_owned(), "text/html".to_owned())],
        body: b"<html></html>".to_vec(),
    });
    assert!(
        error.to_string().contains("does not answer like Ollama"),
        "{error}"
    );

    // A response that ends without its last line.
    let error = error_of(Reply::lines(&[&chunk("Hi")]));
    assert_eq!(
        error,
        ProviderError::Unavailable {
            reason: "the response ended before it was complete".to_owned()
        }
    );
}

#[test]
fn a_line_that_is_too_long_stops_the_response() {
    let long = format!("{{\"padding\":\"{}\"", "x".repeat(1024 * 1024 + 10));
    let error = error_of(Reply::Lines {
        chunks: vec![long.into_bytes()],
        hold: false,
    });
    assert!(
        matches!(error, ProviderError::InvalidOutput { .. }),
        "{error:?}"
    );
}

#[test]
fn a_stopped_ollama_gives_an_actionable_error() {
    let endpoint = closed_port();
    let provider = Ollama::with_endpoint(&endpoint, vec![descriptor()]).unwrap();
    let expected = ProviderError::Unavailable {
        reason: format!(
            "Ollama is not running at {endpoint}; start the Ollama app or run `ollama serve`, \
             then try again"
        ),
    };
    let result = block_on(run(
        &provider,
        &text_request(),
        Limits::default(),
        &Cancellation::new(),
        |_| {},
    ));
    assert_eq!(result.unwrap_err(), expected);
    assert_eq!(block_on(provider.list_models()).unwrap_err(), expected);
    assert_eq!(
        block_on(provider.check_connection(MODEL)).unwrap_err(),
        expected
    );
}

fn show(architecture: &str, context: Option<u64>, capabilities: Option<&[&str]>) -> Reply {
    let mut info = json!({
        "general.architecture": architecture,
        "general.parameter_count": 3_212_749_888u64,
    });
    if let Some(context) = context {
        info[format!("{architecture}.context_length")] = json!(context);
    }
    let mut body = json!({
        "modelfile": "# Modelfile",
        "parameters": "stop \"<|eot_id|>\"",
        "template": "{{ .Prompt }}",
        "license": "LICENSE TEXT",
        "details": { "format": "gguf", "family": architecture },
        "model_info": info,
    });
    if let Some(capabilities) = capabilities {
        body["capabilities"] = json!(capabilities);
    }
    Reply::json(200, &body.to_string())
}

#[test]
fn installed_chat_models_are_listed_with_their_limits() {
    let tags = json!({
        "models": [
            { "name": "llama3.2:latest", "model": "llama3.2:latest", "size": 2_019_393_189u64,
              "digest": "a80c4f17", "details": { "family": "llama" } },
            { "name": "qwen3:8b", "model": "qwen3:8b" },
            { "name": "nomic-embed-text:latest", "model": "nomic-embed-text:latest" },
            { "name": "broken:latest", "model": "broken:latest" },
            { "name": "old:latest", "model": "old:latest" },
        ],
    });
    let server = TestServer::start(vec![
        Reply::json(200, &tags.to_string()),
        show("llama", Some(131_072), Some(&["completion", "tools"])),
        show("qwen3", Some(8_192), Some(&["completion", "thinking"])),
        show("nomic-bert", Some(2_048), Some(&["embedding"])),
        Reply::json(404, r#"{"error":"not found"}"#),
        // An older Ollama without capabilities or a context length.
        show("gemma", None, None),
    ]);
    let provider = Ollama::with_endpoint(server.url(), Vec::new()).unwrap();
    let models = block_on(provider.list_models()).unwrap();
    assert_eq!(
        models,
        [
            ModelDescriptor {
                id: "llama3.2:latest".to_owned(),
                context_tokens: MAX_CONTEXT_TOKENS,
                max_output_tokens: 8_192,
                structured_output: StructuredOutput::JsonSchema,
                tool_calling: true,
                streaming: true,
            },
            ModelDescriptor {
                id: "qwen3:8b".to_owned(),
                context_tokens: 8_192,
                max_output_tokens: 4_096,
                structured_output: StructuredOutput::JsonSchema,
                tool_calling: false,
                streaming: true,
            },
            ModelDescriptor {
                id: "old:latest".to_owned(),
                context_tokens: 4_096,
                max_output_tokens: 2_048,
                structured_output: StructuredOutput::JsonSchema,
                tool_calling: false,
                streaming: true,
            },
        ]
    );
    let requests = server.requests();
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/api/tags");
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].path, "/v1/api/show");
    assert_eq!(requests[1].json(), json!({ "model": "llama3.2:latest" }));
    assert_eq!(requests.len(), 6);
}

#[test]
fn an_unreadable_list_fails_and_an_empty_list_is_empty() {
    let server = TestServer::start(vec![Reply::json(200, "[]")]);
    let provider = Ollama::with_endpoint(server.url(), Vec::new()).unwrap();
    let error = block_on(provider.list_models()).unwrap_err();
    assert!(
        error.to_string().contains("does not answer like Ollama"),
        "{error}"
    );

    let server = TestServer::start(vec![Reply::json(404, "404 page not found")]);
    let provider = Ollama::with_endpoint(server.url(), Vec::new()).unwrap();
    let error = block_on(provider.list_models()).unwrap_err();
    assert!(
        error.to_string().contains("does not answer like Ollama"),
        "{error}"
    );

    let server = TestServer::start(vec![Reply::json(200, r#"{"models":[]}"#)]);
    let provider = Ollama::with_endpoint(server.url(), Vec::new()).unwrap();
    assert_eq!(block_on(provider.list_models()).unwrap(), []);
}

#[test]
fn the_connection_check_reads_the_model_description() {
    let server = TestServer::start(vec![
        show("llama", Some(131_072), Some(&["completion"])),
        Reply::json(404, r#"{"error":"model 'missing' not found"}"#),
        show("nomic-bert", Some(2_048), Some(&["embedding"])),
    ]);
    let provider = Ollama::with_endpoint(server.url(), Vec::new()).unwrap();
    assert_eq!(block_on(provider.check_connection(MODEL)), Ok(()));
    for model in ["missing", "nomic-embed-text"] {
        assert_eq!(
            block_on(provider.check_connection(model)),
            Err(ProviderError::UnknownModel {
                model: model.to_owned()
            })
        );
    }
    assert_eq!(server.requests()[0].json(), json!({ "model": MODEL }));
}

#[test]
fn plain_http_is_accepted_only_on_this_computer_and_in_tailscale() {
    for endpoint in [
        "http://192.168.1.20:11434",
        "http://10.0.0.2:11434",
        "http://example.com",
        "http://home.example.com:11434",
        "ftp://100.101.102.103",
    ] {
        assert!(
            matches!(
                Ollama::with_endpoint(endpoint, Vec::new()),
                Err(ProviderError::InvalidRequest { .. })
            ),
            "{endpoint}"
        );
        assert!(ollama::check_endpoint(endpoint).is_err(), "{endpoint}");
    }
    for endpoint in [
        "http://localhost:11434",
        "http://100.101.102.103:11434",
        "http://home-mac.tail1234.ts.net:11434",
        "https://ollama.example.com",
    ] {
        Ollama::with_endpoint(endpoint, Vec::new()).unwrap();
    }
    assert_eq!(
        ollama::check_endpoint(" http://100.101.102.103:11434/ ").unwrap(),
        "http://100.101.102.103:11434"
    );
    assert_eq!(ollama::ENDPOINT, "http://127.0.0.1:11434");
    Ollama::new(Vec::new()).unwrap();
}

#[test]
fn requests_are_checked_against_the_listed_model_before_sending() {
    let server = TestServer::start(Vec::new());
    let provider = adapter(&server);
    let unknown = ChatRequest {
        model: "other:latest".to_owned(),
        ..text_request()
    };
    let too_long = ChatRequest {
        max_output_tokens: 4_097,
        ..text_request()
    };
    for request in [unknown, too_long] {
        let result = block_on(run(
            &provider,
            &request,
            Limits::default(),
            &Cancellation::new(),
            |_| {},
        ));
        assert!(result.is_err());
    }
    assert!(server.requests().is_empty());
    assert_eq!(provider.name(), "Ollama");
    assert_eq!(provider.models(), [descriptor()]);
}

/// Waits until the server sees the client close the connection.
async fn closed(server: &TestServer) -> bool {
    for _ in 0..500 {
        if server.has_closed() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

fn held_stream() -> Reply {
    Reply::Lines {
        chunks: vec![format!("{}\n", chunk("Hel")).into_bytes()],
        hold: true,
    }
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
