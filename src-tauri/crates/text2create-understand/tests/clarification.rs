//! Tests of clarification questions with scripted conversations: fixed model
//! answers, including malformed and adversarial ones.

use serde_json::{Value, json};
use text2create_ai::{OutputFormat, Role};
use text2create_ir::change::RequirementDecision;
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::{RecordRef, RequirementId};
use text2create_ir::model::{
    Activity, Actor, ProjectDocument, RequirementOrigin, RequirementStatus,
};
use text2create_ir::scalar::Text;
use text2create_ir::source::{Source, SystemClock, UuidV7Generator};
use text2create_ir::{Project, WriteEnv};
use text2create_understand::clarification::{
    MAX_QUESTIONS_PER_ROUND, MAX_ROUNDS, PROMPT_VERSION, Question, Reply, ReplyError, Round,
    RoundResult, SYSTEM_PROMPT, Session, StaleRound, schema,
};
use text2create_understand::requirements::{Interpretation, OpenQuestion, Prompt};

const DESCRIPTION: &str =
    "Bitkilerimi otomatik sulayan bir şey yapmak istiyorum. Toprak kuruyunca su versin.";

fn question(text: &str, default: Option<&str>) -> OpenQuestion {
    OpenQuestion {
        question: text.to_owned().try_into().unwrap(),
        reason: "Tasarımı değiştirir.".to_owned().try_into().unwrap(),
        default: default.map(|d| d.to_owned().try_into().unwrap()),
    }
}

fn answer(text: &str) -> Reply {
    Reply::Answer(text.to_owned().try_into().unwrap())
}

struct Conversation {
    project: Project,
    registry: DomainRegistry,
    session: Session,
}

/// A project with the requirements of the extraction example, and a session
/// with its three open questions.
fn conversation() -> Conversation {
    let registry = DomainRegistry::new();
    let mut project = {
        let mut env = env(&registry);
        let name = Text::try_from("Sulama".to_owned()).unwrap();
        Project::create(&Source::user_edit(), name, None, &mut env)
            .unwrap()
            .0
    };
    let prompt = Prompt::new(DESCRIPTION).unwrap();
    let extraction = json!({
        "supported": true,
        "domains": ["electronics", "embedded"],
        "unsupported_reason": null,
        "requirements": [{
            "kind": "functional", "priority": "must",
            "title": "Toprak kuruyunca sulama",
            "statement": "Sistem toprak kuruduğunda bitkiyi sular.",
            "origin": "user", "quote": "Toprak kuruyunca su versin.", "rationale": null,
            "acceptance": []
        }],
        "open_questions": [
            { "question": "Kaç bitkiyi sulamak istiyorsunuz?", "reason": "Pompa sayısını belirler.", "default": "Bir bitki" },
            { "question": "Su bir depodan mı gelecek?", "reason": "Pompa gerekir mi?", "default": "Küçük bir depo ve pompa" },
            { "question": "Sistem pille mi çalışmalı?", "reason": "Güç kaynağını belirler.", "default": null }
        ]
    })
    .to_string();
    let Interpretation::Supported {
        changes,
        open_questions,
        ..
    } = prompt.interpret(&extraction).unwrap()
    else {
        panic!("supported");
    };
    let source = prompt.source("fake", "model", &extraction).unwrap();
    project
        .apply(&source, &changes, &mut env(&registry))
        .unwrap();
    let session = Session::start(prompt.description(), open_questions);
    Conversation {
        project,
        registry,
        session,
    }
}

fn env(registry: &DomainRegistry) -> WriteEnv<'_> {
    WriteEnv {
        registry,
        clock: Box::leak(Box::new(SystemClock)),
        ids: Box::leak(Box::new(UuidV7Generator)),
    }
}

impl Conversation {
    fn document(&self) -> &ProjectDocument {
        self.project.document()
    }

    fn requirement(&self, index: usize) -> RequirementId {
        self.document().requirements[index].id
    }

    /// Applies the changes of a fixed model answer and records the round.
    fn finish_round(&mut self, round: &Round, model: Value) -> RoundResult {
        let text = model.to_string();
        let result = round.interpret(&text).unwrap();
        if let Some(changes) = &result.changes {
            let source = round.source("fake", "model", &text).unwrap();
            self.project
                .apply(&source, changes, &mut env(&self.registry))
                .unwrap();
        }
        self.session.advance(round, result.clone()).unwrap();
        result
    }
}

