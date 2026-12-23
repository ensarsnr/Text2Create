//! Clarification questions (#21): the user answers questions about missing
//! or unclear information, and the answers update the requirements.
//!
//! A [`Session`] starts with the open questions of requirement extraction
//! and shows at most [`MAX_QUESTIONS_PER_ROUND`] of them. In each round the
//! user replies to every shown question: with an answer, by accepting the
//! suggested default, or by skipping it. [`Session::round`] builds the
//! request for the round from the description, the current requirements,
//! and the replies; [`Round::interpret`] validates the model's answer and
//! turns it into a change set and further questions; [`Session::advance`]
//! records the round once its change set has been applied.
//!
//! The answer is validated strictly, as in requirement extraction: strict
//! JSON, no unknown fields, IR text limits, and limited counts. Every change
//! must name a question answered in this round, and Rust, not the model,
//! sets the requirement's origin to that question and answer, so the change
//! is traceable to the user's words. The model can only add requirements or
//! edit `proposed` requirements that were sent to it; the edited
//! requirements are the inputs of the change set, pinned to their revision.
//! A model-suggested default is only shown to the user and is used as an
//! answer only when the user accepts it.
//!
//! The loop ends: a question that was asked once is never shown again (its
//! text is compared after normalization), and the session is complete when
//! the model says nothing important is missing, when it has no new
//! question, when the user finishes, or after [`MAX_ROUNDS`] rounds.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::json;
use text2create_ai::service::AiRequest;
use text2create_ai::{JsonOutput, Message, OutputFormat};
use text2create_ir::change::{ChangeSet, Operation, Ref};
use text2create_ir::ids::{RecordRef, RequirementId};
use text2create_ir::model::{
    InputRef, Priority, ProjectDocument, RequirementKind, RequirementOrigin, RequirementStatus,
};
use text2create_ir::scalar::{Digest, Text};
use text2create_ir::source::Source;

use crate::requirements::{
    AnswerError, MAX_ACCEPTANCE, OUTPUT_TOKENS, OpenQuestion, QuestionAnswer, digest, model_source,
    question_schema, refuse, text,
};

/// The version of the prompt and schema. Changing either changes it.
pub const PROMPT_VERSION: &str = "clarification-v1";

/// The instructions to the model, kept in the repository for review.
pub const SYSTEM_PROMPT: &str = include_str!("../prompts/clarification-v1.md");

/// The name of the structured output.
const OUTPUT_NAME: &str = "clarification_round";

/// The most questions shown at once.
pub const MAX_QUESTIONS_PER_ROUND: usize = 3;

/// The most rounds of a session. The last round asks no further questions.
pub const MAX_ROUNDS: usize = 5;

/// The most changes of one answer.
pub const MAX_CHANGES: usize = 25;

/// A question shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Unique within the session, from 1.
    pub id: u32,
    pub question: Text<500>,
    /// Why the answer matters.
    pub reason: Text<500>,
    /// The answer the model suggests if the user does not know.
    pub default: Option<Text<500>>,
}

/// The user's reply to a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Answer(Text<2000>),
    /// Use the suggested default as the answer.
    UseDefault,
    /// Do not answer; the question is not asked again.
    Skip,
}

/// Why the replies of a round cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    #[error("no questions are open")]
    Complete,
    #[error("question {0} is not open")]
    NotOpen(u32),
    #[error("question {0} has more than one reply")]
    Repeated(u32),
    #[error("question {0} has no reply")]
    Missing(u32),
    #[error("question {0} has no default")]
    NoDefault(u32),
}

/// The round was prepared before another round of the session was
/// recorded, so its result is not used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the questions changed while the answers were processed")]
pub struct StaleRound;

#[derive(Debug, Clone)]
enum State {
    Open,
    Answered(Text<2000>),
    Skipped,
}

#[derive(Debug, Clone)]
struct Asked {
    question: Question,
    state: State,
}

/// The clarification of one project description.
#[derive(Debug, Clone)]
pub struct Session {
    description: String,
    asked: Vec<Asked>,
    /// Questions found before that were not shown yet. They are sent with
    /// the next round so that the model can ask them.
    backlog: Vec<OpenQuestion>,
    rounds: usize,
    complete: bool,
}

impl Session {
    /// Starts with the open questions of requirement extraction, most
    /// important first, for the description as it was sent.
    pub fn start(description: &str, open_questions: Vec<OpenQuestion>) -> Self {
        let mut session = Self {
            description: description.to_owned(),
            asked: Vec::new(),
            backlog: Vec::new(),
            rounds: 0,
            complete: false,
        };
        let rest = session.show(open_questions);
        session.backlog = rest;
        session
    }

