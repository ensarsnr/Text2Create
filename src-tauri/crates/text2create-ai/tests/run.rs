//! Tests of the provider interface with the scripted fake provider. Time is
//! paused, so time limits are reached deterministically.

use std::future::Future;
use std::time::Duration;

use serde::Deserialize;
use text2create_ai::fake::{FakeProvider, Step};
use text2create_ai::{
    Cancellation, Capability, ChatRequest, FinishReason, JsonOutput, Limits, Message,
    ModelDescriptor, OutputFormat, Provider, ProviderError, StreamEvent, StructuredOutput, Usage,
    check, run,
};
use tokio::time::Instant;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(future)
}

fn text_request(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.to_owned(),
        system: Some("You help to describe projects.".to_owned()),
        messages: vec![Message::user("A fan controller")],
        output: OutputFormat::Text,
        max_output_tokens: 1_000,
    }
}

fn json_request(model: &str, require_schema: bool) -> ChatRequest {
    ChatRequest {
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
        ..text_request(model)
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    title: String,
}

fn event(text: &str) -> Step {
    Step::Event(StreamEvent::TextDelta(text.to_owned()))
}

fn finished(reason: FinishReason) -> Step {
    Step::Event(StreamEvent::Finished {
        reason,
        usage: None,
    })
}

const LIMITS: Limits = Limits {
    total: Duration::from_secs(60),
    idle: Duration::from_secs(10),
};

/// Runs a request and returns the result with the pieces of text passed on.
fn run_collect(
    provider: &FakeProvider,
    request: &ChatRequest,
    limits: Limits,
    cancel: &Cancellation,
) -> (Result<text2create_ai::Response, ProviderError>, Vec<String>) {
    let mut pieces = Vec::new();
    let result = block_on(run(provider, request, limits, cancel, |t| {
        pieces.push(t.to_owned())
    }));
    (result, pieces)
}

#[test]
fn text_is_passed_on_as_it_arrives_and_returned_complete() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push_text(["Hel", "lo"]);
    let request = text_request("m");
    let (result, pieces) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
    let response = result.unwrap();
    assert_eq!(pieces, ["Hel", "lo"]);
    assert_eq!(response.text, "Hello");
    assert_eq!(response.model, "m");
    assert_eq!(response.finish, FinishReason::Completed);
    assert_eq!(
        response.usage,
        Some(Usage {
            input_tokens: 10,
            output_tokens: 2
        })
    );
    assert_eq!(provider.requests(), [request]);
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn a_provider_can_be_used_as_a_trait_object() {
    let fake = FakeProvider::new(vec![FakeProvider::model("m")]);
    fake.push_text(["ok"]);
    let provider: Box<dyn Provider> = Box::new(fake);
    assert_eq!(provider.name(), "Fake");
    let response = block_on(run(
        provider.as_ref(),
        &text_request("m"),
        LIMITS,
        &Cancellation::new(),
        |_| {},
    ))
    .unwrap();
    assert_eq!(response.text, "ok");
}

#[test]
fn structured_output_is_parsed_strictly() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    let request = json_request("m", true);
    let parse = |pieces: &[&str]| {
        provider.push_text(pieces.iter().copied());
        let (result, _) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
        result.unwrap().json::<Summary>()
    };

    assert_eq!(
        parse(&["{\"title\":", " \"Fan controller\"}"]),
        Ok(Summary {
            title: "Fan controller".to_owned()
        })
    );
    for malformed in [
        &["{\"title\": \"Fan"][..],
        &["Here is the JSON: {\"title\": \"Fan\"}"],
        &["{\"title\": \"Fan\", \"extra\": 1}"],
        &["{\"title\": 7}"],
        &["{}"],
        &[""],
    ] {
        match parse(malformed) {
            Err(ProviderError::InvalidOutput { reason }) => {
                assert!(reason.contains("not the expected JSON"), "{reason}")
            }
            other => panic!("{malformed:?} gave {other:?}"),
        }
    }
}

#[test]
fn output_that_was_cut_off_or_refused_is_not_parsed() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push([
        event("{\"title\": \"Fan\"}"),
        finished(FinishReason::OutputLimit),
    ]);
    provider.push([finished(FinishReason::Refused)]);
    let request = json_request("m", false);

    let (result, _) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
    let response = result.unwrap();
    assert_eq!(response.finish, FinishReason::OutputLimit);
    match response.json::<Summary>() {
        Err(ProviderError::InvalidOutput { reason }) => assert!(reason.contains("cut off")),
        other => panic!("{other:?}"),
    }
    let (result, _) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
    assert_eq!(
        result.unwrap().json::<Summary>(),
        Err(ProviderError::Refused)
    );
}

