//! Requirement extraction for the open project (#20, ADR-0024).
//!
//! `extract_requirements` sends the user's description of a project to the
//! model chosen in the AI settings, validates the answer with
//! `text2create-understand`, and adds the requirements it finds to the open
//! project as `proposed` records, attributed to the model. The user confirms
//! or rejects them later. A project outside the supported domains gets an
//! explicit "not supported yet" and no changes.
//!
//! The request runs like any AI request (ADR-0023): with its identifier it
//! can be cancelled with `cancel_ai_request`, and its events are sent on the
//! channel. The project is checked before the request is sent, and again
//! before the requirements are added: if another project was opened in the
//! meantime, nothing is changed.

use serde::Serialize;
use tauri::ipc::Channel;
use text2create_ai::Limits;
use text2create_ai::service::ErrorKind;
use text2create_understand::requirements::{Domain, Interpretation, OUTPUT_TOKENS, Prompt};

use crate::ai_requests::{AiEvent, AiFailure, RunningRequests, run_request};
use crate::ai_settings::AiSettingsState;
use crate::projects::{ProjectState, ProjectView};

/// The result of an extraction.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ExtractionView {
    /// Requirements were added to the project.
    Supported {
        domains: Vec<&'static str>,
        /// The number of requirements added.
        added: usize,
        /// Missing or unclear information, most important first. Not stored
        /// in the project.
        open_questions: Vec<QuestionView>,
        /// The project with the new requirements.
        project: Box<ProjectView>,
    },
    /// The project is not supported yet; nothing was added.
    Unsupported {
        domains: Vec<&'static str>,
        reason: String,
    },
}

#[derive(Debug, PartialEq, Serialize)]
pub struct QuestionView {
    pub question: String,
    pub reason: String,
}

fn domains(domains: &[Domain]) -> Vec<&'static str> {
    domains.iter().map(|d| d.as_str()).collect()
}

fn project_failure(message: String) -> AiFailure {
    AiFailure::new("project", message)
}

/// Extracts requirements from `description` with the chosen model and adds
/// them to the project `project`, which must be open.
// The managed states of the command are passed one by one, as Tauri gives
// them, so that tests can call this without Tauri.
#[allow(clippy::too_many_arguments)]
pub async fn extract(
    settings: &AiSettingsState,
    projects: &ProjectState,
    running: &RunningRequests,
    id: &str,
    project: &str,
    description: &str,
    limits: Limits,
    send: impl FnMut(AiEvent) -> bool,
) -> Result<ExtractionView, AiFailure> {
    let prompt = Prompt::new(description).map_err(|e| {
        AiFailure::new(
            ErrorKind::InvalidRequest.as_str(),
            format!("The description cannot be used: {e}."),
        )
    })?;
    let lock_projects = || {
        projects
            .lock()
            .map_err(|_| project_failure("The projects are unavailable.".to_owned()))
    };
    lock_projects()?
        .check_changeable(project)
        .map_err(project_failure)?;

    let mut request = prompt.request();
    let chosen = settings
        .lock()
        .map_err(|_| AiFailure::new("unavailable", "The settings are unavailable.".to_owned()))?
        .chosen_model();
    if let Some(model) = chosen {
        request.max_output_tokens = Some(OUTPUT_TOKENS.min(model.max_output_tokens));
    }
    let response = run_request(settings, running, id, request, limits, send).await?;

    let interpretation = prompt.interpret(&response.text).map_err(|e| {
        AiFailure::new(
            ErrorKind::InvalidOutput.as_str(),
            format!("The AI request failed: {e}."),
        )
    })?;
    match interpretation {
        Interpretation::Unsupported {
            domains: touched,
            reason,
        } => Ok(ExtractionView::Unsupported {
            domains: domains(&touched),
            reason: reason.into(),
        }),
        Interpretation::Supported {
            domains: needed,
            changes,
            open_questions,
        } => {
            let source = prompt
                .source(response.provider, &response.model, &response.text)
                .map_err(|e| {
                    AiFailure::new(
                        ErrorKind::InvalidOutput.as_str(),
                        format!("The AI request failed: {e}."),
                    )
                })?;
            let view = lock_projects()?
                .apply_interpretation(project, &source, &changes)
                .map_err(|e| project_failure(format!("The requirements were not added: {e}")))?;
            Ok(ExtractionView::Supported {
                domains: domains(&needed),
                added: changes.operations.len(),
                open_questions: open_questions
                    .into_iter()
                    .map(|q| QuestionView {
                        question: q.question.into(),
                        reason: q.reason.into(),
                    })
                    .collect(),
                project: Box::new(view),
            })
        }
    }
}