fn facts(round: &Round) -> Value {
    let request = round.request();
    assert_eq!(request.messages.len(), 1);
    serde_json::from_str(&request.messages[0].content).unwrap()
}

fn ids(questions: &[Question]) -> Vec<u32> {
    questions.iter().map(|q| q.id).collect()
}

#[test]
fn answers_update_the_requirements_traceably_and_questions_are_never_repeated() {
    let mut c = conversation();
    let questions = c.session.questions();
    assert_eq!(ids(&questions), [1, 2, 3]);
    assert_eq!(
        questions[1].default.as_ref().unwrap().as_str(),
        "Küçük bir depo ve pompa"
    );
    assert!(!c.session.is_complete());

    let watering = c.requirement(0);
    let round = c
        .session
        .round(
            vec![
                (3, Reply::Skip),
                (1, answer("Üç bitki")),
                (2, Reply::UseDefault),
            ],
            false,
            c.document(),
        )
        .unwrap();

    // The request: the instructions as the system message, the facts as
    // the only user message.
    let request = round.request();
    assert_eq!(request.system.as_deref(), Some(SYSTEM_PROMPT));
    assert_eq!(request.messages[0].role, Role::User);
    assert!(
        matches!(&request.output, OutputFormat::Json(json) if json.require_schema && json.schema == schema())
    );
    let sent = facts(&round);
    assert_eq!(sent["description"], DESCRIPTION);
    assert_eq!(
        sent["answers"],
        json!([
            { "question_id": "q1", "question": "Kaç bitkiyi sulamak istiyorsunuz?", "answer": "Üç bitki", "accepted_default": false },
            { "question_id": "q2", "question": "Su bir depodan mı gelecek?", "answer": "Küçük bir depo ve pompa", "accepted_default": true }
        ])
    );
    assert_eq!(
        sent["skipped"],
        json!([{ "question": "Sistem pille mi çalışmalı?" }])
    );
    assert_eq!(sent["earlier"], json!([]));
    assert_eq!(sent["may_ask"], true);
    assert_eq!(sent["requirements"][0]["id"], watering.to_string());
    assert_eq!(sent["requirements"][0]["status"], "proposed");
    assert_eq!(PROMPT_VERSION, "clarification-v1");

    let result = c.finish_round(
        &round,
        json!({
            "changes": [
                {
                    "question_id": "q1", "requirement": watering.to_string(),
                    "kind": "functional", "priority": "must",
                    "title": "Üç bitkiyi sulama",
                    "statement": "Sistem üç bitkinin toprağı kuruduğunda her birini ayrı sular.",
                    "acceptance": ["Her bitki ayrı sulanır."]
                },
                {
                    "question_id": "q2", "requirement": null,
                    "kind": "constraint", "priority": "must",
                    "title": "Depo ve pompa",
                    "statement": "Su küçük bir depodan bir pompayla verilir.",
                    "acceptance": []
                }
            ],
            "questions": [
                { "question": "Pompa hangi gerilimle çalışmalı?", "reason": "Güç kaynağını belirler.", "default": "5 V" },
                { "question": "  sistem PİLLE mi çalışmalı ", "reason": "Tekrar.", "default": null },
                { "question": "Kaç bitkiyi sulamak istiyorsunuz", "reason": "Tekrar.", "default": null }
            ],
            "complete": false
        }),
    );
    assert_eq!(result.changes.as_ref().unwrap().operations.len(), 2);

    // The edit and the new requirement carry the question and answer they
    // come from; the edited requirement is an input of the change.
    let document = c.document();
    let edited = &document
        .requirements
        .iter()
        .find(|r| r.id == watering)
        .unwrap();
    assert_eq!(edited.title.as_str(), "Üç bitkiyi sulama");
    assert_eq!(edited.status, RequirementStatus::Proposed {});
    assert_eq!(edited.provenance.rev, 2);
    assert_eq!(
        edited.origin,
        RequirementOrigin::Clarification {
            question: "Kaç bitkiyi sulamak istiyorsunuz?"
                .to_owned()
                .try_into()
                .unwrap(),
            answer: "Üç bitki".to_owned().try_into().unwrap(),
        }
    );
    let added = document
        .requirements
        .iter()
        .find(|r| r.id != watering)
        .unwrap();
    assert_eq!(
        added.origin,
        RequirementOrigin::Clarification {
            question: "Su bir depodan mı gelecek?".to_owned().try_into().unwrap(),
            answer: "Küçük bir depo ve pompa".to_owned().try_into().unwrap(),
        }
    );
    let record = document.provenance.last().unwrap();
    assert_eq!(edited.provenance.modified, record.id);
    assert_eq!(added.provenance.created, record.id);
    assert_eq!(record.activity, Activity::Interpretation {});
    assert!(matches!(record.actor, Actor::Model { .. }));
    assert_eq!(
        record.model.as_ref().unwrap().prompt_digest,
        *round.digest()
    );
    assert_eq!(record.inputs.len(), 1);
    assert_eq!(record.inputs[0].record, RecordRef::Requirement(watering));
    assert_eq!(record.inputs[0].rev, Some(1));

    // Questions asked before, in other case or punctuation, are dropped.
    let questions = c.session.questions();
    assert_eq!(ids(&questions), [4]);
    assert_eq!(
        questions[0].question.as_str(),
        "Pompa hangi gerilimle çalışmalı?"
    );
    assert_eq!(c.session.rounds(), 1);

    // The second round sends the earlier questions, and ends the session.
    let round = c
        .session
        .round(vec![(4, answer("12 V"))], false, c.document())
        .unwrap();
    let sent = facts(&round);
    assert_eq!(
        sent["earlier"],
        json!([
            { "question": "Kaç bitkiyi sulamak istiyorsunuz?", "answer": "Üç bitki" },
            { "question": "Su bir depodan mı gelecek?", "answer": "Küçük bir depo ve pompa" },
            { "question": "Sistem pille mi çalışmalı?", "answer": null }
        ])
    );
    assert_eq!(sent["requirements"].as_array().unwrap().len(), 2);
    let result = c.finish_round(
        &round,
        json!({ "changes": [], "questions": [], "complete": true }),
    );
    assert_eq!(result.changes, None);
    assert!(c.session.is_complete());
    assert!(c.session.questions().is_empty());
    assert_eq!(
        c.session.round(vec![], false, c.document()).unwrap_err(),
        ReplyError::Complete
    );
}

