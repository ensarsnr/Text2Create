//! OpenSCAD model generation (#102, ADR-0036): the confirmed requirements of
//! a project become the OpenSCAD source of a part, for the task
//! `cad3d.generate_scad` of an approved plan.
//!
//! [`Prompt::new`] collects the project's name and description, its
//! confirmed requirements, the task's title, and the file to write, and
//! builds the request for the AI service. [`Prompt::interpret`] validates
//! the model's answer: strict JSON with no unknown fields, source that
//! reads no other file ([`text2create_domains::cad3d::scad::check_source`]),
//! and named parameters that the source assigns. [`Prompt::source`] is the
//! provenance source of the written file: the model, in the task's run.
//!
//! An answer that breaks any rule is refused as a whole; nothing is
//! repaired or retried. Whether the source renders, and whether the part
//! meets the requirements, is not decided here: OpenSCAD renders it, and
//! the mesh is checked afterwards.

use std::collections::BTreeSet;

use serde::Deserialize;
use text2create_ai::service::AiRequest;
use text2create_ai::{JsonOutput, Message, OutputFormat};
use text2create_domains::cad3d::scad::check_source;
use text2create_ir::ids::{RecordRef, TaskId, TaskRunId};
use text2create_ir::model::{InputRef, ModelInvocation, ProjectDocument, RequirementStatus};
use text2create_ir::scalar::{Digest, ProjectPath, Text};
use text2create_ir::source::Source;

use crate::requirements::{AnswerError, digest, refuse, text};

/// The version of the prompt and schema. Changing either changes it.
pub const PROMPT_VERSION: &str = "scad-v1";

/// The instructions to the model, kept in the repository for review.
pub const SYSTEM_PROMPT: &str = include_str!("../prompts/scad-v1.md");

/// The name of the structured output.
const OUTPUT_NAME: &str = "openscad_model";

/// The most named parameters of a model.
pub const MAX_PARAMETERS: usize = 30;

/// The most confirmed requirements sent to the model.
pub const MAX_REQUIREMENTS: usize = 100;

/// The output tokens to ask for, at most the model's limit.
pub const OUTPUT_TOKENS: u32 = 16_000;

/// Why no model can be requested for a project.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelingError {
    #[error("the project has no confirmed requirements; confirm the requirements of the part")]
    NoConfirmedRequirements,
    #[error("the project has more than {MAX_REQUIREMENTS} confirmed requirements")]
    TooManyRequirements,
}

/// Why a model's answer cannot be used. The messages name the rule that was
/// broken, never the content of the answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the model's 3D model cannot be used: {0}")]
pub struct ScadAnswerError(String);

impl From<AnswerError> for ScadAnswerError {
    fn from(AnswerError(reason): AnswerError) -> Self {
        Self(reason)
    }
}

/// What the model answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScadInterpretation {
    /// The model wrote the part.
    Model(ScadModel),
    /// The model says the requirements do not describe a part it can model,
    /// and why.
    Infeasible { reason: Text<300> },
}

/// The OpenSCAD source of a part and its named parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScadModel {
    pub source: String,
    pub parameters: Vec<ScadParameter>,
}

/// A value of the source that the user can change, such as `width = 80;`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScadParameter {
    pub name: String,
    pub value: Text<64>,
    pub description: Text<200>,
}

/// A request for the OpenSCAD source of a part, for one state of a project.
#[derive(Debug, Clone)]
pub struct Prompt {
    request: AiRequest,
    digest: Digest,
    /// The confirmed requirements and their revisions, the inputs of the
    /// written file.
    inputs: Vec<InputRef>,
}

