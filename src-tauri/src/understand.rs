//! Requirement extraction and clarification for the open project (#20, #21,
//! ADR-0024, ADR-0025).
//!
//! `extract_requirements` sends the user's description of a project to the
//! model chosen in the AI settings, validates the answer with
//! `text2create-understand`, and adds the requirements it finds to the open
//! project as `proposed` records, attributed to the model. The user confirms
//! or rejects them later. A project outside the supported domains gets an
//! explicit "not supported yet" and no changes. The open questions of the
//! answer start a clarification: `answer_questions` sends the user's replies,
//! applies the resulting changes to the requirements, and returns further
//! questions until the clarification is complete.
//!
//! `generate_plan` sends the confirmed requirements of the open project and
//! the actions of the built-in tool registry to the chosen model, validates
//! the answer, and adds the plan as a `draft` for the user to review
//! (#24, ADR-0033), or reports why no plan can be made.
//!
//! The requests run like any AI request (ADR-0023): with its identifier a
//! request can be cancelled with `cancel_ai_request`, and its events are
//! sent on the channel. The project is checked before a request is sent, and
//! again before its changes are applied: if another project was opened in
//! the meantime, nothing is changed. The clarification is kept in memory for
//! the project it belongs to; it ends with a new extraction or when the
//! application quits.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use text2create_ai::Limits;
use text2create_ai::service::{AiRequest, AiResponse, ErrorKind};
use text2create_understand::clarification::{Question, Reply, Session};
use text2create_understand::planning::{self, PlanInterpretation};
use text2create_understand::requirements::{Domain, Interpretation, OUTPUT_TOKENS, Prompt};

use crate::ai_requests::{AiEvent, AiFailure, RunningRequests, run_request};
use crate::ai_settings::AiSettingsState;
use crate::projects::{ProjectState, ProjectView};

/// The clarification in progress, for the project with the identifier.
pub type ClarificationState = Mutex<Option<(String, Session)>>;

/// The result of an extraction.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ExtractionView {
    /// Requirements were added to the project.
    Supported {
        domains: Vec<&'static str>,
        /// The number of requirements added.
        added: usize,
        /// The first questions about missing or unclear information, most
        /// important first. Not stored in the project.
        questions: Vec<QuestionView>,
        /// Whether there is nothing to clarify.
        complete: bool,
        /// The project with the new requirements.
        project: Box<ProjectView>,
    },
    /// The project is not supported yet; nothing was added.
    Unsupported {
        domains: Vec<&'static str>,
        reason: String,
    },
}

/// A question for the user.
#[derive(Debug, PartialEq, Serialize)]
pub struct QuestionView {
    pub id: u32,
    pub question: String,
    pub reason: String,
    /// The answer the model suggests if the user does not know. Shown to
    /// the user; used only when the user accepts it.
    pub default: Option<String>,
}

impl From<Question> for QuestionView {
    fn from(question: Question) -> Self {
        Self {
            id: question.id,
            question: question.question.into(),
            reason: question.reason.into(),
            default: question.default.map(Into::into),
        }
    }
}

/// The user's reply to a question.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplyInput {
    Answer {
        question: u32,
        text: String,
    },
    /// Use the suggested default.
    Default {
        question: u32,
    },
    /// Do not answer; the question is not asked again.
    Skip {
        question: u32,
    },
}

/// The result of a round of answers.
#[derive(Debug, Serialize)]
pub struct ClarificationView {
    /// The number of requirements added.
    pub added: usize,
    /// The number of proposed requirements changed.
    pub edited: usize,
    /// Further questions, or none when the clarification is complete.
    pub questions: Vec<QuestionView>,
    pub complete: bool,
    /// The project with the changed requirements.
    pub project: Box<ProjectView>,
}