#[test]
fn replies_must_answer_every_open_question_once() {
    let c = conversation();
    let document = c.document();
    let round = |replies: Vec<(u32, Reply)>| c.session.round(replies, false, document).unwrap_err();
    assert_eq!(
        round(vec![(1, Reply::Skip), (2, Reply::Skip)]),
        ReplyError::Missing(3)
    );
    assert_eq!(
        round(vec![
            (1, Reply::Skip),
            (1, Reply::Skip),
            (2, Reply::Skip),
            (3, Reply::Skip)
        ]),
        ReplyError::Repeated(1)
    );
    assert_eq!(round(vec![(9, Reply::Skip)]), ReplyError::NotOpen(9));
    assert_eq!(
        round(vec![
            (1, Reply::Skip),
            (2, Reply::Skip),
            (3, Reply::UseDefault)
        ]),
        ReplyError::NoDefault(3)
    );
}

#[test]
fn the_loop_ends_after_the_last_round_even_if_the_model_keeps_asking() {
    let mut c = conversation();
    let mut asked = 0;
    for round in 1..=MAX_ROUNDS {
        assert!(!c.session.is_complete(), "round {round}");
        let questions = c.session.questions();
        assert!(!questions.is_empty() && questions.len() <= MAX_QUESTIONS_PER_ROUND);
        asked += questions.len();
        let replies = questions.iter().map(|q| (q.id, Reply::Skip)).collect();
        let prepared = c.session.round(replies, false, c.document()).unwrap();
        assert_eq!(
            facts(&prepared)["may_ask"],
            round < MAX_ROUNDS,
            "round {round}"
        );
        let new: Vec<Value> = (0..3)
            .map(|i| json!({ "question": format!("Soru {round}-{i}?"), "reason": "Neden.", "default": null }))
            .collect();
        c.finish_round(
            &prepared,
            json!({ "changes": [], "questions": new, "complete": false }),
        );
    }
    assert!(c.session.is_complete());
    assert_eq!(c.session.rounds(), MAX_ROUNDS);
    assert_eq!(asked, 3 + (MAX_ROUNDS - 1) * 3);
}

