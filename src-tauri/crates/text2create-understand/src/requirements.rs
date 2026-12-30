//! Requirement extraction (#20): a project description becomes proposed
//! requirements in the Project IR, or an explicit "not supported yet".
//!
//! [`Prompt::new`] checks the description and builds the request for the AI
//! service. [`Prompt::interpret`] validates the model's answer and turns it
//! into an [`Interpretation`]: for a supported project, a change set that
//! adds `proposed` requirements and the open questions the model found; for
//! another project, the reason it is not supported. [`Prompt::source`] is
//! the source to apply the change set with.
//!
//! The answer is validated strictly: it is parsed with the strict JSON
//! parser of the Project IR, unknown fields are refused, every text must fit
//! its IR type, the counts are limited, and a requirement that claims to come
//! from the user must quote the description exactly (whitespace aside). An
//! answer that breaks any rule is refused as a whole; nothing is repaired or
//! guessed. The model cannot set a requirement's status, identifiers, or
//! provenance: those are not part of the answer, and every requirement is
//! added as `proposed` for the user to confirm.

use serde::Deserialize;
use sha2::Digest as _;
use text2create_ai::service::AiRequest;
use text2create_ai::{JsonOutput, Message, OutputFormat};
use text2create_ir::change::{ChangeSet, Operation};
use text2create_ir::model::{ModelInvocation, Priority, RequirementKind, RequirementOrigin};
use text2create_ir::scalar::{Digest, Text};
use text2create_ir::source::Source;

/// The version of the prompt and schema. Changing either changes it.
pub const PROMPT_VERSION: &str = "requirements-v3";

/// The instructions to the model, kept in the repository for review.
pub const SYSTEM_PROMPT: &str = include_str!("../prompts/requirements-v3.md");

/// The name of the structured output.
const OUTPUT_NAME: &str = "project_requirements";

/// The most characters of a description.
pub const MAX_DESCRIPTION_CHARS: usize = 4_000;

/// The most requirements of one answer.
pub const MAX_REQUIREMENTS: usize = 25;

/// The most acceptance criteria of one requirement.
pub const MAX_ACCEPTANCE: usize = 10;

/// The most open questions of one answer.
pub const MAX_OPEN_QUESTIONS: usize = 10;

/// The output tokens to ask for, at most the model's limit. Reasoning models
/// count their reasoning against it.
pub const OUTPUT_TOKENS: u32 = 16_000;

/// A domain that Text2Create supports (the MVP scope in the README). The
/// Project IR has no schemas for them yet (#30, #44), so they are reported
/// but not declared in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Electronics,
    Embedded,
    Robotics,
    /// 3D parts modeled in OpenSCAD (ADR-0036).
    Cad3d,
}

impl Domain {
    /// The identifier, such as `electronics`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Electronics => "electronics",
            Self::Embedded => "embedded",
            Self::Robotics => "robotics",
            Self::Cad3d => "cad3d",
        }
    }
}

/// Why a description cannot be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DescriptionError {
    #[error("the description is empty")]
    Empty,
    #[error("the description is longer than {MAX_DESCRIPTION_CHARS} characters")]
    TooLong,
    #[error("the description contains control characters other than line breaks")]
    ControlCharacters,
}

/// Why a model's answer cannot be used. The messages name the rule that was
/// broken, never the content of the answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the model's requirements cannot be used: {0}")]
pub struct AnswerError(pub(crate) String);

pub(crate) fn refuse<T>(reason: impl Into<String>) -> Result<T, AnswerError> {
    Err(AnswerError(reason.into()))
}

/// A request for requirement extraction, for one description.
#[derive(Debug, Clone)]
pub struct Prompt {
    description: String,
    request: AiRequest,
    digest: Digest,
}

impl Prompt {
    /// Checks a description and builds its request. Line breaks are
    /// normalized to `\n` and surrounding whitespace is removed.
    pub fn new(description: &str) -> Result<Self, DescriptionError> {
        let description = description.replace("\r\n", "\n").trim().to_owned();
        if description.is_empty() {
            return Err(DescriptionError::Empty);
        }
        if description.chars().count() > MAX_DESCRIPTION_CHARS {
            return Err(DescriptionError::TooLong);
        }
        if description.chars().any(|c| c.is_control() && c != '\n') {
            return Err(DescriptionError::ControlCharacters);
        }
        let schema = schema();
        // The prompt digest covers everything that is sent: the version,
        // the instructions, the description, and the schema.
        let digest = digest(
            serde_json::json!({
                "version": PROMPT_VERSION,
                "system": SYSTEM_PROMPT,
                "description": description,
                "schema": schema,
            })
            .to_string()
            .as_bytes(),
        );
        let request = AiRequest {
            system: Some(SYSTEM_PROMPT.to_owned()),
            // The description is the only user message: instructions and
            // data are kept apart.
            messages: vec![Message::user(description.clone())],
            output: OutputFormat::Json(JsonOutput {
                name: OUTPUT_NAME.to_owned(),
                schema,
                require_schema: true,
            }),
            max_output_tokens: Some(OUTPUT_TOKENS),
        };
        Ok(Self {
            description,
            request,
            digest,
        })
    }