    /// The questions waiting for replies.
    pub fn questions(&self) -> Vec<Question> {
        self.asked
            .iter()
            .filter(|a| matches!(a.state, State::Open))
            .map(|a| a.question.clone())
            .collect()
    }

    /// Whether the clarification has ended.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// The number of rounds recorded.
    pub fn rounds(&self) -> usize {
        self.rounds
    }

    /// Builds the round for `replies`, which must reply to every open
    /// question once. With `finish`, or in the last round, the model is told
    /// not to ask further questions. `document` is the project the changes
    /// will be applied to.
    pub fn round(
        &self,
        replies: Vec<(u32, Reply)>,
        finish: bool,
        document: &ProjectDocument,
    ) -> Result<Round, ReplyError> {
        if self.complete {
            return Err(ReplyError::Complete);
        }
        let mut given: BTreeMap<u32, Reply> = BTreeMap::new();
        for (id, reply) in replies {
            let asked = self
                .asked
                .iter()
                .find(|a| a.question.id == id && matches!(a.state, State::Open))
                .ok_or(ReplyError::NotOpen(id))?;
            if reply == Reply::UseDefault && asked.question.default.is_none() {
                return Err(ReplyError::NoDefault(id));
            }
            if given.insert(id, reply).is_some() {
                return Err(ReplyError::Repeated(id));
            }
        }
        let open = self.questions();
        if let Some(missing) = open.iter().find(|q| !given.contains_key(&q.id)) {
            return Err(ReplyError::Missing(missing.id));
        }

        let mut answered = BTreeMap::new();
        let mut answers = Vec::new();
        let mut skipped = Vec::new();
        let mut states = Vec::new();
        for question in &open {
            let (state, accepted_default) = match &given[&question.id] {
                Reply::Answer(answer) => (State::Answered(answer.clone()), false),
                Reply::UseDefault => {
                    let default = question.default.as_ref().expect("checked above");
                    let answer = Text::try_from(default.as_str().to_owned())
                        .expect("a default fits an answer");
                    (State::Answered(answer), true)
                }
                Reply::Skip => (State::Skipped, false),
            };
            match &state {
                State::Answered(answer) => {
                    answers.push(json!({
                        "question_id": format!("q{}", question.id),
                        "question": question.question.as_str(),
                        "answer": answer.as_str(),
                        "accepted_default": accepted_default,
                    }));
                    answered.insert(question.id, (question.question.clone(), answer.clone()));
                }
                State::Skipped => skipped.push(json!({ "question": question.question.as_str() })),
                State::Open => unreachable!(),
            }
            states.push((question.id, state));
        }

        let earlier: Vec<_> = self
            .asked
            .iter()
            .filter_map(|a| match &a.state {
                State::Answered(answer) => Some(json!({
                    "question": a.question.question.as_str(),
                    "answer": answer.as_str(),
                })),
                State::Skipped => Some(json!({
                    "question": a.question.question.as_str(),
                    "answer": null,
                })),
                State::Open => None,
            })
            .collect();

        let mut editable = BTreeMap::new();
        let mut requirements = Vec::new();
        for r in &document.requirements {
            let status = match r.status {
                RequirementStatus::Proposed {} => {
                    editable.insert(r.id, r.provenance.rev);
                    "proposed"
                }
                RequirementStatus::Confirmed { .. } => "confirmed",
                // Rejected and superseded requirements no longer apply.
                _ => continue,
            };
            requirements.push(json!({
                "id": r.id.to_string(),
                "status": status,
                "kind": r.kind,
                "priority": r.priority,
                "title": r.title.as_str(),
                "statement": r.statement.as_str(),
                "acceptance": r.acceptance.iter().map(|a| a.as_str()).collect::<Vec<_>>(),
            }));
        }

        let may_ask = !finish && self.rounds + 1 < MAX_ROUNDS;
        let facts = json!({
            "description": self.description,
            "requirements": requirements,
            "answers": answers,
            "skipped": skipped,
            "earlier": earlier,
            "open_issues": self.backlog.iter().map(|q| q.question.as_str()).collect::<Vec<_>>(),
            "may_ask": may_ask,
        })
        .to_string();
        let schema = schema();
        // The prompt digest covers everything that is sent.
        let digest = digest(
            json!({
                "version": PROMPT_VERSION,
                "system": SYSTEM_PROMPT,
                "facts": facts,
                "schema": schema,
            })
            .to_string()
            .as_bytes(),
        );
        let request = AiRequest {
            system: Some(SYSTEM_PROMPT.to_owned()),
            // The facts are the only user message: instructions and data are
            // kept apart.
            messages: vec![Message::user(facts)],
            output: OutputFormat::Json(JsonOutput {
                name: OUTPUT_NAME.to_owned(),
                schema,
                require_schema: true,
            }),
            max_output_tokens: Some(OUTPUT_TOKENS),
        };
        Ok(Round {
            request,
            digest,
            answered,
            states,
            editable,
            may_ask,
            round: self.rounds,
        })
    }