#[test]
fn missing_capabilities_and_invalid_requests_fail_before_anything_is_sent() {
    let text_only = ModelDescriptor {
        structured_output: StructuredOutput::None,
        ..FakeProvider::model("text-only")
    };
    let json_mode = ModelDescriptor {
        structured_output: StructuredOutput::JsonObject,
        max_output_tokens: 500,
        ..FakeProvider::model("json-mode")
    };
    let provider = FakeProvider::new(vec![text_only, json_mode]);
    let refused = |request: ChatRequest| {
        let (result, _) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
        result.unwrap_err()
    };
    let small = |mut request: ChatRequest| {
        request.max_output_tokens = 500;
        request
    };

    assert_eq!(
        refused(json_request("text-only", false)),
        ProviderError::Unsupported {
            model: "text-only".to_owned(),
            capability: Capability::JsonOutput
        }
    );
    let error = refused(small(json_request("json-mode", true)));
    assert_eq!(
        error,
        ProviderError::Unsupported {
            model: "json-mode".to_owned(),
            capability: Capability::JsonSchema
        }
    );
    assert_eq!(
        error.to_string(),
        "the model `json-mode` does not support output constrained to a JSON schema"
    );
    assert_eq!(
        refused(text_request("missing")),
        ProviderError::UnknownModel {
            model: "missing".to_owned()
        }
    );
    let mut ends_with_the_model = text_request("text-only");
    ends_with_the_model
        .messages
        .push(Message::assistant("Which fan?"));
    assert!(matches!(
        refused(ends_with_the_model),
        ProviderError::InvalidRequest { .. }
    ));
    let mut empty = text_request("text-only");
    empty.messages.clear();
    assert!(matches!(
        refused(empty),
        ProviderError::InvalidRequest { .. }
    ));
    for tokens in [0, 501] {
        let mut request = text_request("json-mode");
        request.max_output_tokens = tokens;
        match refused(request) {
            ProviderError::InvalidRequest { reason } => {
                assert!(reason.contains("between 1 and 500"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
    }
    let mut not_an_object = small(json_request("json-mode", false));
    if let OutputFormat::Json(json) = &mut not_an_object.output {
        json.schema = serde_json::json!("object");
    }
    assert!(matches!(
        refused(not_an_object),
        ProviderError::InvalidRequest { .. }
    ));
    assert!(provider.requests().is_empty());

    // Valid JSON without schema enforcement is enough when the request does
    // not require the schema; the output is validated either way.
    let request = small(json_request("json-mode", false));
    assert_eq!(check(provider.models(), &request).unwrap().id, "json-mode");
}

#[test]
fn a_cancelled_request_is_not_started() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push_text(["never"]);
    let cancel = Cancellation::new();
    cancel.cancel();
    let (result, _) = run_collect(&provider, &text_request("m"), LIMITS, &cancel);
    assert_eq!(result, Err(ProviderError::Cancelled));
    assert!(provider.requests().is_empty());
}

#[test]
fn cancelling_stops_a_running_request_and_drops_its_response() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push([event("first"), Step::Hang]);
    let cancel = Cancellation::new();
    let mut pieces = Vec::new();
    let result = block_on(run(&provider, &text_request("m"), LIMITS, &cancel, |t| {
        pieces.push(t.to_owned());
        cancel.cancel();
    }));
    assert_eq!(result, Err(ProviderError::Cancelled));
    assert_eq!(pieces, ["first"]);
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn cancelling_from_another_task_stops_a_request_that_waits() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push([Step::Hang]);
    let cancel = Cancellation::new();
    let (result, waited) = block_on(async {
        let start = Instant::now();
        let other = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            other.cancel();
        });
        let result = run(&provider, &text_request("m"), LIMITS, &cancel, |_| {}).await;
        (result, start.elapsed())
    });
    assert_eq!(result, Err(ProviderError::Cancelled));
    assert_eq!(waited, Duration::from_secs(3));
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn a_provider_that_stops_sending_reaches_the_idle_limit() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    // No first event, and a pause after one.
    provider.push([Step::Hang]);
    provider.push([
        event("a"),
        Step::Wait(Duration::from_secs(11)),
        finished(FinishReason::Completed),
    ]);
    for _ in 0..2 {
        let (result, waited) = block_on(async {
            let start = Instant::now();
            let result = run(
                &provider,
                &text_request("m"),
                LIMITS,
                &Cancellation::new(),
                |_| {},
            )
            .await;
            (result, start.elapsed())
        });
        assert_eq!(result, Err(ProviderError::TimedOut { after: LIMITS.idle }));
        assert_eq!(waited, LIMITS.idle);
        assert_eq!(provider.open_responses(), 0);
    }
}