    /// The description as it is sent.
    pub fn description(&self) -> &str {
        &self.description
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

    /// The source to apply the change set of an answer with: a model
    /// interpretation by `provider` and `model`, with the digests of the
    /// prompt and the answer's text.
    pub fn source(&self, provider: &str, model: &str, answer: &str) -> Result<Source, AnswerError> {
        model_source(&self.digest, provider, model, answer)
    }

    /// Validates the model's answer, the text of a complete response, and
    /// turns it into an [`Interpretation`].
    pub fn interpret(&self, answer: &str) -> Result<Interpretation, AnswerError> {
        // The parser's messages can quote the answer, so they are not used.
        let value = text2create_ir::strict::parse(answer.as_bytes())
            .or_else(|_| refuse("it is not valid JSON"))?;
        let answer: Answer = serde_json::from_value(value)
            .or_else(|_| refuse("it does not have the expected form"))?;
        let mut domains = answer.domains;
        domains.sort();
        domains.dedup();

        if !answer.supported {
            if !answer.requirements.is_empty() || !answer.open_questions.is_empty() {
                return refuse("an unsupported project has requirements or questions");
            }
            let reason = answer
                .unsupported_reason
                .ok_or_else(|| AnswerError("an unsupported project has no reason".to_owned()))?;
            return Ok(Interpretation::Unsupported {
                domains,
                reason: text("the reason", reason)?,
            });
        }

        if domains.is_empty() {
            return refuse("a supported project has no domain");
        }
        if answer.unsupported_reason.is_some() {
            return refuse("a supported project has a reason why it is not supported");
        }
        if answer.requirements.is_empty() {
            return refuse("a supported project has no requirements");
        }
        if answer.requirements.len() > MAX_REQUIREMENTS {
            return refuse(format!("it has more than {MAX_REQUIREMENTS} requirements"));
        }
        if answer.open_questions.len() > MAX_OPEN_QUESTIONS {
            return refuse(format!(
                "it has more than {MAX_OPEN_QUESTIONS} open questions"
            ));
        }

        let searchable = collapse_whitespace(&self.description);
        let mut operations = Vec::with_capacity(answer.requirements.len());
        for (index, requirement) in answer.requirements.into_iter().enumerate() {
            let operation =
                requirement
                    .into_operation(&searchable)
                    .map_err(|AnswerError(reason)| {
                        AnswerError(format!("requirement {}: {reason}", index + 1))
                    })?;
            operations.push(operation);
        }
        let open_questions = answer
            .open_questions
            .into_iter()
            .enumerate()
            .map(|(index, q)| {
                q.into_question().map_err(|AnswerError(reason)| {
                    AnswerError(format!("open question {}: {reason}", index + 1))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Interpretation::Supported {
            domains,
            changes: ChangeSet::new(operations),
            open_questions,
        })
    }
}

/// The result of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interpretation {
    /// The project belongs to supported domains.
    Supported {
        /// The domains the project needs.
        domains: Vec<Domain>,
        /// Adds the requirements, each `proposed`.
        changes: ChangeSet,
        /// Missing or unclear information, most important first. Not stored
        /// in the Project IR; the clarification flow asks them
        /// ([`crate::clarification`]).
        open_questions: Vec<OpenQuestion>,
    },
    /// The project is not supported yet. Nothing is added to the project.
    Unsupported {
        /// The supported domains the description touches, if any.
        domains: Vec<Domain>,
        /// Why, for the user.
        reason: Text<500>,
    },
}

/// A question about missing or unclear information.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenQuestion {
    pub question: Text<500>,
    /// Why the answer matters.
    pub reason: Text<500>,
    /// The answer the model suggests if the user does not know. It is only
    /// shown to the user, never applied without the user's choice.
    pub default: Option<Text<500>>,
}

/// The model's answer, as the schema describes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    supported: bool,
    domains: Vec<Domain>,
    unsupported_reason: Option<String>,
    requirements: Vec<RequirementAnswer>,
    open_questions: Vec<QuestionAnswer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequirementAnswer {
    kind: RequirementKind,
    priority: Priority,
    title: String,
    statement: String,
    origin: OriginAnswer,
    quote: Option<String>,
    rationale: Option<String>,
    acceptance: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OriginAnswer {
    User,
    Inferred,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionAnswer {
    question: String,
    reason: String,
    default: Option<String>,
}

impl QuestionAnswer {
    pub(crate) fn into_question(self) -> Result<OpenQuestion, AnswerError> {
        Ok(OpenQuestion {
            question: text("the question", self.question)?,
            reason: text("the reason", self.reason)?,
            default: self
                .default
                .map(|default| text("the default", default))
                .transpose()?,
        })
    }
}

impl RequirementAnswer {
    fn into_operation(self, description: &str) -> Result<Operation, AnswerError> {
        let origin = match (self.origin, self.quote, self.rationale) {
            (OriginAnswer::User, Some(quote), None) => {
                let quote = text::<2000>("the quote", quote)?;
                if !description.contains(&collapse_whitespace(quote.as_str())) {
                    return refuse("the quote is not part of the description");
                }
                RequirementOrigin::User { quote }
            }
            (OriginAnswer::Inferred, None, Some(rationale)) => RequirementOrigin::Inferred {
                rationale: text("the rationale", rationale)?,
            },
            (OriginAnswer::User, _, _) => {
                return refuse("a requirement from the user needs a quote and no rationale");
            }
            (OriginAnswer::Inferred, _, _) => {
                return refuse("an inferred requirement needs a rationale and no quote");
            }
        };
        if self.acceptance.len() > MAX_ACCEPTANCE {
            return refuse(format!(
                "it has more than {MAX_ACCEPTANCE} acceptance criteria"
            ));
        }
        let acceptance = self
            .acceptance
            .into_iter()
            .map(|criterion| text("an acceptance criterion", criterion))
            .collect::<Result<_, _>>()?;
        Ok(Operation::AddRequirement {
            temp: None,
            kind: self.kind,
            priority: self.priority,
            title: text("the title", self.title)?,
            statement: text("the statement", self.statement)?,
            origin,
            acceptance,
        })
    }
}

/// A text of the answer as an IR text: surrounding whitespace is removed;
/// empty, too long, or control characters are refused.
pub(crate) fn text<const MAX: usize>(what: &str, value: String) -> Result<Text<MAX>, AnswerError> {
    Text::try_from(value.trim().to_owned()).or_else(|_| {
        refuse(format!(
            "{what} must be 1 to {MAX} characters without control characters"
        ))
    })
}

/// A model interpretation by `provider` and `model`, with the digest of the
/// prompt and of the answer's text.
pub(crate) fn model_source(
    prompt_digest: &Digest,
    provider: &str,
    model: &str,
    answer: &str,
) -> Result<Source, AnswerError> {
    let provider = Text::<64>::try_from(provider.to_owned())
        .or_else(|_| refuse("the provider identifier cannot be recorded"))?;
    let model = Text::<128>::try_from(model.to_owned())
        .or_else(|_| refuse("the model identifier cannot be recorded"))?;
    Ok(Source::model_interpretation(
        provider,
        model,
        ModelInvocation {
            prompt_digest: prompt_digest.clone(),
            response_digest: digest(answer.as_bytes()),
        },
    ))
}

/// Replaces every run of whitespace with one space, so that a quote matches
/// across line breaks.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn digest(bytes: &[u8]) -> Digest {
    let hash = sha2::Sha256::digest(bytes);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    Digest::try_from(format!("sha256:{hex}")).expect("a SHA-256 digest is valid")
}

/// The schema of a question with a suggested default, shared with the
/// clarification answer.
pub(crate) fn question_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["question", "reason", "default"],
        "properties": {
            "question": { "type": "string" },
            "reason": { "type": "string" },
            "default": { "type": ["string", "null"] }
        }
    })
}

