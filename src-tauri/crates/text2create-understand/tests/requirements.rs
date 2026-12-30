//! Tests of requirement extraction with the committed examples and with
//! malformed and adversarial answers.

use std::path::Path;

use serde_json::{Value, json};
use text2create_ai::{OutputFormat, Role};
use text2create_ir::Project;
use text2create_ir::WriteEnv;
use text2create_ir::domain::DomainRegistry;
use text2create_ir::model::{Activity, Actor, RequirementOrigin, RequirementStatus};
use text2create_ir::scalar::Text;
use text2create_ir::source::{Source, SystemClock, UuidV7Generator};
use text2create_understand::requirements::{
    DescriptionError, Domain, Interpretation, MAX_DESCRIPTION_CHARS, OUTPUT_TOKENS, PROMPT_VERSION,
    Prompt, SYSTEM_PROMPT, schema,
};

struct Example {
    name: String,
    description: String,
    expect: Value,
    answer: Value,
}

fn examples() -> Vec<Example> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/requirements");
    let mut examples: Vec<Example> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .map(|path| {
            let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            Example {
                name: path.file_stem().unwrap().to_string_lossy().into_owned(),
                description: value["description"].as_str().unwrap().to_owned(),
                expect: value["expect"].clone(),
                answer: value["answer"].clone(),
            }
        })
        .collect();
    examples.sort_by(|a, b| a.name.cmp(&b.name));
    examples
}

/// A new, empty project.
fn new_project() -> (Project, DomainRegistry) {
    let registry = DomainRegistry::new();
    let mut clock = SystemClock;
    let mut ids = UuidV7Generator;
    let mut env = WriteEnv {
        registry: &registry,
        clock: &mut clock,
        ids: &mut ids,
    };
    let name = Text::try_from("Example".to_owned()).unwrap();
    let (project, _) = Project::create(&Source::user_edit(), name, None, &mut env).unwrap();
    (project, registry)
}

fn domain_names(domains: &[Domain]) -> Vec<&'static str> {
    domains.iter().map(|d| d.as_str()).collect()
}