    /// Whether `round` can be recorded: it was prepared from the session as
    /// it is now.
    pub fn accepts(&self, round: &Round) -> bool {
        !self.complete && self.rounds == round.round
    }

    /// Records `round` after its changes were applied: the replies, and the
    /// further questions of its [`RoundResult`]. Questions that were asked
    /// before are dropped, and the session is complete when no question is
    /// left to show.
    pub fn advance(&mut self, round: &Round, result: RoundResult) -> Result<(), StaleRound> {
        if !self.accepts(round) {
            return Err(StaleRound);
        }
        for (id, state) in &round.states {
            if let Some(asked) = self.asked.iter_mut().find(|a| a.question.id == *id) {
                asked.state = state.clone();
            }
        }
        self.rounds += 1;
        // The model saw the backlog in this round and chose from it.
        self.backlog.clear();
        if result.complete || !round.may_ask {
            self.complete = true;
            return Ok(());
        }
        let rest = self.show(result.questions);
        debug_assert!(
            rest.is_empty(),
            "the answer has at most one round of questions"
        );
        Ok(())
    }

    /// Shows up to [`MAX_QUESTIONS_PER_ROUND`] of `candidates` that were not
    /// asked before, and returns the others that were not asked before. The
    /// session is complete if none is shown.
    fn show(&mut self, candidates: Vec<OpenQuestion>) -> Vec<OpenQuestion> {
        let mut seen: BTreeSet<String> = self
            .asked
            .iter()
            .map(|a| normalize(a.question.question.as_str()))
            .collect();
        let mut shown = 0;
        let mut rest = Vec::new();
        for candidate in candidates {
            if !seen.insert(normalize(candidate.question.as_str())) {
                continue;
            }
            if shown == MAX_QUESTIONS_PER_ROUND {
                rest.push(candidate);
                continue;
            }
            let id = u32::try_from(self.asked.len() + 1).expect("few questions");
            self.asked.push(Asked {
                question: Question {
                    id,
                    question: candidate.question,
                    reason: candidate.reason,
                    default: candidate.default,
                },
                state: State::Open,
            });
            shown += 1;
        }
        if shown == 0 {
            self.complete = true;
            rest.clear();
        }
        rest
    }
}