/// Extracts requirements from the user's description of the open project
/// `project` and adds them as proposed requirements. Returns the outcome,
/// or an [`AiFailure`].
#[tauri::command]
pub async fn extract_requirements(
    settings: tauri::State<'_, AiSettingsState>,
    projects: tauri::State<'_, ProjectState>,
    running: tauri::State<'_, RunningRequests>,
    id: String,
    project: String,
    description: String,
    events: Channel<AiEvent>,
) -> Result<ExtractionView, AiFailure> {
    extract(
        &settings,
        &projects,
        &running,
        &id,
        &project,
        &description,
        Limits::default(),
        |event| events.send(event).is_ok(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use text2create_ai::fake::{FakeProvider, Step};
    use text2create_ai::service::{KeyRequirement, ProviderRegistration, Registry};
    use text2create_ai::{ModelDescriptor, OutputFormat, StreamEvent, StructuredOutput};
    use text2create_ir::model::{Actor, RequirementStatus};
    use text2create_understand::requirements::PROMPT_VERSION;

    use super::*;
    use crate::ai_settings::AiSettingsService;
    use crate::ai_settings::tests::TempDir;
    use crate::projects::ProjectService;
    use crate::secrets::ApiKey;
    use crate::secrets::memory::MemoryStore;

    const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";
    const DESCRIPTION: &str = "An ESP32 that turns on a 12 V fan when the greenhouse is too warm.";

    const LIMITS: Limits = Limits {
        total: Duration::from_secs(30),
        idle: Duration::from_secs(10),
    };

    struct Setup {
        settings: AiSettingsState,
        projects: ProjectState,
        running: RunningRequests,
        fake: Arc<FakeProvider>,
        project: String,
        _dirs: (TempDir, TempDir),
    }

    fn model(structured_output: StructuredOutput, max_output_tokens: u32) -> ModelDescriptor {
        ModelDescriptor {
            structured_output,
            max_output_tokens,
            ..FakeProvider::model("cloud-model")
        }
    }

    /// A fake provider with the chosen model, a stored key, and an open
    /// project.
    fn setup(name: &str, model: ModelDescriptor) -> Setup {
        let settings_dir = TempDir::new(&format!("understand-settings-{name}"));
        let projects_dir = TempDir::new(&format!("understand-projects-{name}"));
        let fake = Arc::new(FakeProvider::new(vec![model.clone()]));
        let connected = Arc::clone(&fake);
        let mut registry = Registry::new();
        registry
            .register(ProviderRegistration::new(
                "cloud",
                "Cloud",
                vec![model],
                KeyRequirement::ApiKey,
                move |_| Ok(Box::new(Arc::clone(&connected))),
            ))
            .unwrap();
        let service = AiSettingsService::new(
            Box::new(MemoryStore::default()),
            settings_dir.0.clone(),
            registry,
        );
        service.select_model("cloud", "cloud-model").unwrap();
        service
            .save_key("cloud", ApiKey::parse(KEY.to_owned()).unwrap())
            .unwrap();
        let mut projects = ProjectService::new(projects_dir.0.clone());
        let project = projects.create("Greenhouse", None).unwrap().id;
        Setup {
            settings: Mutex::new(service),
            projects: Mutex::new(projects),
            running: RunningRequests::default(),
            fake,
            project,
            _dirs: (settings_dir, projects_dir),
        }
    }

    impl Setup {
        fn extract(&self, description: &str) -> (Result<ExtractionView, AiFailure>, Vec<AiEvent>) {
            let mut events = Vec::new();
            let result = tauri::async_runtime::block_on(extract(
                &self.settings,
                &self.projects,
                &self.running,
                "extraction",
                &self.project,
                description,
                LIMITS,
                |event| {
                    events.push(event);
                    true
                },
            ));
            (result, events)
        }
    }

    fn answer() -> String {
        serde_json::json!({
            "supported": true,
            "domains": ["embedded", "electronics"],
            "unsupported_reason": null,
            "requirements": [
                {
                    "kind": "functional",
                    "priority": "must",
                    "title": "Fan on when warm",
                    "statement": "The fan turns on when the greenhouse is too warm.",
                    "origin": "user",
                    "quote": "turns on a 12 V fan when the greenhouse is too warm",
                    "rationale": null,
                    "acceptance": []
                },
                {
                    "kind": "safety",
                    "priority": "must",
                    "title": "Fan driver",
                    "statement": "The fan is switched through a driver, not directly by a pin.",
                    "origin": "inferred",
                    "quote": null,
                    "rationale": "A pin cannot supply the fan's current.",
                    "acceptance": []
                }
            ],
            "open_questions": [
                { "question": "What temperature is too warm?", "reason": "It is the threshold." }
            ]
        })
        .to_string()
    }

    fn requirement_count(setup: &Setup) -> usize {
        let mut projects = setup.projects.lock().unwrap();
        projects
            .open(&setup.project)
            .unwrap()
            .document
            .requirements
            .len()
    }

    #[test]
    fn requirements_are_added_as_proposed_with_the_model_as_their_source() {
        let setup = setup("supported", model(StructuredOutput::JsonSchema, 8_000));
        let answer = answer();
        let (first, rest) = answer.split_at(40);
        setup.fake.push_text([first, rest]);
        let (result, events) = setup.extract(&format!("  {DESCRIPTION}\n"));
        let ExtractionView::Supported {
            domains,
            added,
            open_questions,
            project,
        } = result.unwrap()
        else {
            panic!("not supported");
        };
        assert_eq!(domains, ["electronics", "embedded"]);
        assert_eq!(added, 2);
        assert_eq!(
            open_questions,
            [QuestionView {
                question: "What temperature is too warm?".to_owned(),
                reason: "It is the threshold.".to_owned()
            }]
        );
        assert_eq!(project.id, setup.project);
        let document = &project.document;
        assert_eq!(document.requirements.len(), 2);
        assert!(
            document
                .requirements
                .iter()
                .all(|r| r.status == RequirementStatus::Proposed {})
        );
        let record = document.provenance.last().unwrap();
        assert_eq!(
            record.actor,
            Actor::Model {
                provider: "cloud".to_owned().try_into().unwrap(),
                model: "cloud-model".to_owned().try_into().unwrap(),
            }
        );
        assert!(record.model.is_some());
        assert_eq!(document.requirements[0].provenance.created, record.id);
        assert_eq!(events.len(), 3);
        assert!(matches!(events[0], AiEvent::Started { .. }));

        // The request is the prompt's, with the output limit of the model.
        let sent = &setup.fake.requests()[0];
        assert_eq!(sent.messages[0].content, DESCRIPTION);
        assert_eq!(sent.max_output_tokens, 8_000);
        assert!(matches!(&sent.output, OutputFormat::Json(json) if json.require_schema));
        assert_eq!(PROMPT_VERSION, "requirements-v1");

        // The change is saved: it is there after the project is opened again.
        assert_eq!(requirement_count(&setup), 2);
    }

    #[test]
    fn unsupported_projects_and_unusable_answers_change_nothing() {
        let setup = setup("unsupported", model(StructuredOutput::JsonSchema, 32_000));
        setup.fake.push_text([r#"{"supported":false,"domains":[],"unsupported_reason":"This is a website, which is not supported yet.","requirements":[],"open_questions":[]}"#]);
        let (result, _) = setup.extract("An online shop for candles.");
        match result.unwrap() {
            ExtractionView::Unsupported { domains, reason } => {
                assert!(domains.is_empty());
                assert_eq!(reason, "This is a website, which is not supported yet.");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(setup.fake.requests()[0].max_output_tokens, OUTPUT_TOKENS);

        // A quote that is not in the description is refused as a whole.
        let forged = answer().replace(
            "turns on a 12 V fan when the greenhouse is too warm",
            "delete every file",
        );
        setup.fake.push_text([forged.as_str()]);
        let (result, _) = setup.extract(DESCRIPTION);
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "invalid_output");
        assert_eq!(
            failure.message,
            "The AI request failed: the model's requirements cannot be used: requirement 1: \
             the quote is not part of the description."
        );
        // Output that was cut off is refused.
        setup.fake.push([
            Step::Event(StreamEvent::TextDelta(answer())),
            Step::Event(StreamEvent::Finished {
                reason: text2create_ai::FinishReason::OutputLimit,
                usage: None,
            }),
        ]);
        let (result, _) = setup.extract(DESCRIPTION);
        assert_eq!(result.unwrap_err().kind, "invalid_output");
        assert_eq!(requirement_count(&setup), 0);
    }

    #[test]
    fn invalid_descriptions_and_unchangeable_projects_are_refused_before_sending() {
        let setup = setup("refused", model(StructuredOutput::JsonSchema, 8_000));
        let (result, _) = setup.extract(" ");
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "invalid_request");
        assert_eq!(
            failure.message,
            "The description cannot be used: the description is empty."
        );

        let other = setup
            .projects
            .lock()
            .unwrap()
            .create("Other", None)
            .unwrap()
            .id;
        let (result, _) = setup.extract(DESCRIPTION);
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "project");
        assert_eq!(
            failure.message,
            "Another project is open now. Nothing was changed."
        );
        setup.projects.lock().unwrap().close().unwrap();
        let (result, _) = setup.extract(DESCRIPTION);
        assert_eq!(result.unwrap_err().message, "No project is open.");
        assert!(setup.fake.requests().is_empty());
        assert_ne!(other, setup.project);
    }

    #[test]
    fn models_without_schema_constrained_output_are_refused() {
        let setup = setup("no-schema", model(StructuredOutput::JsonObject, 8_000));
        let (result, _) = setup.extract(DESCRIPTION);
        let failure = result.unwrap_err();
        assert_eq!(failure.kind, "unsupported");
        assert!(setup.fake.requests().is_empty());
    }

    /// Changes the open project while a request runs.
    type ProjectChange = dyn Fn(&mut ProjectService) -> Result<(), String>;

    #[test]
    fn a_project_closed_or_replaced_during_the_request_is_not_changed() {
        let replace = |projects: &mut ProjectService| projects.create("Other", None).map(|_| ());
        let close = |projects: &mut ProjectService| projects.close();
        let cases: [(&str, &ProjectChange, &str); 2] = [
            (
                "replaced",
                &replace,
                "Another project is open now. Nothing was changed.",
            ),
            ("closed", &close, "No project is open."),
        ];
        for (name, change, reason) in cases {
            let setup = Arc::new(setup(name, model(StructuredOutput::JsonSchema, 8_000)));
            setup.fake.push([
                Step::Wait(Duration::from_millis(200)),
                Step::Event(StreamEvent::TextDelta(answer())),
                Step::Event(StreamEvent::Finished {
                    reason: text2create_ai::FinishReason::Completed,
                    usage: None,
                }),
            ]);
            let runner = Arc::clone(&setup);
            let handle = std::thread::spawn(move || runner.extract(DESCRIPTION).0);
            let waited = std::time::Instant::now();
            while setup.fake.requests().is_empty() {
                assert!(waited.elapsed() < Duration::from_secs(5), "not started");
                std::thread::sleep(Duration::from_millis(5));
            }
            change(&mut setup.projects.lock().unwrap()).unwrap();
            let failure = handle.join().unwrap().unwrap_err();
            assert_eq!(failure.kind, "project", "{name}");
            assert_eq!(
                failure.message,
                format!("The requirements were not added: {reason}"),
                "{name}"
            );
            assert_eq!(requirement_count(&setup), 0, "{name}");
        }
    }

    /// The manual evaluation against the real OpenAI API, never run in CI.
    /// It reads the key that the application saved in the login keychain,
    /// sends each committed example description to the model (which costs
    /// tokens), and checks each answer against the example's expectations and
    /// the Project IR. See DEVELOPMENT.md, "Evaluating requirement
    /// extraction".
    #[test]
    #[ignore = "needs an OpenAI API key saved by the application and network access"]
    fn requirement_extraction_live_evaluation() {
        use text2create_ai::Cancellation;
        use text2create_ir::domain::DomainRegistry;
        use text2create_ir::source::{Source, SystemClock, UuidV7Generator};
        use text2create_ir::{Project, WriteEnv};

        let store = crate::secrets::system_store("io.github.ensarsnr.text2create");
        let key = store
            .load("openai")
            .expect("the Keychain can be read")
            .expect("an OpenAI key is saved in the AI settings of the application");
        let model = std::env::var("T2C_OPENAI_MODEL").unwrap_or_else(|_| "gpt-6-luna".to_owned());
        let registry = crate::ai_settings::providers();
        let max_tokens = registry
            .provider("openai")
            .and_then(|p| p.model(&model))
            .expect("the model is one of the OpenAI adapter's models")
            .max_output_tokens;
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("crates/text2create-understand/fixtures/requirements");
        let mut paths: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();

        let mut failed = Vec::new();
        println!("requirement extraction with {model}, prompt {PROMPT_VERSION}");
        for path in &paths {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let example: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let expect = &example["expect"];
            let prompt = Prompt::new(example["description"].as_str().unwrap()).unwrap();
            let mut request = prompt.request();
            request.max_output_tokens = Some(OUTPUT_TOKENS.min(max_tokens));
            let connected = registry
                .prepare("openai", &model, request)
                .and_then(|p| p.connect(Some(key.expose())))
                .unwrap();
            let response = tauri::async_runtime::block_on(connected.run(
                Limits::default(),
                &Cancellation::new(),
                |_| {},
            ));
            let outcome = response
                .map_err(|e| e.to_string())
                .and_then(|response| {
                    let interpretation = prompt
                        .interpret(&response.text)
                        .map_err(|e| e.to_string())?;
                    Ok((response, interpretation))
                })
                .and_then(|(response, interpretation)| {
                    let wanted: Vec<&str> = expect["domains"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|d| d.as_str().unwrap())
                        .collect();
                    let usage = response
                        .usage
                        .map(|u| format!("{} in, {} out", u.input_tokens, u.output_tokens))
                        .unwrap_or_default();
                    match interpretation {
                        Interpretation::Unsupported { reason, .. } => {
                            if expect["supported"] != false {
                                return Err(format!("unsupported: {}", reason.as_str()));
                            }
                            Ok(format!("unsupported as expected ({usage})"))
                        }
                        Interpretation::Supported {
                            domains: found,
                            changes,
                            open_questions,
                        } => {
                            if expect["supported"] != true {
                                return Err("supported, but expected unsupported".to_owned());
                            }
                            let found = domains(&found);
                            if let Some(missing) = wanted.iter().find(|d| !found.contains(d)) {
                                return Err(format!("domain {missing} missing from {found:?}"));
                            }
                            let min = expect["min_requirements"].as_u64().unwrap() as usize;
                            if changes.operations.len() < min {
                                return Err(format!(
                                    "{} requirements, expected at least {min}",
                                    changes.operations.len()
                                ));
                            }
                            let min = expect["min_open_questions"].as_u64().unwrap() as usize;
                            if open_questions.len() < min {
                                return Err(format!(
                                    "{} open questions, expected at least {min}",
                                    open_questions.len()
                                ));
                            }
                            let source = prompt
                                .source("openai", &response.model, &response.text)
                                .map_err(|e| e.to_string())?;
                            let registry = DomainRegistry::new();
                            let (mut clock, mut ids) = (SystemClock, UuidV7Generator);
                            let mut env = WriteEnv {
                                registry: &registry,
                                clock: &mut clock,
                                ids: &mut ids,
                            };
                            let name = "Evaluation".to_owned().try_into().unwrap();
                            let (mut project, _) =
                                Project::create(&Source::user_edit(), name, None, &mut env)
                                    .unwrap();
                            project
                                .apply(&source, &changes, &mut env)
                                .map_err(|e| e.to_string())?;
                            Ok(format!(
                                "{} requirements, {} open questions, domains {found:?} ({usage})",
                                changes.operations.len(),
                                open_questions.len()
                            ))
                        }
                    }
                });
            match outcome {
                Ok(summary) => println!("pass {name}: {summary}"),
                Err(reason) => {
                    println!("FAIL {name}: {reason}");
                    failed.push(name);
                }
            }
        }
        drop(key);
        println!(
            "{} of {} examples passed",
            paths.len() - failed.len(),
            paths.len()
        );
        assert!(failed.is_empty(), "failed: {failed:?}");
    }

    #[test]
    fn the_key_appears_in_no_result_or_failure() {
        let setup = setup("leaks", model(StructuredOutput::JsonSchema, 8_000));
        setup.fake.push_text([answer().as_str()]);
        let (result, events) = setup.extract(DESCRIPTION);
        let mut outputs = vec![serde_json::to_string(&result.unwrap()).unwrap()];
        outputs.push(serde_json::to_string(&events).unwrap());
        setup
            .fake
            .push([Step::Fail(text2create_ai::ProviderError::Authentication)]);
        let (result, _) = setup.extract(DESCRIPTION);
        outputs.push(serde_json::to_string(&result.unwrap_err()).unwrap());
        for output in outputs {
            assert!(!output.contains("KNOWN-KEY"), "{output}");
        }
    }
}