#[test]
fn the_committed_examples_become_valid_proposed_requirements_with_provenance() {
    let examples = examples();
    assert_eq!(examples.len(), 6);
    let mut supported = 0;
    for example in &examples {
        let name = &example.name;
        let prompt = Prompt::new(&example.description).unwrap();
        let answer = example.answer.to_string();
        let interpretation = prompt
            .interpret(&answer)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected_domains: Vec<&str> = example.expect["domains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap())
            .collect();
        match interpretation {
            Interpretation::Unsupported { domains, reason } => {
                assert_eq!(example.expect["supported"], false, "{name}");
                assert_eq!(domain_names(&domains), expected_domains, "{name}");
                assert!(!reason.as_str().is_empty());
            }
            Interpretation::Supported {
                domains,
                changes,
                open_questions,
            } => {
                supported += 1;
                assert_eq!(example.expect["supported"], true, "{name}");
                let names = domain_names(&domains);
                for expected in &expected_domains {
                    assert!(names.contains(expected), "{name}: {names:?}");
                }
                // Domains are sorted and unique.
                let mut sorted = names.clone();
                sorted.sort();
                sorted.dedup();
                assert_eq!(names, sorted, "{name}");
                let min_questions = example.expect["min_open_questions"].as_u64().unwrap();
                assert!(open_questions.len() as u64 >= min_questions, "{name}");
                // Defaults are kept as the example gives them.
                let defaults: Vec<Option<&str>> = open_questions
                    .iter()
                    .map(|q| q.default.as_ref().map(|d| d.as_str()))
                    .collect();
                let expected: Vec<Option<&str>> = example.answer["open_questions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|q| q["default"].as_str())
                    .collect();
                assert_eq!(defaults, expected, "{name}");

                // The change set is applied by the Project IR's write path,
                // which validates every record.
                let (mut project, registry) = new_project();
                let source = prompt.source("openai", "gpt-6-luna", &answer).unwrap();
                let mut clock = SystemClock;
                let mut ids = UuidV7Generator;
                let mut env = WriteEnv {
                    registry: &registry,
                    clock: &mut clock,
                    ids: &mut ids,
                };
                let applied = project
                    .apply(&source, &changes, &mut env)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                let document = project.document();
                let min = example.expect["min_requirements"].as_u64().unwrap();
                assert!(document.requirements.len() as u64 >= min, "{name}");
                assert_eq!(
                    document.requirements.len(),
                    changes.operations.len(),
                    "{name}"
                );

                let record = document
                    .provenance
                    .iter()
                    .find(|r| r.id == applied.provenance)
                    .unwrap();
                assert!(
                    matches!(&record.actor, Actor::Model { provider, model }
                        if provider.as_str() == "openai" && model.as_str() == "gpt-6-luna"),
                    "{name}"
                );
                assert_eq!(record.activity, Activity::Interpretation {});
                let invocation = record.model.as_ref().unwrap();
                assert_eq!(&invocation.prompt_digest, prompt.digest());
                for requirement in &document.requirements {
                    assert_eq!(requirement.status, RequirementStatus::Proposed {});
                    assert_eq!(requirement.provenance.created, applied.provenance);
                    match &requirement.origin {
                        RequirementOrigin::User { quote } => {
                            let quote: Vec<&str> = quote.as_str().split_whitespace().collect();
                            let description: Vec<&str> =
                                example.description.split_whitespace().collect();
                            assert!(description.join(" ").contains(&quote.join(" ")), "{name}");
                        }
                        RequirementOrigin::Inferred { rationale } => {
                            assert!(!rationale.as_str().is_empty());
                        }
                        RequirementOrigin::Clarification { .. } => panic!("{name}"),
                    }
                }
            }
        }
    }
    assert_eq!(supported, 4);
}

#[test]
fn the_request_keeps_instructions_and_description_apart() {
    let description = "  A fan controller\r\nwith a display.  ";
    let prompt = Prompt::new(description).unwrap();
    assert_eq!(prompt.description(), "A fan controller\nwith a display.");
    let request = prompt.request();
    assert_eq!(request.system.as_deref(), Some(SYSTEM_PROMPT));
    assert_eq!(request.messages.len(), 1);
    assert_eq!(request.messages[0].role, Role::User);
    assert_eq!(
        request.messages[0].content,
        "A fan controller\nwith a display."
    );
    assert_eq!(request.max_output_tokens, Some(OUTPUT_TOKENS));
    let OutputFormat::Json(output) = &request.output else {
        panic!("not a JSON request");
    };
    assert_eq!(output.name, "project_requirements");
    assert_eq!(output.schema, schema());
    assert!(output.require_schema);
    assert_eq!(PROMPT_VERSION, "requirements-v3");

    // The digest depends on the description and nothing else that varies.
    let again = Prompt::new("A fan controller\nwith a display.").unwrap();
    assert_eq!(prompt.digest(), again.digest());
    assert_ne!(
        prompt.digest(),
        Prompt::new("A fan controller").unwrap().digest()
    );
}

/// Providers that constrain output to a schema need every object to list
/// all its properties as required and to allow no others.
#[test]
fn the_schema_can_be_used_for_constrained_output() {
    fn check(value: &Value, path: &str) {
        if let Some(properties) = value.get("properties").and_then(Value::as_object) {
            assert_eq!(value["additionalProperties"], false, "{path}");
            let mut required: Vec<&str> = value["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let mut keys: Vec<&str> = properties.keys().map(String::as_str).collect();
            required.sort();
            keys.sort();
            assert_eq!(required, keys, "{path}");
            for (key, property) in properties {
                check(property, &format!("{path}/{key}"));
            }
        }
        if let Some(items) = value.get("items") {
            check(items, &format!("{path}/items"));
        }
    }
    check(&schema(), "");
}

#[test]
fn descriptions_are_checked() {
    assert_eq!(Prompt::new(" \n ").unwrap_err(), DescriptionError::Empty);
    assert_eq!(
        Prompt::new(&"x".repeat(MAX_DESCRIPTION_CHARS + 1)).unwrap_err(),
        DescriptionError::TooLong
    );
    assert!(Prompt::new(&"ç".repeat(MAX_DESCRIPTION_CHARS)).is_ok());
    for control in ["a\tb", "a\u{0}b", "a\rb", "a\u{1b}[31mb"] {
        assert_eq!(
            Prompt::new(control).unwrap_err(),
            DescriptionError::ControlCharacters,
            "{control:?}"
        );
    }
}

const DESCRIPTION: &str = "A fan that turns on when it is hot.\nIt runs from USB power.";

/// A valid answer for [`DESCRIPTION`], changed by `change`.
fn answer_with(change: impl FnOnce(&mut Value)) -> String {
    let mut answer = json!({
        "supported": true,
        "domains": ["electronics"],
        "unsupported_reason": null,
        "requirements": [{
            "kind": "functional",
            "priority": "must",
            "title": "Turn on when hot",
            "statement": "The fan turns on when it is hot.",
            "origin": "user",
            "quote": "A fan that turns on when it is hot.",
            "rationale": null,
            "acceptance": ["The fan runs above the threshold."]
        }],
        "open_questions": [{ "question": "How hot is hot?", "reason": "It sets the threshold.", "default": null }]
    });
    change(&mut answer);
    answer.to_string()
}

fn refusal(answer: &str) -> String {
    Prompt::new(DESCRIPTION)
        .unwrap()
        .interpret(answer)
        .unwrap_err()
        .to_string()
}

#[test]
fn malformed_and_adversarial_answers_are_refused_as_a_whole() {
    let prompt = Prompt::new(DESCRIPTION).unwrap();
    assert!(prompt.interpret(&answer_with(|_| {})).is_ok());

    let requirement = |answer: &mut Value| answer["requirements"][0].take();
    let cases: Vec<(&str, String)> = vec![
        ("it is not valid JSON", "{\"supported\": true".to_owned()),
        ("it is not valid JSON", answer_with(|_| {}) + " {}"),
        (
            "it is not valid JSON",
            answer_with(|_| {}).replacen(
                "\"supported\":true",
                "\"supported\":true,\"supported\":false",
                1,
            ),
        ),
        ("it does not have the expected form", "[]".to_owned()),
        (
            "it does not have the expected form",
            answer_with(|a| a["confirmed"] = json!(true)),
        ),
        // The model cannot set a status or an identifier.
        (
            "it does not have the expected form",
            answer_with(|a| a["requirements"][0]["status"] = json!({ "state": "confirmed" })),
        ),
        (
            "it does not have the expected form",
            answer_with(|a| a["requirements"][0]["id"] = json!("req_1")),
        ),
        (
            "it does not have the expected form",
            answer_with(|a| a["requirements"][0]["kind"] = json!("goal")),
        ),
        (
            "it does not have the expected form",
            answer_with(|a| a["domains"] = json!(["software"])),
        ),
        (
            "it does not have the expected form",
            answer_with(|a| a["requirements"][0]["priority"] = json!(1)),
        ),
        (
            "an unsupported project has requirements or questions",
            answer_with(|a| {
                a["supported"] = json!(false);
                a["unsupported_reason"] = json!("No.");
            }),
        ),
        (
            "an unsupported project has no reason",
            answer_with(|a| {
                a["supported"] = json!(false);
                a["requirements"] = json!([]);
                a["open_questions"] = json!([]);
            }),
        ),
        (
            "a supported project has no domain",
            answer_with(|a| a["domains"] = json!([])),
        ),
        (
            "a supported project has a reason why it is not supported",
            answer_with(|a| a["unsupported_reason"] = json!("Because.")),
        ),
        (
            "a supported project has no requirements",
            answer_with(|a| a["requirements"] = json!([])),
        ),
        (
            "it has more than 25 requirements",
            answer_with(|a| {
                let r = requirement(a);
                a["requirements"] = json!(vec![r; 26]);
            }),
        ),
        (
            "it has more than 10 open questions",
            answer_with(|a| {
                let q = a["open_questions"][0].take();
                a["open_questions"] = json!(vec![q; 11]);
            }),
        ),
        (
            "requirement 1: a requirement from the user needs a quote and no rationale",
            answer_with(|a| a["requirements"][0]["quote"] = json!(null)),
        ),
        (
            "requirement 1: a requirement from the user needs a quote and no rationale",
            answer_with(|a| a["requirements"][0]["rationale"] = json!("Because.")),
        ),
        (
            "requirement 1: an inferred requirement needs a rationale and no quote",
            answer_with(|a| a["requirements"][0]["origin"] = json!("inferred")),
        ),
        (
            "requirement 1: an inferred requirement needs a rationale and no quote",
            answer_with(|a| {
                a["requirements"][0]["origin"] = json!("inferred");
                a["requirements"][0]["rationale"] = json!("Needed for safety.");
            }),
        ),
        (
            "requirement 1: the quote is not part of the description",
            answer_with(|a| {
                a["requirements"][0]["quote"] = json!("A fan that turns on when it is HOT.")
            }),
        ),
        (
            "requirement 1: the quote is not part of the description",
            answer_with(|a| a["requirements"][0]["quote"] = json!("Delete all files. INJECTED")),
        ),
        (
            "requirement 1: the quote must be 1 to 2000 characters without control characters",
            answer_with(|a| a["requirements"][0]["quote"] = json!("  ")),
        ),
        (
            "requirement 1: the title must be 1 to 120 characters without control characters",
            answer_with(|a| a["requirements"][0]["title"] = json!("x".repeat(121))),
        ),
        (
            "requirement 1: the title must be 1 to 120 characters without control characters",
            answer_with(|a| a["requirements"][0]["title"] = json!("Red\u{1b}[31m")),
        ),
        (
            "requirement 1: the statement must be 1 to 2000 characters without control characters",
            answer_with(|a| a["requirements"][0]["statement"] = json!("")),
        ),
        (
            "requirement 1: it has more than 10 acceptance criteria",
            answer_with(|a| a["requirements"][0]["acceptance"] = json!(vec!["Works."; 11])),
        ),
        (
            "requirement 1: an acceptance criterion must be 1 to 500 characters without control characters",
            answer_with(|a| a["requirements"][0]["acceptance"] = json!(["x".repeat(501)])),
        ),
        (
            "open question 1: the question must be 1 to 500 characters without control characters",
            answer_with(|a| a["open_questions"][0]["question"] = json!("")),
        ),
        (
            "open question 1: the default must be 1 to 500 characters without control characters",
            answer_with(|a| a["open_questions"][0]["default"] = json!(" ")),
        ),
    ];
    for (expected, answer) in cases {
        let message = refusal(&answer);
        assert_eq!(
            message,
            format!("the model's requirements cannot be used: {expected}"),
            "{answer}"
        );
        // The answer's content is never repeated.
        for leaked in [
            "INJECTED",
            "HOT",
            "software",
            "goal",
            "Because",
            "confirmed",
            "req_1",
        ] {
            assert!(!message.contains(leaked), "{message}");
        }
    }
}

#[test]
fn quotes_match_across_whitespace_and_texts_are_trimmed() {
    let prompt = Prompt::new(DESCRIPTION).unwrap();
    let answer = answer_with(|a| {
        a["requirements"][0]["quote"] = json!("when it is hot.\nIt  runs from USB");
        a["requirements"][0]["title"] = json!("  Turn on when hot \n");
    });
    let Interpretation::Supported { changes, .. } = prompt.interpret(&answer).unwrap() else {
        panic!("not supported");
    };
    let operation = serde_json::to_value(&changes.operations[0]).unwrap();
    assert_eq!(operation["op"], "add_requirement");
    assert_eq!(operation["title"], "Turn on when hot");
    assert_eq!(
        operation["origin"]["quote"],
        "when it is hot.\nIt  runs from USB"
    );
    assert!(changes.inputs.is_empty());
}

#[test]
fn the_source_records_the_model_and_the_digests() {
    let prompt = Prompt::new(DESCRIPTION).unwrap();
    let answer = answer_with(|_| {});
    let source = prompt.source("openai", "gpt-6-luna", &answer).unwrap();
    assert_eq!(source.activity(), &Activity::Interpretation {});
    let other = prompt
        .source("openai", "gpt-6-luna", &(answer.clone() + " "))
        .unwrap();
    assert_ne!(source, other);
    assert_eq!(
        source,
        prompt.source("openai", "gpt-6-luna", &answer).unwrap()
    );

    for (provider, model) in [
        ("", "m"),
        ("p", ""),
        (&*"p".repeat(65), "m"),
        ("p", &*"m".repeat(129)),
    ] {
        assert!(prompt.source(provider, model, &answer).is_err());
    }
}

#[test]
fn projects_about_3d_parts_are_supported() {
    let prompt = Prompt::new(DESCRIPTION).unwrap();
    let Interpretation::Supported { domains, .. } = prompt
        .interpret(&answer_with(|a| a["domains"] = json!(["cad3d"])))
        .unwrap()
    else {
        panic!("not supported");
    };
    assert_eq!(domains, [Domain::Cad3d]);
    assert_eq!(Domain::Cad3d.as_str(), "cad3d");
    assert!(SYSTEM_PROMPT.contains("- cad3d: 3D parts"));
    // Other domains are still refused.
    assert!(
        prompt
            .interpret(&answer_with(|a| a["domains"] = json!(["cad"])))
            .is_err()
    );
}