impl Prompt {
    /// Builds the request for the task titled `task` of `document`, which
    /// writes `path`.
    pub fn new(
        document: &ProjectDocument,
        task: &str,
        path: &ProjectPath,
    ) -> Result<Self, ModelingError> {
        let confirmed: Vec<_> = document
            .requirements
            .iter()
            .filter(|r| matches!(r.status, RequirementStatus::Confirmed { .. }))
            .collect();
        if confirmed.is_empty() {
            return Err(ModelingError::NoConfirmedRequirements);
        }
        if confirmed.len() > MAX_REQUIREMENTS {
            return Err(ModelingError::TooManyRequirements);
        }
        let requirements: Vec<serde_json::Value> = confirmed
            .iter()
            .map(|r| {
                serde_json::json!({
                    "kind": r.kind,
                    "priority": r.priority,
                    "title": r.title,
                    "statement": r.statement,
                    "acceptance": r.acceptance,
                })
            })
            .collect();
        let context = serde_json::json!({
            "project": {
                "name": document.project.name,
                "description": document.project.description,
            },
            "task": task,
            "file": path.as_str(),
            "requirements": requirements,
        });
        let schema = schema();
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
            inputs,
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

    /// The records the written file is derived from: the confirmed
    /// requirements at their revisions.
    pub fn inputs(&self) -> Vec<InputRef> {
        self.inputs.clone()
    }

    /// The source of the written file: `model` of `provider` wrote it with
    /// `answer` in the run `run` of the task `task`.
    pub fn source(
        &self,
        provider: &str,
        model: &str,
        answer: &str,
        task: TaskId,
        run: TaskRunId,
    ) -> Result<Source, ScadAnswerError> {
        let provider = Text::<64>::try_from(provider.to_owned())
            .map_err(|_| ScadAnswerError("the provider identifier cannot be recorded".into()))?;
        let model = Text::<128>::try_from(model.to_owned())
            .map_err(|_| ScadAnswerError("the model identifier cannot be recorded".into()))?;
        Ok(Source::model_task_run(
            provider,
            model,
            ModelInvocation {
                prompt_digest: self.digest.clone(),
                response_digest: digest(answer.as_bytes()),
            },
            task,
            run,
        ))
    }

    /// Validates the model's answer.
    pub fn interpret(&self, answer: &str) -> Result<ScadInterpretation, ScadAnswerError> {
        Ok(validate(answer)?)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    feasible: bool,
    reason: Option<String>,
    source: Option<String>,
    parameters: Vec<ParameterAnswer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParameterAnswer {
    name: String,
    value: String,
    description: String,
}

fn validate(answer: &str) -> Result<ScadInterpretation, AnswerError> {
    let value = text2create_ir::strict::parse(answer.as_bytes())
        .or_else(|_| refuse("it is not valid JSON"))?;
    let answer: Answer =
        serde_json::from_value(value).or_else(|_| refuse("it does not have the expected form"))?;
    if !answer.feasible {
        if answer.source.is_some() || !answer.parameters.is_empty() {
            return refuse("an infeasible model has source or parameters");
        }
        let reason = answer
            .reason
            .ok_or_else(|| AnswerError("an infeasible model has no reason".to_owned()))?;
        return Ok(ScadInterpretation::Infeasible {
            reason: text("the reason", reason)?,
        });
    }
    if answer.reason.is_some() {
        return refuse("a feasible model has a reason why it is not feasible");
    }
    let source = answer
        .source
        .ok_or_else(|| AnswerError("a feasible model has no source".to_owned()))?;
    if let Err(error) = check_source(&source) {
        return refuse(error.to_string());
    }
    if answer.parameters.len() > MAX_PARAMETERS {
        return refuse(format!("it has more than {MAX_PARAMETERS} parameters"));
    }
    let assigned = assigned_names(&source);
    let mut names = BTreeSet::new();
    let mut parameters = Vec::with_capacity(answer.parameters.len());
    for (index, parameter) in answer.parameters.into_iter().enumerate() {
        let which = index + 1;
        if !is_identifier(&parameter.name) {
            return refuse(format!(
                "parameter {which}: the name must be 1 to 32 letters, digits, or `_`, \
                 not starting with a digit, after an optional `$`"
            ));
        }
        if !names.insert(parameter.name.clone()) {
            return refuse(format!("parameter {which}: the name is used twice"));
        }
        if !assigned.contains(parameter.name.as_str()) {
            return refuse(format!(
                "parameter {which}: the source does not assign it at the start of a line"
            ));
        }
        parameters.push(ScadParameter {
            name: parameter.name,
            value: text("a parameter's value", parameter.value)?,
            description: text("a parameter's description", parameter.description)?,
        });
    }
    Ok(ScadInterpretation::Model(ScadModel { source, parameters }))
}

/// `[A-Za-z_][A-Za-z0-9_]*`, at most 32 bytes, or an OpenSCAD special
/// variable such as `$fn`: the same after a `$`.
fn is_identifier(name: &str) -> bool {
    let rest = name.strip_prefix('$').unwrap_or(name);
    (1..=32).contains(&name.len())
        && !rest.is_empty()
        && !rest.as_bytes()[0].is_ascii_digit()
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The names assigned at the start of a line, such as `width` in
/// `width = 80; // mm`.
fn assigned_names(source: &str) -> BTreeSet<&str> {
    source
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.trim_start().split_once('=')?;
            let name = name.trim_end();
            (is_identifier(name) && !rest.starts_with('=')).then_some(name)
        })
        .collect()
}

/// The JSON schema of the answer.
pub fn schema() -> serde_json::Value {
    let string = serde_json::json!({ "type": "string" });
    let nullable_string = serde_json::json!({ "type": ["string", "null"] });
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["feasible", "reason", "source", "parameters"],
        "properties": {
            "feasible": { "type": "boolean" },
            "reason": nullable_string,
            "source": nullable_string,
            "parameters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "value", "description"],
                    "properties": {
                        "name": string,
                        "value": string,
                        "description": string
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(source: &str, parameters: serde_json::Value) -> String {
        serde_json::json!({
            "feasible": true,
            "reason": null,
            "source": source,
            "parameters": parameters,
        })
        .to_string()
    }

    const BOX: &str = "width = 80; // mm\ndepth = 60;\nheight = 40;\n\
                       difference() { cube([width, depth, height]); }\n";

    #[test]
    fn a_self_contained_model_with_assigned_parameters_is_accepted() {
        let result = validate(&answer(
            BOX,
            serde_json::json!([
                { "name": "width", "value": "80", "description": "Outer width in mm" },
                { "name": "height", "value": "40", "description": "Outer height in mm" }
            ]),
        ))
        .unwrap();
        let ScadInterpretation::Model(model) = result else {
            panic!("a model");
        };
        assert_eq!(model.source, BOX);
        assert_eq!(model.parameters.len(), 2);
        assert_eq!(model.parameters[0].name, "width");
        assert_eq!(model.parameters[1].value.as_str(), "40");
    }

    #[test]
    fn source_that_reads_files_or_unknown_parameters_are_refused() {
        let error = validate(&answer(
            "include <secret.scad>\ncube(1);",
            serde_json::json!([]),
        ))
        .unwrap_err();
        assert!(error.0.contains("`include` on line 1"), "{}", error.0);
        assert!(!error.0.contains("secret"));

        for (parameters, expected) in [
            (
                serde_json::json!([{ "name": "length", "value": "1", "description": "d" }]),
                "does not assign it",
            ),
            (
                serde_json::json!([
                    { "name": "width", "value": "1", "description": "d" },
                    { "name": "width", "value": "2", "description": "d" }
                ]),
                "used twice",
            ),
            (
                serde_json::json!([{ "name": "9w", "value": "1", "description": "d" }]),
                "the name must be",
            ),
            (
                serde_json::json!([{ "name": "width", "value": "", "description": "d" }]),
                "value must be",
            ),
        ] {
            let error = validate(&answer(BOX, parameters)).unwrap_err();
            assert!(error.0.contains(expected), "{}", error.0);
        }
        // Special variables such as `$fn` are parameters too.
        let source = format!("{BOX}$fn = 48;\n");
        assert!(
            validate(&answer(
                &source,
                serde_json::json!([{ "name": "$fn", "value": "48", "description": "Facets of round shapes" }]),
            ))
            .is_ok()
        );
        assert!(!is_identifier("$"));
        assert!(!is_identifier("$$fn"));
        assert!(!is_identifier("$1"));
        // A comparison is not an assignment.
        assert_eq!(
            assigned_names("width == 3;\n  height=2;")
                .into_iter()
                .collect::<Vec<_>>(),
            ["height"]
        );
    }

    #[test]
    fn infeasible_and_malformed_answers() {
        let infeasible = serde_json::json!({
            "feasible": false,
            "reason": "The requirements describe software, not a part.",
            "source": null,
            "parameters": []
        })
        .to_string();
        assert!(matches!(
            validate(&infeasible).unwrap(),
            ScadInterpretation::Infeasible { .. }
        ));
        for bad in [
            "not json".to_owned(),
            "{\"feasible\": true}".to_owned(),
            serde_json::json!({
                "feasible": true, "reason": null, "source": null, "parameters": []
            })
            .to_string(),
            serde_json::json!({
                "feasible": false, "reason": "no", "source": "cube(1);", "parameters": []
            })
            .to_string(),
            serde_json::json!({
                "feasible": true, "reason": null, "source": "cube(1);", "parameters": [],
                "extra": 1
            })
            .to_string(),
            // A repeated key.
            "{\"feasible\": true, \"feasible\": true, \"reason\": null, \
             \"source\": \"cube(1);\", \"parameters\": []}"
                .to_owned(),
        ] {
            assert!(validate(&bad).is_err(), "{bad}");
        }
    }
}
