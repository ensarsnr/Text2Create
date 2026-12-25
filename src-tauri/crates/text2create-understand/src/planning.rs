//! Plan generation (#24, ADR-0033): the confirmed requirements of a project
//! become a draft plan in the Project IR, made only of the actions of the
//! tool registry, or an explicit "not feasible with the available actions".
//!
//! [`Prompt::new`] collects the project's confirmed requirements, its
//! records, and the actions of the registry, and builds the request for the
//! AI service. [`Prompt::interpret`] validates the model's answer and turns
//! it into a [`PlanInterpretation`]: a change set that adds one `draft` plan
//! (declaring the domains of its actions first), or the reason no plan can
//! be made. [`Prompt::source`] is the source to apply the change set with.
//!
//! The answer is validated strictly, as in requirement extraction: strict
//! JSON, no unknown fields, IR text limits, and limited counts. Every task
//! must name a registered action, and its parameters must pass the tool's
//! declaration and preparation ([`Registry::prepare`]), so a generated plan
//! passes [`Registry::check_plan`]. Dependencies, inputs, and addressed
//! requirements may only refer to what the prompt listed. Cycles and
//! requirements that stopped being confirmed are refused by the Project IR
//! when the change set is applied. An answer that breaks any rule is
//! refused as a whole; nothing is repaired or guessed, and nothing is
//! retried. The model cannot approve the plan: it is added as a `draft` for
//! the user to review.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use text2create_ai::service::AiRequest;
use text2create_ai::{JsonOutput, Message, OutputFormat};
use text2create_ir::change::{ChangeSet, NewTask, Operation, Ref, TempId};
use text2create_ir::ids::{RecordRef, RequirementId};
use text2create_ir::model::{
    DecisionStatus, InputRef, ProjectDocument, RequirementStatus, TaskParams,
};
use text2create_ir::scalar::{Digest, DomainId, Kind, Text};
use text2create_ir::source::Source;
use text2create_tools::{Impact, Performer, PrepareError, Registry, json_schema};

use crate::requirements::{AnswerError, digest, model_source, refuse, text};

/// The version of the prompt and schema. Changing either changes it.
pub const PROMPT_VERSION: &str = "planning-v1";

/// The instructions to the model, kept in the repository for review.
pub const SYSTEM_PROMPT: &str = include_str!("../prompts/planning-v1.md");

/// The name of the structured output.
const OUTPUT_NAME: &str = "project_plan";

/// The most tasks of a generated plan.
pub const MAX_TASKS: usize = 30;

/// The most limitations of one answer.
pub const MAX_LIMITATIONS: usize = 5;

/// The most confirmed requirements sent to the model.
pub const MAX_REQUIREMENTS: usize = 100;

/// The most records of the design and files sent to the model.
pub const MAX_RECORDS: usize = 200;

/// The output tokens to ask for, at most the model's limit.
pub const OUTPUT_TOKENS: u32 = 16_000;

/// Why no plan can be requested for a project.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanningError {
    #[error("the project has no confirmed requirements; confirm the requirements to plan for")]
    NoConfirmedRequirements,
    #[error("the project has more than {MAX_REQUIREMENTS} confirmed requirements")]
    TooManyRequirements,
    #[error("no actions are available to plan with")]
    NoActions,
}

/// Why a model's plan cannot be used. The messages name the rule that was
/// broken, never the content of the answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the model's plan cannot be used: {0}")]
pub struct PlanAnswerError(String);

impl From<AnswerError> for PlanAnswerError {
    fn from(AnswerError(reason): AnswerError) -> Self {
        Self(reason)
    }
}

/// A request for a plan, for one state of a project.
#[derive(Debug, Clone)]
pub struct Prompt {
    request: AiRequest,
    digest: Digest,
    /// `R1`, `R2`, … to the confirmed requirements.
    requirements: BTreeMap<String, RequirementId>,
    /// `E1`, `A1`, … to the records of the design and files.
    records: BTreeMap<String, RecordRef>,
    /// The confirmed requirements and their revisions, the inputs of the
    /// change.
    inputs: Vec<InputRef>,
    /// The domains the project lists.
    declared: BTreeSet<String>,
}