#[test]
fn finishing_accepts_defaults_and_asks_nothing_more() {
    let mut c = conversation();
    let round = c
        .session
        .round(
            vec![
                (1, Reply::UseDefault),
                (2, Reply::UseDefault),
                (3, Reply::Skip),
            ],
            true,
            c.document(),
        )
        .unwrap();
    assert_eq!(facts(&round)["may_ask"], false);
    let result = c.finish_round(
        &round,
        json!({
            "changes": [],
            "questions": [{ "question": "Yeni soru?", "reason": "Neden.", "default": null }],
            "complete": false
        }),
    );
    assert!(result.questions.is_empty());
    assert!(c.session.is_complete());
}

#[test]
fn extra_and_repeated_extraction_questions_wait_for_the_next_round() {
    let session = Session::start(
        DESCRIPTION,
        vec![
            question("A?", None),
            question("a", None),
            question("B?", None),
            question("C?", None),
            question("D?", None),
            question("E?", Some("e")),
        ],
    );
    let questions = session.questions();
    assert_eq!(ids(&questions), [1, 2, 3]);
    let texts: Vec<&str> = questions.iter().map(|q| q.question.as_str()).collect();
    assert_eq!(texts, ["A?", "B?", "C?"]);
    let document = conversation().document().clone();
    let replies = questions.iter().map(|q| (q.id, Reply::Skip)).collect();
    let round = session.round(replies, false, &document).unwrap();
    assert_eq!(facts(&round)["open_issues"], json!(["D?", "E?"]));

    // Without open questions there is nothing to clarify.
    let empty = Session::start(DESCRIPTION, Vec::new());
    assert!(empty.is_complete());
}

#[test]
fn a_round_is_recorded_once() {
    let mut c = conversation();
    let replies = vec![(1, Reply::Skip), (2, Reply::Skip), (3, Reply::Skip)];
    let round = c
        .session
        .round(replies.clone(), false, c.document())
        .unwrap();
    let other = c.session.round(replies, false, c.document()).unwrap();
    let model = json!({
        "changes": [],
        "questions": [{ "question": "Yeni?", "reason": "Neden.", "default": null }],
        "complete": false
    });
    c.finish_round(&round, model.clone());
    let result = other.interpret(&model.to_string()).unwrap();
    assert_eq!(c.session.advance(&other, result), Err(StaleRound));
    assert_eq!(ids(&c.session.questions()), [4]);
}

#[test]
fn confirmed_requirements_are_sent_but_cannot_be_edited_and_rejected_ones_are_not_sent() {
    let mut c = conversation();
    let watering = c.requirement(0);
    let decide = |c: &mut Conversation, id: RequirementId, decision: RequirementDecision| {
        let changes = text2create_ir::change::ChangeSet::new(vec![
            text2create_ir::change::Operation::DecideRequirement {
                requirement: text2create_ir::change::Ref::Id(id),
                decision,
            },
        ]);
        c.project
            .apply(&Source::user_edit(), &changes, &mut env(&c.registry))
            .unwrap();
    };
    decide(&mut c, watering, RequirementDecision::Confirm);
    let replies = vec![(1, answer("Üç")), (2, Reply::Skip), (3, Reply::Skip)];
    let round = c
        .session
        .round(replies.clone(), false, c.document())
        .unwrap();
    assert_eq!(facts(&round)["requirements"][0]["status"], "confirmed");
    let edit = json!({
        "changes": [{
            "question_id": "q1", "requirement": watering.to_string(),
            "kind": "functional", "priority": "must", "title": "T", "statement": "S", "acceptance": []
        }],
        "questions": [], "complete": true
    });
    assert_eq!(
        round.interpret(&edit.to_string()).unwrap_err().to_string(),
        "the model's requirements cannot be used: change 1: it edits a requirement that is not \
         a proposed requirement of the project"
    );

    decide(&mut c, watering, RequirementDecision::Reject);
    let round = c.session.round(replies, false, c.document()).unwrap();
    assert_eq!(facts(&round)["requirements"], json!([]));
}

fn change(requirement: Option<String>, question_id: &str) -> Value {
    json!({
        "question_id": question_id, "requirement": requirement,
        "kind": "functional", "priority": "must",
        "title": "Başlık", "statement": "İfade.", "acceptance": []
    })
}