/// The result of a plan generation.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PlanGenerationView {
    /// A draft plan was added to the project.
    Planned {
        /// The number of tasks of the plan.
        tasks: usize,
        /// Work the requirements need that no available action does yet.
        limitations: Vec<String>,
        /// The project with the new plan.
        project: Box<ProjectView>,
    },
    /// No plan can be made with the available actions; nothing was added.
    Infeasible {
        reason: String,
        limitations: Vec<String>,
    },
}

fn domains(domains: &[Domain]) -> Vec<&'static str> {
    domains.iter().map(|d| d.as_str()).collect()
}

fn project_failure(message: String) -> AiFailure {
    AiFailure::new("project", message)
}

fn invalid_output(error: impl std::fmt::Display) -> AiFailure {
    AiFailure::new(
        ErrorKind::InvalidOutput.as_str(),
        format!("The AI request failed: {error}."),
    )
}

fn lock<'a, T>(state: &'a Mutex<T>, what: &str) -> Result<std::sync::MutexGuard<'a, T>, AiFailure> {
    state
        .lock()
        .map_err(|_| AiFailure::new("unavailable", format!("The {what} are unavailable.")))
}

/// Sends `request` with the chosen model, its output limit lowered to the
/// model's.
async fn send(
    settings: &AiSettingsState,
    running: &RunningRequests,
    id: &str,
    mut request: AiRequest,
    limits: Limits,
    events: impl FnMut(AiEvent) -> bool,
) -> Result<AiResponse, AiFailure> {
    if let Some(model) = lock(settings, "settings")?.chosen_model() {
        request.max_output_tokens = Some(OUTPUT_TOKENS.min(model.max_output_tokens));
    }
    run_request(settings, running, id, request, limits, events).await
}

/// Extracts requirements from `description` with the chosen model and adds
/// them to the project `project`, which must be open. The open questions
/// start a new clarification for the project.
// The managed states of the command are passed one by one, as Tauri gives
// them, so that tests can call this without Tauri.
#[allow(clippy::too_many_arguments)]
pub async fn extract(
    settings: &AiSettingsState,
    projects: &ProjectState,
    running: &RunningRequests,
    clarifications: &ClarificationState,
    id: &str,
    project: &str,
    description: &str,
    limits: Limits,
    events: impl FnMut(AiEvent) -> bool,
) -> Result<ExtractionView, AiFailure> {
    let prompt = Prompt::new(description).map_err(|e| {
        AiFailure::new(
            ErrorKind::InvalidRequest.as_str(),
            format!("The description cannot be used: {e}."),
        )
    })?;
    lock(projects, "projects")?
        .check_changeable(project)
        .map_err(project_failure)?;

    let response = send(settings, running, id, prompt.request(), limits, events).await?;

    let interpretation = prompt.interpret(&response.text).map_err(invalid_output)?;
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
                .map_err(invalid_output)?;
            let view = lock(projects, "projects")?
                .apply_interpretation(project, &source, &changes)
                .map_err(|e| project_failure(format!("The requirements were not added: {e}")))?;
            let session = Session::start(prompt.description(), open_questions);
            let questions = session.questions().into_iter().map(Into::into).collect();
            let complete = session.is_complete();
            *lock(clarifications, "questions")? = Some((project.to_owned(), session));
            Ok(ExtractionView::Supported {
                domains: domains(&needed),
                added: changes.operations.len(),
                questions,
                complete,
                project: Box::new(view),
            })
        }
    }
}