/// The JSON schema of the answer. It follows the subset of JSON Schema that
/// providers accept for constrained output: every property is required,
/// optional values are nullable, and no other properties are allowed.
/// Lengths and counts are not in the schema; they are checked here.
pub fn schema() -> serde_json::Value {
    let string = serde_json::json!({ "type": "string" });
    let nullable_string = serde_json::json!({ "type": ["string", "null"] });
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["supported", "domains", "unsupported_reason", "requirements", "open_questions"],
        "properties": {
            "supported": { "type": "boolean" },
            "domains": {
                "type": "array",
                "items": { "type": "string", "enum": ["electronics", "embedded", "robotics", "cad3d"] }
            },
            "unsupported_reason": nullable_string,
            "requirements": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "priority", "title", "statement", "origin", "quote", "rationale", "acceptance"],
                    "properties": {
                        "kind": {
                            "type": "string",
                            "enum": ["functional", "performance", "constraint", "interface", "safety"]
                        },
                        "priority": { "type": "string", "enum": ["must", "should", "could"] },
                        "title": string,
                        "statement": string,
                        "origin": { "type": "string", "enum": ["user", "inferred"] },
                        "quote": nullable_string,
                        "rationale": nullable_string,
                        "acceptance": { "type": "array", "items": string }
                    }
                }
            },
            "open_questions": { "type": "array", "items": question_schema() }
        }
    })
}