impl Prompt {
    /// Builds the request for `document` with the actions of `registry`.
    pub fn new(document: &ProjectDocument, registry: &Registry) -> Result<Self, PlanningError> {
        let confirmed: Vec<_> = document
            .requirements
            .iter()
            .filter(|r| matches!(r.status, RequirementStatus::Confirmed { .. }))
            .collect();
        if confirmed.is_empty() {
            return Err(PlanningError::NoConfirmedRequirements);
        }
        if confirmed.len() > MAX_REQUIREMENTS {
            return Err(PlanningError::TooManyRequirements);
        }
        let actions: Vec<serde_json::Value> = latest_descriptors(registry)
            .map(|d| {
                serde_json::json!({
                    "id": d.id.as_str(),
                    "title": d.title,
                    "summary": d.summary,
                    "performer": match d.performer {
                        Performer::Program => "program",
                        Performer::Application => "application",
                    },
                    "uses_ai_model": d.permissions.ai_model,
                    "impact": match d.impact {
                        Impact::ReadOnly => "read_only",
                        Impact::ProjectChange => "project_change",
                        Impact::Consequential => "consequential",
                    },
                    "parameters": json_schema(&d.params),
                    "outputs": d.outputs.iter().map(|o| serde_json::json!({
                        "name": o.name,
                        "description": o.description,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        if actions.is_empty() {
            return Err(PlanningError::NoActions);
        }
        let action_ids: Vec<String> = actions
            .iter()
            .map(|a| a["id"].as_str().expect("an id").to_owned())
            .collect();

        let mut requirements = BTreeMap::new();
        let mut requirement_list = Vec::new();
        for (index, requirement) in confirmed.iter().enumerate() {
            let key = format!("R{}", index + 1);
            requirement_list.push(serde_json::json!({
                "ref": key,
                "kind": requirement.kind,
                "priority": requirement.priority,
                "title": requirement.title,
                "statement": requirement.statement,
                "acceptance": requirement.acceptance,
            }));
            requirements.insert(key, requirement.id);
        }
        let mut records = BTreeMap::new();
        let mut record_list = Vec::new();
        let entities = document
            .entities
            .iter()
            .filter(|e| !matches!(e.status, DecisionStatus::Rejected { .. }));
        for (index, entity) in entities.enumerate() {
            let key = format!("E{}", index + 1);
            record_list.push(serde_json::json!({
                "ref": key,
                "kind": entity.kind.as_str(),
                "name": entity.name,
            }));
            records.insert(key, RecordRef::Entity(entity.id));
        }
        for (index, artifact) in document.artifacts.iter().enumerate() {
            let key = format!("A{}", index + 1);
            record_list.push(serde_json::json!({
                "ref": key,
                "kind": artifact.kind.as_str(),
                "path": artifact.path.as_str(),
            }));
            records.insert(key, RecordRef::Artifact(artifact.id));
        }
        record_list.truncate(MAX_RECORDS);
        records.retain(|key, _| {
            record_list
                .iter()
                .any(|r| r["ref"].as_str() == Some(key.as_str()))
        });

        let context = serde_json::json!({
            "project": {
                "name": document.project.name,
                "description": document.project.description,
            },
            "requirements": requirement_list,
            "records": record_list,
            "actions": actions,
        });
        let schema = schema(&action_ids);
        // The digest covers everything that is sent.
        let digest = digest(
            serde_json::json!({
                "version": PROMPT_VERSION,
                "system": SYSTEM_PROMPT,
                "context": context,
                "schema": schema,
            })
            .to_string()
            .as_bytes(),
        );
        let request = AiRequest {
            system: Some(SYSTEM_PROMPT.to_owned()),
            messages: vec![Message::user(
                serde_json::to_string_pretty(&context).expect("JSON values serialize"),
            )],
            output: OutputFormat::Json(JsonOutput {
                name: OUTPUT_NAME.to_owned(),
                schema,
                require_schema: true,
            }),
            max_output_tokens: Some(OUTPUT_TOKENS),
        };
        let inputs = confirmed
            .iter()
            .map(|r| InputRef {
                record: RecordRef::Requirement(r.id),
                rev: Some(r.provenance.rev),
                digest: None,
            })
            .collect();
        Ok(Self {
            request,
            digest,
            requirements,
            records,
            inputs,
            declared: document
                .domains
                .iter()
                .map(|d| d.id.as_str().to_owned())
                .collect(),
        })
    }

    /// The request for the AI service. Lower `max_output_tokens` to the
    /// chosen model's limit if it is below [`OUTPUT_TOKENS`].
    pub fn request(&self) -> AiRequest {
        self.request.clone()
    }

    /// The digest of the prompt, recorded in the provenance record.
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The source to apply the change set of an answer with.
    pub fn source(
        &self,
        provider: &str,
        model: &str,
        answer: &str,
    ) -> Result<Source, PlanAnswerError> {
        Ok(model_source(&self.digest, provider, model, answer)?)
    }

    /// Validates the model's answer against the prompt and `registry`, which
    /// must be the registry the prompt was built with.
    pub fn interpret(
        &self,
        answer: &str,
        registry: &Registry,
    ) -> Result<PlanInterpretation, PlanAnswerError> {
        Ok(self.validate(answer, registry)?)
    }

    fn validate(
        &self,
        answer: &str,
        registry: &Registry,
    ) -> Result<PlanInterpretation, AnswerError> {
        let value = text2create_ir::strict::parse(answer.as_bytes())
            .or_else(|_| refuse("it is not valid JSON"))?;
        let answer: Answer = serde_json::from_value(value)
            .or_else(|_| refuse("it does not have the expected form"))?;
        if answer.limitations.len() > MAX_LIMITATIONS {
            return refuse(format!("it has more than {MAX_LIMITATIONS} limitations"));
        }
        let limitations = answer
            .limitations
            .into_iter()
            .map(|l| text::<300>("a limitation", l))
            .collect::<Result<Vec<_>, _>>()?;

        if !answer.feasible {
            if !answer.tasks.is_empty() || answer.goal.is_some() {
                return refuse("an infeasible plan has a goal or tasks");
            }
            let reason = answer
                .reason
                .ok_or_else(|| AnswerError("an infeasible plan has no reason".to_owned()))?;
            return Ok(PlanInterpretation::Infeasible {
                reason: text("the reason", reason)?,
                limitations,
            });
        }
        if answer.reason.is_some() {
            return refuse("a feasible plan has a reason why it is not feasible");
        }
        let goal = text::<500>(
            "the goal",
            answer
                .goal
                .ok_or_else(|| AnswerError("a feasible plan has no goal".to_owned()))?,
        )?;
        if answer.tasks.is_empty() {
            return refuse("a feasible plan has no tasks");
        }
        if answer.tasks.len() > MAX_TASKS {
            return refuse(format!("it has more than {MAX_TASKS} tasks"));
        }

        let mut keys = BTreeSet::new();
        for (index, task) in answer.tasks.iter().enumerate() {
            let valid = task.key.len() <= 32 && TempId::try_from(task.key.clone()).is_ok();
            if !valid {
                return refuse(format!(
                    "task {}: the key must be 1 to 32 letters, digits, `-`, or `_`",
                    index + 1
                ));
            }
            if !keys.insert(task.key.as_str()) {
                return refuse(format!("task {}: the key is used twice", index + 1));
            }
        }
        let referenced: BTreeSet<&str> = answer
            .tasks
            .iter()
            .flat_map(|t| t.depends_on.iter().map(String::as_str))
            .collect();

        let mut domains = BTreeSet::new();
        let mut tasks = Vec::with_capacity(answer.tasks.len());
        for (index, task) in answer.tasks.iter().enumerate() {
            let new_task =
                self.task(task, &keys, &referenced, registry)
                    .map_err(|AnswerError(reason)| {
                        AnswerError(format!("task {}: {reason}", index + 1))
                    })?;
            domains.insert(new_task.action.domain().to_owned());
            tasks.push(new_task);
        }

        let mut operations: Vec<Operation> = domains
            .into_iter()
            .filter(|d| d != text2create_ir::domain::CORE_DOMAIN && !self.declared.contains(d))
            .map(|d| {
                DomainId::try_from(d)
                    .map(|domain| Operation::DeclareDomain { domain })
                    .or_else(|_| refuse("an action belongs to an invalid domain"))
            })
            .collect::<Result<_, _>>()?;
        let task_count = tasks.len();
        operations.push(Operation::AddPlan {
            temp: None,
            goal,
            tasks,
        });
        let mut changes = ChangeSet::new(operations);
        changes.inputs = self.inputs.clone();
        Ok(PlanInterpretation::Plan {
            changes,
            tasks: task_count,
            limitations,
        })
    }

    fn task(
        &self,
        task: &TaskAnswer,
        keys: &BTreeSet<&str>,
        referenced: &BTreeSet<&str>,
        registry: &Registry,
    ) -> Result<NewTask, AnswerError> {
        let action = Kind::try_from(task.action.clone())
            .or_else(|_| refuse("the action is not an available action"))?;
        let params_value = text2create_ir::strict::parse(task.params.as_bytes())
            .or_else(|_| refuse("the parameters are not valid JSON"))?;
        let serde_json::Value::Object(object) = params_value.clone() else {
            return refuse("the parameters are not a JSON object");
        };
        let params = TaskParams::new(object)
            .or_else(|_| refuse("the parameters do not fit a task's parameters"))?;
        match registry.prepare(&action, None, &params_value) {
            Ok(_) => {}
            Err(PrepareError::UnknownTool { .. }) => {
                return refuse("the action is not an available action");
            }
            Err(PrepareError::InvalidParams { problems, .. }) => {
                // Pointers name the parameters; unknown names come from the
                // answer, so only the kinds of problems are reported.
                let problems: BTreeSet<String> =
                    problems.iter().map(|p| p.problem.to_string()).collect();
                return refuse(format!(
                    "the parameters do not match {}: {}",
                    action.as_str(),
                    problems.into_iter().collect::<Vec<_>>().join("; ")
                ));
            }
            Err(PrepareError::Refused { error, .. }) => {
                return refuse(format!(
                    "{} refused the parameters: {error}",
                    action.as_str()
                ));
            }
            Err(PrepareError::Undeclared { .. }) => {
                return refuse(format!(
                    "{} cannot prepare a run for these parameters",
                    action.as_str()
                ));
            }
        }
        let mut depends_on = Vec::new();
        for key in &task.depends_on {
            if key == &task.key || !keys.contains(key.as_str()) {
                return refuse("it depends on a task that is not another task of the plan");
            }
            let temp = TempId::try_from(key.clone()).expect("checked above");
            let dependency = Ref::Temp(temp);
            if depends_on.contains(&dependency) {
                return refuse("it lists a dependency twice");
            }
            depends_on.push(dependency);
        }
        let mut inputs = Vec::new();
        for key in &task.inputs {
            let record = self
                .records
                .get(key)
                .ok_or_else(|| AnswerError("an input is not a listed record".to_owned()))?;
            if inputs.contains(&Ref::Id(*record)) {
                return refuse("it lists an input twice");
            }
            inputs.push(Ref::Id(*record));
        }
        let mut addresses = Vec::new();
        for key in &task.addresses {
            let requirement = self.requirements.get(key).ok_or_else(|| {
                AnswerError("it addresses a requirement that is not listed".to_owned())
            })?;
            if addresses.contains(&Ref::Id(*requirement)) {
                return refuse("it addresses a requirement twice");
            }
            addresses.push(Ref::Id(*requirement));
        }
        let temp = referenced
            .contains(task.key.as_str())
            .then(|| TempId::try_from(task.key.clone()).expect("checked above"));
        Ok(NewTask {
            temp,
            title: text("the title", task.title.clone())?,
            action,
            params,
            depends_on,
            inputs,
            expected_outputs: Vec::new(),
            addresses,
        })
    }
}

/// The result of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanInterpretation {
    /// A plan was made.
    Plan {
        /// Declares the domains of the plan's actions that the project does
        /// not list yet, then adds the plan as a `draft`.
        changes: ChangeSet,
        /// The number of tasks.
        tasks: usize,
        /// Work that the requirements need but no available action does.
        /// Not stored in the Project IR.
        limitations: Vec<Text<300>>,
    },
    /// No plan can be made with the available actions. Nothing is added.
    Infeasible {
        reason: Text<500>,
        limitations: Vec<Text<300>>,
    },
}

/// The model's answer, as the schema describes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    feasible: bool,
    reason: Option<String>,
    goal: Option<String>,
    tasks: Vec<TaskAnswer>,
    limitations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskAnswer {
    key: String,
    title: String,
    action: String,
    params: String,
    depends_on: Vec<String>,
    inputs: Vec<String>,
    addresses: Vec<String>,
}

/// The latest version of every tool of the registry.
fn latest_descriptors(
    registry: &Registry,
) -> impl Iterator<Item = &text2create_tools::ToolDescriptor> {
    let mut latest: BTreeMap<&str, &text2create_tools::ToolDescriptor> = BTreeMap::new();
    for descriptor in registry.descriptors() {
        let entry = latest.entry(descriptor.id.as_str()).or_insert(descriptor);
        if descriptor.version > entry.version {
            *entry = descriptor;
        }
    }
    latest.into_values()
}

/// The JSON schema of the answer, in the subset of JSON Schema that
/// providers accept for constrained output. `params` is a string with a
/// JSON object, because each action has its own parameters and constrained
/// output does not allow objects with free-form properties.
pub fn schema(actions: &[String]) -> serde_json::Value {
    let string = serde_json::json!({ "type": "string" });
    let strings = serde_json::json!({ "type": "array", "items": { "type": "string" } });
    let nullable_string = serde_json::json!({ "type": ["string", "null"] });
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["feasible", "reason", "goal", "tasks", "limitations"],
        "properties": {
            "feasible": { "type": "boolean" },
            "reason": nullable_string,
            "goal": nullable_string,
            "tasks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["key", "title", "action", "params", "depends_on", "inputs", "addresses"],
                    "properties": {
                        "key": string,
                        "title": string,
                        "action": { "type": "string", "enum": actions },
                        "params": string,
                        "depends_on": strings,
                        "inputs": strings,
                        "addresses": strings
                    }
                }
            },
            "limitations": strings
        }
    })
}