#[test]
fn malformed_and_adversarial_answers_are_refused_as_a_whole() {
    let c = conversation();
    let watering = c.requirement(0).to_string();
    let round = c
        .session
        .round(
            vec![(1, answer("Üç")), (2, Reply::UseDefault), (3, Reply::Skip)],
            false,
            c.document(),
        )
        .unwrap();
    let valid = || {
        json!({
            "changes": [change(Some(watering.clone()), "q1")],
            "questions": [{ "question": "Yeni?", "reason": "Neden.", "default": null }],
            "complete": false
        })
    };
    let with = |edit: &dyn Fn(&mut Value)| {
        let mut answer = valid();
        edit(&mut answer);
        answer.to_string()
    };
    assert!(round.interpret(&valid().to_string()).is_ok());

    let secret = "SECRET-CONTENT-7f3a";
    let cases: Vec<(&str, String)> = vec![
        (
            "it is not valid JSON",
            format!("{{\"changes\": [\"{secret}\""),
        ),
        (
            "it is not valid JSON",
            format!(
                "{{\"changes\":[],\"changes\":[],\"questions\":[],\"complete\":true,\"x\":\"{secret}\"}}"
            ),
        ),
        (
            "it does not have the expected form",
            with(&|a| a["status"] = json!("confirmed")),
        ),
        (
            "it does not have the expected form",
            with(&|a| a["changes"][0]["origin"] = json!({"type": "user", "quote": secret})),
        ),
        (
            "it does not have the expected form",
            with(&|a| a["changes"][0]["kind"] = json!(secret)),
        ),
        (
            "it does not have the expected form",
            with(&|a| a["questions"][0]["id"] = json!(7)),
        ),
        (
            "it does not have the expected form",
            with(&|a| {
                a.as_object_mut().unwrap().remove("complete");
            }),
        ),
        (
            "it has more than 25 changes",
            with(&|a| a["changes"] = json!(vec![change(None, "q1"); 26])),
        ),
        (
            "it has more than 3 questions",
            with(&|a| {
                let q = a["questions"][0].clone();
                a["questions"] = json!(vec![q; 4]);
            }),
        ),
        (
            "a complete answer has questions",
            with(&|a| a["complete"] = json!(true)),
        ),
        (
            "change 1: it does not name a question answered in this round",
            with(&|a| a["changes"][0]["question_id"] = json!("q3")),
        ),
        (
            "change 1: it does not name a question answered in this round",
            with(&|a| a["changes"][0]["question_id"] = json!("q9")),
        ),
        (
            "change 1: it does not name a question answered in this round",
            with(&|a| a["changes"][0]["question_id"] = json!(secret)),
        ),
        (
            "change 1: it edits a requirement that is not a proposed requirement of the project",
            with(&|a| {
                a["changes"][0]["requirement"] = json!("req_01a21c90-0000-7000-8000-000000000011")
            }),
        ),
        (
            "change 1: it edits a requirement that is not a proposed requirement of the project",
            with(&|a| a["changes"][0]["requirement"] = json!(secret)),
        ),
        (
            "change 2: it edits a requirement that another change edits",
            with(&|a| {
                a["changes"] = json!([
                    change(Some(watering.clone()), "q1"),
                    change(Some(watering.clone()), "q2")
                ])
            }),
        ),
        (
            "change 1: the title must be 1 to 120 characters without control characters",
            with(&|a| a["changes"][0]["title"] = json!(" ")),
        ),
        (
            "change 1: the statement must be 1 to 2000 characters without control characters",
            with(&|a| a["changes"][0]["statement"] = json!(format!("{secret}\u{7}"))),
        ),
        (
            "change 1: it has more than 10 acceptance criteria",
            with(&|a| a["changes"][0]["acceptance"] = json!(vec!["Ölçüt"; 11])),
        ),
        (
            "change 1: an acceptance criterion must be 1 to 500 characters without control characters",
            with(&|a| a["changes"][0]["acceptance"] = json!([""])),
        ),
        (
            "question 1: the default must be 1 to 500 characters without control characters",
            with(&|a| a["questions"][0]["default"] = json!("")),
        ),
        (
            "question 1: the question must be 1 to 500 characters without control characters",
            with(&|a| a["questions"][0]["question"] = json!("x".repeat(501))),
        ),
    ];
    for (expected, answer) in cases {
        let error = round.interpret(&answer).unwrap_err().to_string();
        assert_eq!(
            error,
            format!("the model's requirements cannot be used: {expected}"),
            "{answer}"
        );
        assert!(!error.contains(secret));
    }
}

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