/// The text of a question for comparison: lowercase letters and digits,
/// with single spaces between words. Whitespace and punctuation separate
/// words; other characters, such as the combining dot that lowercasing
/// adds to the Turkish "İ", are dropped.
fn normalize(question: &str) -> String {
    let separator =
        |c: char| c.is_whitespace() || c.is_ascii_punctuation() || "¿¡…‘’“”«»–—".contains(c);
    question
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() {
                Some(c)
            } else if separator(c) {
                Some(' ')
            } else {
                None
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// One round of a session: the request and what is needed to validate its
/// answer.
#[derive(Debug, Clone)]
pub struct Round {
    request: AiRequest,
    digest: Digest,
    /// The questions answered in this round, with their answers.
    answered: BTreeMap<u32, (Text<500>, Text<2000>)>,
    states: Vec<(u32, State)>,
    /// The `proposed` requirements that were sent, with their revisions.
    editable: BTreeMap<RequirementId, u32>,
    may_ask: bool,
    round: usize,
}

/// The validated answer of a round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundResult {
    /// Adds and edits requirements, or `None` if the answers change nothing.
    pub changes: Option<ChangeSet>,
    /// Further questions. Questions asked before are dropped by
    /// [`Session::advance`].
    pub questions: Vec<OpenQuestion>,
    /// The model found nothing important missing.
    pub complete: bool,
}

impl Round {
    /// The request for the AI service. Lower `max_output_tokens` to the
    /// chosen model's limit if it is below [`OUTPUT_TOKENS`].
    pub fn request(&self) -> AiRequest {
        self.request.clone()
    }

    /// The digest of the prompt, recorded in the provenance record.
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The source to apply the change set of an answer with, as for
    /// requirement extraction.
    pub fn source(&self, provider: &str, model: &str, answer: &str) -> Result<Source, AnswerError> {
        model_source(&self.digest, provider, model, answer)
    }

    /// Validates the model's answer, the text of a complete response. An
    /// answer that breaks any rule is refused as a whole.
    pub fn interpret(&self, answer: &str) -> Result<RoundResult, AnswerError> {
        // The parser's messages can quote the answer, so they are not used.
        let value = text2create_ir::strict::parse(answer.as_bytes())
            .or_else(|_| refuse("it is not valid JSON"))?;
        let answer: RoundAnswer = serde_json::from_value(value)
            .or_else(|_| refuse("it does not have the expected form"))?;
        if answer.changes.len() > MAX_CHANGES {
            return refuse(format!("it has more than {MAX_CHANGES} changes"));
        }
        if answer.questions.len() > MAX_QUESTIONS_PER_ROUND {
            return refuse(format!(
                "it has more than {MAX_QUESTIONS_PER_ROUND} questions"
            ));
        }
        if answer.complete && !answer.questions.is_empty() {
            return refuse("a complete answer has questions");
        }

        let mut operations = Vec::new();
        let mut inputs = Vec::new();
        for (i, change) in answer.changes.into_iter().enumerate() {
            let (operation, input) = self
                .operation(change, &inputs)
                .map_err(|e| AnswerError(format!("change {}: {}", i + 1, e.0)))?;
            operations.push(operation);
            inputs.extend(input);
        }
        let questions = if self.may_ask {
            answer
                .questions
                .into_iter()
                .enumerate()
                .map(|(i, q)| {
                    q.into_question()
                        .map_err(|e| AnswerError(format!("question {}: {}", i + 1, e.0)))
                })
                .collect::<Result<_, _>>()?
        } else {
            // The model was told not to ask; questions are not shown.
            Vec::new()
        };
        Ok(RoundResult {
            changes: (!operations.is_empty()).then_some(ChangeSet { inputs, operations }),
            questions,
            complete: answer.complete,
        })
    }

    /// The operation of a change, and the edited requirement as an input.
    fn operation(
        &self,
        change: ChangeAnswer,
        inputs: &[InputRef],
    ) -> Result<(Operation, Option<InputRef>), AnswerError> {
        let Some((question, answer)) = change
            .question_id
            .strip_prefix('q')
            .and_then(|n| n.parse::<u32>().ok())
            .and_then(|id| self.answered.get(&id))
        else {
            return refuse("it does not name a question answered in this round");
        };
        // The origin is set here from the session, not taken from the model.
        let origin = RequirementOrigin::Clarification {
            question: question.clone(),
            answer: answer.clone(),
        };
        if change.acceptance.len() > MAX_ACCEPTANCE {
            return refuse(format!(
                "it has more than {MAX_ACCEPTANCE} acceptance criteria"
            ));
        }
        let acceptance = change
            .acceptance
            .into_iter()
            .map(|criterion| text("an acceptance criterion", criterion))
            .collect::<Result<Vec<_>, _>>()?;
        let title = text("the title", change.title)?;
        let statement = text("the statement", change.statement)?;
        let Some(requirement) = change.requirement else {
            return Ok((
                Operation::AddRequirement {
                    temp: None,
                    kind: change.kind,
                    priority: change.priority,
                    title,
                    statement,
                    origin,
                    acceptance,
                },
                None,
            ));
        };
        let Some((id, rev)) = requirement
            .parse::<RequirementId>()
            .ok()
            .and_then(|id| self.editable.get_key_value(&id))
        else {
            return refuse(
                "it edits a requirement that is not a proposed requirement of the project",
            );
        };
        let record = RecordRef::Requirement(*id);
        if inputs.iter().any(|input| input.record == record) {
            return refuse("it edits a requirement that another change edits");
        }
        Ok((
            Operation::EditRequirement {
                requirement: Ref::Id(*id),
                kind: change.kind,
                priority: change.priority,
                title,
                statement,
                origin,
                acceptance,
            },
            Some(InputRef {
                record,
                rev: Some(*rev),
                digest: None,
            }),
        ))
    }
}

/// The model's answer, as the schema describes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoundAnswer {
    changes: Vec<ChangeAnswer>,
    questions: Vec<QuestionAnswer>,
    complete: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeAnswer {
    question_id: String,
    requirement: Option<String>,
    kind: RequirementKind,
    priority: Priority,
    title: String,
    statement: String,
    acceptance: Vec<String>,
}

/// The JSON schema of the answer, in the subset that providers accept for
/// constrained output (see [`crate::requirements::schema`]).
pub fn schema() -> serde_json::Value {
    let string = json!({ "type": "string" });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["changes", "questions", "complete"],
        "properties": {
            "changes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["question_id", "requirement", "kind", "priority", "title", "statement", "acceptance"],
                    "properties": {
                        "question_id": string,
                        "requirement": { "type": ["string", "null"] },
                        "kind": {
                            "type": "string",
                            "enum": ["functional", "performance", "constraint", "interface", "safety"]
                        },
                        "priority": { "type": "string", "enum": ["must", "should", "could"] },
                        "title": string,
                        "statement": string,
                        "acceptance": { "type": "array", "items": string }
                    }
                }
            },
            "questions": { "type": "array", "items": question_schema() },
            "complete": { "type": "boolean" }
        }
    })
}