/// Sends the replies to the open questions of the project `project`, which
/// must be open, applies the resulting changes to its requirements, and
/// returns further questions. With `finish`, no further questions are asked.
#[allow(clippy::too_many_arguments)]
pub async fn answer(
    settings: &AiSettingsState,
    projects: &ProjectState,
    running: &RunningRequests,
    clarifications: &ClarificationState,
    id: &str,
    project: &str,
    replies: Vec<ReplyInput>,
    finish: bool,
    limits: Limits,
    events: impl FnMut(AiEvent) -> bool,
) -> Result<ClarificationView, AiFailure> {
    let invalid_request =
        |message: String| AiFailure::new(ErrorKind::InvalidRequest.as_str(), message);
    let replies = replies
        .into_iter()
        .map(|reply| match reply {
            ReplyInput::Answer { question, text } => {
                let text = text.replace("\r\n", "\n").trim().to_owned();
                text2create_ir::scalar::Text::<2000>::try_from(text)
                    .map(|text| (question, Reply::Answer(text)))
                    .map_err(|_| {
                        invalid_request(format!(
                            "The answer to question {question} must be 1 to 2000 characters \
                             without control characters other than line breaks."
                        ))
                    })
            }
            ReplyInput::Default { question } => Ok((question, Reply::UseDefault)),
            ReplyInput::Skip { question } => Ok((question, Reply::Skip)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let document = {
        let projects = lock(projects, "projects")?;
        projects
            .check_changeable(project)
            .map_err(project_failure)?;
        projects.current(project).map_err(project_failure)?.document
    };
    let no_questions = || {
        AiFailure::new(
            "clarification",
            "No questions are open for this project.".to_owned(),
        )
    };
    let round = match &*lock(clarifications, "questions")? {
        Some((owner, session)) if owner == project => session
            .round(replies, finish, &document)
            .map_err(|e| invalid_request(format!("The replies cannot be used: {e}.")))?,
        _ => return Err(no_questions()),
    };

    let response = send(settings, running, id, round.request(), limits, events).await?;

    let result = round.interpret(&response.text).map_err(invalid_output)?;
    let source = round
        .source(response.provider, &response.model, &response.text)
        .map_err(invalid_output)?;
    // The questions are locked until the round is recorded, so that a round
    // is applied once and in order.
    let mut clarification = lock(clarifications, "questions")?;
    let session = match &mut *clarification {
        Some((owner, session)) if owner == project && session.accepts(&round) => session,
        _ => {
            return Err(AiFailure::new(
                "clarification",
                "The questions changed while the answers were processed. Nothing was changed."
                    .to_owned(),
            ));
        }
    };
    let (added, edited) = result.changes.as_ref().map_or((0, 0), |changes| {
        let added = changes
            .operations
            .iter()
            .filter(|o| matches!(o, text2create_ir::change::Operation::AddRequirement { .. }))
            .count();
        (added, changes.operations.len() - added)
    });
    let view = {
        let mut projects = lock(projects, "projects")?;
        match &result.changes {
            Some(changes) => projects.apply_interpretation(project, &source, changes),
            None => projects.current(project),
        }
        .map_err(|e| project_failure(format!("The answers were not applied: {e}")))?
    };
    session
        .advance(&round, result)
        .expect("the round was checked under the same lock");
    Ok(ClarificationView {
        added,
        edited,
        questions: session.questions().into_iter().map(Into::into).collect(),
        complete: session.is_complete(),
        project: Box::new(view),
    })
}

/// Generates a plan for the confirmed requirements of the project
/// `project`, which must be open, with the actions of the built-in tool
/// registry, and adds it as a draft.
pub async fn generate_plan_for(
    settings: &AiSettingsState,
    projects: &ProjectState,
    running: &RunningRequests,
    id: &str,
    project: &str,
    limits: Limits,
    events: impl FnMut(AiEvent) -> bool,
) -> Result<PlanGenerationView, AiFailure> {
    let tools = text2create_tools::builtin::registry();
    let document = {
        let projects = lock(projects, "projects")?;
        projects
            .check_changeable(project)
            .map_err(project_failure)?;
        projects.current(project).map_err(project_failure)?.document
    };
    let prompt = planning::Prompt::new(&document, &tools).map_err(|e| {
        AiFailure::new(
            ErrorKind::InvalidRequest.as_str(),
            format!("A plan cannot be made: {e}."),
        )
    })?;

    let response = send(settings, running, id, prompt.request(), limits, events).await?;

    let to_strings =
        |items: Vec<text2create_ir::scalar::Text<300>>| items.into_iter().map(Into::into).collect();
    match prompt
        .interpret(&response.text, &tools)
        .map_err(invalid_output)?
    {
        PlanInterpretation::Infeasible {
            reason,
            limitations,
        } => Ok(PlanGenerationView::Infeasible {
            reason: reason.into(),
            limitations: to_strings(limitations),
        }),
        PlanInterpretation::Plan {
            changes,
            tasks,
            limitations,
        } => {
            let source = prompt
                .source(response.provider, &response.model, &response.text)
                .map_err(invalid_output)?;
            // The Project IR checks the plan again: dependencies without
            // cycles, and requirements that are still confirmed.
            let view = lock(projects, "projects")?
                .apply_interpretation(project, &source, &changes)
                .map_err(|e| project_failure(format!("The plan was not added: {e}")))?;
            Ok(PlanGenerationView::Planned {
                tasks,
                limitations: to_strings(limitations),
                project: Box::new(view),
            })
        }
    }
}

/// Generates a draft plan for the confirmed requirements of the open project
/// `project`. Returns the outcome, or an [`AiFailure`].
#[tauri::command]
pub async fn generate_plan(
    settings: tauri::State<'_, AiSettingsState>,
    projects: tauri::State<'_, ProjectState>,
    running: tauri::State<'_, RunningRequests>,
    id: String,
    project: String,
    events: Channel<AiEvent>,
) -> Result<PlanGenerationView, AiFailure> {
    generate_plan_for(
        &settings,
        &projects,
        &running,
        &id,
        &project,
        Limits::default(),
        |event| events.send(event).is_ok(),
    )
    .await
}

/// Extracts requirements from the user's description of the open project
/// `project` and adds them as proposed requirements. Returns the outcome,
/// or an [`AiFailure`].
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn extract_requirements(
    settings: tauri::State<'_, AiSettingsState>,
    projects: tauri::State<'_, ProjectState>,
    running: tauri::State<'_, RunningRequests>,
    clarifications: tauri::State<'_, ClarificationState>,
    id: String,
    project: String,
    description: String,
    events: Channel<AiEvent>,
) -> Result<ExtractionView, AiFailure> {
    extract(
        &settings,
        &projects,
        &running,
        &clarifications,
        &id,
        &project,
        &description,
        Limits::default(),
        |event| events.send(event).is_ok(),
    )
    .await
}

/// Sends the user's replies to the open questions of the open project
/// `project` and applies the resulting changes. Returns further questions,
/// or an [`AiFailure`].
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn answer_questions(
    settings: tauri::State<'_, AiSettingsState>,
    projects: tauri::State<'_, ProjectState>,
    running: tauri::State<'_, RunningRequests>,
    clarifications: tauri::State<'_, ClarificationState>,
    id: String,
    project: String,
    replies: Vec<ReplyInput>,
    finish: bool,
    events: Channel<AiEvent>,
) -> Result<ClarificationView, AiFailure> {
    answer(
        &settings,
        &projects,
        &running,
        &clarifications,
        &id,
        &project,
        replies,
        finish,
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
    use text2create_ir::model::{Actor, RequirementOrigin, RequirementStatus};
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
        clarifications: ClarificationState,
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
            clarifications: ClarificationState::default(),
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
                &self.clarifications,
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

        fn reply(
            &self,
            replies: Vec<ReplyInput>,
            finish: bool,
        ) -> Result<ClarificationView, AiFailure> {
            tauri::async_runtime::block_on(super::answer(
                &self.settings,
                &self.projects,
                &self.running,
                &self.clarifications,
                "clarification",
                &self.project,
                replies,
                finish,
                LIMITS,
                |_| true,
            ))
        }

        /// Extracts the requirements of [`answer`], with one open question.
        fn extracted(&self) -> ProjectView {
            self.fake.push_text([answer().as_str()]);
            match self.extract(DESCRIPTION).0.unwrap() {
                ExtractionView::Supported { project, .. } => *project,
                other => panic!("{other:?}"),
            }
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
                { "question": "What temperature is too warm?", "reason": "It is the threshold.", "default": "30 °C" }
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
            questions,
            complete,
            project,
        } = result.unwrap()
        else {
            panic!("not supported");
        };
        assert_eq!(domains, ["electronics", "embedded"]);
        assert_eq!(added, 2);
        assert_eq!(
            questions,
            [QuestionView {
                id: 1,
                question: "What temperature is too warm?".to_owned(),
                reason: "It is the threshold.".to_owned(),
                default: Some("30 °C".to_owned()),
            }]
        );
        assert!(!complete);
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
        assert_eq!(PROMPT_VERSION, "requirements-v2");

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

    fn round_answer(
        changes: serde_json::Value,
        questions: serde_json::Value,
        complete: bool,
    ) -> String {
        serde_json::json!({ "changes": changes, "questions": questions, "complete": complete })
            .to_string()
    }

    #[test]
    fn answers_change_the_requirements_with_the_question_and_answer_as_their_origin() {
        let setup = setup("clarify", model(StructuredOutput::JsonSchema, 8_000));
        let fan = setup.extracted().document.requirements[0].id;
        let first = round_answer(
            serde_json::json!([
                {
                    "question_id": "q1", "requirement": fan.to_string(),
                    "kind": "functional", "priority": "must",
                    "title": "Fan on above 28 °C",
                    "statement": "The fan turns on when the greenhouse is warmer than 28 °C.",
                    "acceptance": ["The fan runs at 29 °C."]
                },
                {
                    "question_id": "q1", "requirement": null,
                    "kind": "performance", "priority": "should",
                    "title": "Hysteresis",
                    "statement": "The fan turns off only below 27 °C.",
                    "acceptance": []
                }
            ]),
            serde_json::json!([
                { "question": "Should the fan be quiet?", "reason": "It changes the fan.", "default": "No" },
                { "question": "what temperature is TOO warm", "reason": "Again.", "default": null }
            ]),
            false,
        );
        setup.fake.push_text([first.as_str()]);
        let view = setup
            .reply(
                vec![ReplyInput::Answer {
                    question: 1,
                    text: " 28 °C\r\n".to_owned(),
                }],
                false,
            )
            .unwrap();
        assert_eq!((view.added, view.edited), (1, 1));
        assert!(!view.complete);
        assert_eq!(
            view.questions,
            [QuestionView {
                id: 2,
                question: "Should the fan be quiet?".to_owned(),
                reason: "It changes the fan.".to_owned(),
                default: Some("No".to_owned()),
            }]
        );
        let document = &view.project.document;
        assert_eq!(document.requirements.len(), 3);
        let edited = document.requirements.iter().find(|r| r.id == fan).unwrap();
        let origin = RequirementOrigin::Clarification {
            question: "What temperature is too warm?"
                .to_owned()
                .try_into()
                .unwrap(),
            answer: "28 °C".to_owned().try_into().unwrap(),
        };
        assert_eq!(edited.origin, origin);
        assert_eq!(edited.status, RequirementStatus::Proposed {});
        let record = document.provenance.last().unwrap();
        assert_eq!(record.inputs.len(), 1);
        assert_eq!(record.inputs[0].rev, Some(1));
        assert!(matches!(record.actor, Actor::Model { .. }));
        // The request sent the answer as data, with the question.
        let sent = &setup.fake.requests()[1];
        assert!(sent.messages[0].content.contains("\"answer\":\"28 °C\""));

        // Finishing with the default asks nothing more.
        setup
            .fake
            .push_text([round_answer(serde_json::json!([]), serde_json::json!([]), true).as_str()]);
        let view = setup
            .reply(vec![ReplyInput::Default { question: 2 }], true)
            .unwrap();
        assert_eq!((view.added, view.edited), (0, 0));
        assert!(view.complete && view.questions.is_empty());
        assert!(
            setup.fake.requests()[2].messages[0]
                .content
                .contains("\"may_ask\":false")
        );
        let failure = setup.reply(vec![], false).unwrap_err();
        assert_eq!(failure.kind, "invalid_request");
        assert_eq!(
            failure.message,
            "The replies cannot be used: no questions are open."
        );
        assert_eq!(setup.fake.requests().len(), 3);
        assert_eq!(requirement_count(&setup), 3);
    }

    #[test]
    fn replies_are_checked_before_sending() {
        let setup = setup("replies", model(StructuredOutput::JsonSchema, 8_000));
        let failure = setup.reply(vec![], false).unwrap_err();
        assert_eq!(failure.kind, "clarification");
        assert_eq!(failure.message, "No questions are open for this project.");

        setup.extracted();
        let cases = [
            (
                vec![],
                "The replies cannot be used: question 1 has no reply.",
            ),
            (
                vec![ReplyInput::Skip { question: 7 }],
                "The replies cannot be used: question 7 is not open.",
            ),
            (
                vec![ReplyInput::Answer {
                    question: 1,
                    text: " \n ".to_owned(),
                }],
                "The answer to question 1 must be 1 to 2000 characters without control characters \
                 other than line breaks.",
            ),
        ];
        for (replies, message) in cases {
            let failure = setup.reply(replies, false).unwrap_err();
            assert_eq!(failure.kind, "invalid_request");
            assert_eq!(failure.message, message);
        }
        assert_eq!(setup.fake.requests().len(), 1);

        // Questions belong to the project they were asked for.
        let other = setup
            .projects
            .lock()
            .unwrap()
            .create("Other", None)
            .unwrap();
        assert_ne!(other.id, setup.project);
        let failure = setup
            .reply(vec![ReplyInput::Skip { question: 1 }], false)
            .unwrap_err();
        assert_eq!(failure.kind, "project");
        assert_eq!(
            failure.message,
            "Another project is open now. Nothing was changed."
        );
        let failure = tauri::async_runtime::block_on(super::answer(
            &setup.settings,
            &setup.projects,
            &setup.running,
            &setup.clarifications,
            "clarification",
            &other.id,
            vec![ReplyInput::Skip { question: 1 }],
            false,
            LIMITS,
            |_| true,
        ))
        .unwrap_err();
        assert_eq!(failure.kind, "clarification");
        assert_eq!(failure.message, "No questions are open for this project.");
        assert_eq!(setup.fake.requests().len(), 1);
    }

    #[test]
    fn an_unusable_answer_changes_nothing_and_the_questions_stay_open() {
        let setup = setup("unusable", model(StructuredOutput::JsonSchema, 8_000));
        setup.extracted();
        let forged = round_answer(
            serde_json::json!([{
                "question_id": "q2", "requirement": null,
                "kind": "functional", "priority": "must",
                "title": "Extra", "statement": "Something nobody answered.", "acceptance": []
            }]),
            serde_json::json!([]),
            true,
        );
        setup.fake.push_text([forged.as_str()]);
        let reply = || vec![ReplyInput::Skip { question: 1 }];
        let failure = setup.reply(reply(), false).unwrap_err();
        assert_eq!(failure.kind, "invalid_output");
        assert_eq!(
            failure.message,
            "The AI request failed: the model's requirements cannot be used: change 1: it does \
             not name a question answered in this round."
        );
        assert_eq!(requirement_count(&setup), 2);

        // The same replies can be sent again.
        setup
            .fake
            .push_text([round_answer(serde_json::json!([]), serde_json::json!([]), true).as_str()]);
        let view = setup.reply(reply(), false).unwrap();
        assert!(view.complete);
    }

    #[test]
    fn a_new_extraction_starts_a_new_clarification() {
        let setup = setup("restart", model(StructuredOutput::JsonSchema, 8_000));
        setup.extracted();
        setup
            .fake
            .push_text([round_answer(serde_json::json!([]), serde_json::json!([]), true).as_str()]);
        assert!(
            setup
                .reply(vec![ReplyInput::Skip { question: 1 }], false)
                .unwrap()
                .complete
        );
        setup.extracted();
        setup
            .fake
            .push_text([round_answer(serde_json::json!([]), serde_json::json!([]), true).as_str()]);
        assert!(
            setup
                .reply(vec![ReplyInput::Skip { question: 1 }], false)
                .unwrap()
                .complete
        );
    }

    /// The manual evaluation against the real OpenAI API, never run in CI.
    /// It reads the key that the application saved in the login keychain,
    /// sends each committed example description to the model (which costs
    /// tokens), and checks each answer against the example's expectations and
    /// the Project IR. For an example with open questions, it then runs one
    /// clarification round that accepts the suggested defaults. See
    /// DEVELOPMENT.md, "Evaluating Requirement Extraction and Clarification".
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
        let (registry, _) = crate::ai_settings::providers();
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
                            let ir_registry = DomainRegistry::new();
                            let (mut clock, mut ids) = (SystemClock, UuidV7Generator);
                            let mut env = WriteEnv {
                                registry: &ir_registry,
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
                            let questions = open_questions.len();

                            // One clarification round that accepts every
                            // default and skips the other questions.
                            let mut session =
                                Session::start(prompt.description(), open_questions);
                            let mut clarified = String::new();
                            if !session.is_complete() {
                                let replies = session
                                    .questions()
                                    .iter()
                                    .map(|q| {
                                        let reply = if q.default.is_some() {
                                            Reply::UseDefault
                                        } else {
                                            Reply::Skip
                                        };
                                        (q.id, reply)
                                    })
                                    .collect();
                                let round = session
                                    .round(replies, true, project.document())
                                    .map_err(|e| e.to_string())?;
                                let mut request = round.request();
                                request.max_output_tokens = Some(OUTPUT_TOKENS.min(max_tokens));
                                let response = registry
                                    .prepare("openai", &model, request)
                                    .and_then(|p| p.connect(Some(key.expose())))
                                    .map_err(|e| e.to_string())?;
                                let response = tauri::async_runtime::block_on(response.run(
                                    Limits::default(),
                                    &Cancellation::new(),
                                    |_| {},
                                ))
                                .map_err(|e| format!("clarification: {e}"))?;
                                let result = round
                                    .interpret(&response.text)
                                    .map_err(|e| format!("clarification: {e}"))?;
                                let changed = result.changes.as_ref().map_or(0, |c| c.operations.len());
                                if let Some(changes) = &result.changes {
                                    let source = round
                                        .source("openai", &response.model, &response.text)
                                        .map_err(|e| e.to_string())?;
                                    project
                                        .apply(&source, changes, &mut env)
                                        .map_err(|e| format!("clarification: {e}"))?;
                                }
                                session.advance(&round, result).map_err(|e| e.to_string())?;
                                clarified = format!(", clarification with defaults: {changed} changes");
                            }
                            Ok(format!(
                                "{} requirements, {questions} open questions, domains {found:?}{clarified} ({usage})",
                                changes.operations.len(),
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

    // ------------------------------------------------------------ planning

    impl Setup {
        fn generate_plan(&self) -> Result<PlanGenerationView, AiFailure> {
            tauri::async_runtime::block_on(generate_plan_for(
                &self.settings,
                &self.projects,
                &self.running,
                "planning",
                &self.project,
                LIMITS,
                |_| true,
            ))
        }

        /// Extracts the requirements and confirms the first.
        fn confirmed(&self) {
            let view = self.extracted();
            let first = view.document.requirements[0].id;
            let changes = serde_json::json!({"inputs": [], "operations": [
                {"op": "decide_requirement", "requirement": {"id": first.to_string()}, "decision": "confirm"}
            ]});
            self.projects
                .lock()
                .unwrap()
                .apply_user_changes(&changes.to_string())
                .unwrap();
        }

        fn plans(&self) -> usize {
            let projects = self.projects.lock().unwrap();
            projects
                .current(&self.project)
                .unwrap()
                .document
                .plans
                .len()
        }
    }

    fn plan_answer(sketch: &str) -> String {
        serde_json::json!({
            "feasible": true,
            "reason": null,
            "goal": "Write the greenhouse firmware.",
            "tasks": [{
                "key": "generate",
                "title": "Write the sketch",
                "action": "embedded.generate_firmware",
                "params": serde_json::json!({ "sketch": sketch }).to_string(),
                "depends_on": [],
                "inputs": [],
                "addresses": ["R1"]
            }],
            "limitations": ["Nothing compiles the firmware yet."]
        })
        .to_string()
    }

    #[test]
    fn a_plan_is_generated_for_the_confirmed_requirements_as_a_draft() {
        let setup = setup("plan", model(StructuredOutput::JsonSchema, 8_000));
        setup.confirmed();
        setup
            .fake
            .push_text([plan_answer("firmware/greenhouse/greenhouse.ino").as_str()]);
        let PlanGenerationView::Planned {
            tasks,
            limitations,
            project,
        } = setup.generate_plan().unwrap()
        else {
            panic!("planned");
        };
        assert_eq!(tasks, 1);
        assert_eq!(limitations, ["Nothing compiles the firmware yet."]);
        let document = &project.document;
        assert_eq!(document.domains[0].id.as_str(), "embedded");
        let plan = &document.plans[0];
        assert_eq!(plan.status, text2create_ir::model::PlanStatus::Draft {});
        assert_eq!(plan.tasks[0].addresses, [document.requirements[0].id]);
        let record = document.provenance.last().unwrap();
        assert!(matches!(record.actor, Actor::Model { .. }));
        // Only the confirmed requirement was sent.
        let request = setup.fake.requests().pop().unwrap();
        let context = &request.messages.last().unwrap().content;
        assert!(context.contains("Fan on when warm"));
        assert!(!context.contains("Fan driver"));
    }

    #[test]
    fn no_plan_is_requested_without_confirmed_requirements() {
        let setup = setup("plan-none", model(StructuredOutput::JsonSchema, 8_000));
        setup.extracted();
        let requests = setup.fake.requests().len();
        let failure = setup.generate_plan().unwrap_err();
        assert_eq!(failure.kind, "invalid_request");
        assert!(
            failure.message.contains("no confirmed requirements"),
            "{}",
            failure.message
        );
        assert_eq!(setup.fake.requests().len(), requests);
    }

    #[test]
    fn infeasible_and_invalid_plans_change_nothing() {
        let setup = setup("plan-invalid", model(StructuredOutput::JsonSchema, 8_000));
        setup.confirmed();
        let infeasible = serde_json::json!({
            "feasible": false, "reason": "No action can switch the fan.", "goal": null,
            "tasks": [], "limitations": []
        })
        .to_string();
        setup.fake.push_text([infeasible.as_str()]);
        let PlanGenerationView::Infeasible { reason, .. } = setup.generate_plan().unwrap() else {
            panic!("infeasible");
        };
        assert_eq!(reason, "No action can switch the fan.");
        assert_eq!(setup.plans(), 0);

        setup
            .fake
            .push_text([plan_answer("firmware/greenhouse.ino").as_str()]);
        let failure = setup.generate_plan().unwrap_err();
        assert_eq!(failure.kind, "invalid_output");
        assert!(
            failure.message.contains("named after its folder"),
            "{}",
            failure.message
        );
        assert_eq!(setup.plans(), 0);
    }
}