#[test]
fn a_response_that_takes_too_long_reaches_the_total_limit() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    // An event every 8 seconds keeps the request below the idle limit.
    provider.push((0..20).flat_map(|_| [Step::Wait(Duration::from_secs(8)), event("x")]));
    let (result, waited) = block_on(async {
        let start = Instant::now();
        let result = run(
            &provider,
            &text_request("m"),
            LIMITS,
            &Cancellation::new(),
            |_| {},
        )
        .await;
        (result, start.elapsed())
    });
    let error = result.unwrap_err();
    assert_eq!(
        error,
        ProviderError::TimedOut {
            after: LIMITS.total
        }
    );
    assert_eq!(
        error.to_string(),
        "the model did not respond within 60 seconds"
    );
    assert!(error.is_retryable());
    assert_eq!(waited, LIMITS.total);
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn provider_errors_and_incomplete_responses_are_reported() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    let rate_limited = ProviderError::RateLimited {
        retry_after: Some(Duration::from_secs(30)),
    };
    provider.push([event("a"), Step::Fail(rate_limited.clone()), event("b")]);
    provider.push([Step::Fail(ProviderError::Authentication)]);
    provider.push([event("a")]);
    let request = text_request("m");
    let error = |provider: &FakeProvider| {
        let (result, _) = run_collect(provider, &request, LIMITS, &Cancellation::new());
        result.unwrap_err()
    };

    let first = error(&provider);
    assert_eq!(first, rate_limited);
    assert_eq!(
        first.to_string(),
        "the provider limits requests at the moment; try again in 30 seconds"
    );
    assert!(first.is_retryable());
    let second = error(&provider);
    assert_eq!(second, ProviderError::Authentication);
    assert!(!second.is_retryable());
    match error(&provider) {
        ProviderError::Unavailable { reason } => assert!(reason.contains("ended before")),
        other => panic!("{other:?}"),
    }
    // Without a scripted response the fake provider is unavailable.
    assert!(matches!(
        error(&provider),
        ProviderError::Unavailable { .. }
    ));
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn events_after_the_end_are_ignored() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    provider.push([event("a"), finished(FinishReason::Completed), event("b")]);
    let (result, pieces) = run_collect(&provider, &text_request("m"), LIMITS, &Cancellation::new());
    assert_eq!(result.unwrap().text, "a");
    assert_eq!(pieces, ["a"]);
}

#[test]
fn output_far_beyond_its_token_limit_is_stopped() {
    let provider = FakeProvider::new(vec![FakeProvider::model("m")]);
    let mut request = text_request("m");
    request.max_output_tokens = 1;
    let limit = text2create_ai::MAX_OUTPUT_BYTES_PER_TOKEN;
    provider.push_text(["x".repeat(limit).as_str()]);
    provider.push([event(&"x".repeat(limit)), event("x"), Step::Hang]);
    let (result, _) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
    assert_eq!(result.unwrap().text.len(), limit);
    let (result, pieces) = run_collect(&provider, &request, LIMITS, &Cancellation::new());
    assert!(matches!(result, Err(ProviderError::InvalidOutput { .. })));
    assert_eq!(pieces.len(), 1);
    assert_eq!(provider.open_responses(), 0);
}

#[test]
fn clones_of_a_cancellation_share_it() {
    let cancel = Cancellation::new();
    let clone = cancel.clone();
    assert!(!cancel.is_cancelled());
    block_on(async {
        let waiter = tokio::spawn({
            let cancel = cancel.clone();
            async move { cancel.cancelled().await }
        });
        tokio::task::yield_now().await;
        clone.cancel();
        waiter.await.unwrap();
    });
    assert!(cancel.is_cancelled());
    // Waiting for a cancellation that already happened completes at once.
    block_on(cancel.cancelled());
}
