//! Tests of OpenSCAD model generation with fixed model answers.

use serde_json::{Value, json};
use text2create_ai::{OutputFormat, Role};
use text2create_ir::change::ChangeSet;
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::{RecordRef, TaskId, TaskRunId};
use text2create_ir::model::{Activity, Actor};
use text2create_ir::scalar::{ProjectPath, Text};
use text2create_ir::source::{Source, SystemClock, UuidV7Generator};
use text2create_ir::{Project, WriteEnv};
use text2create_understand::modeling::{
    ModelingError, PROMPT_VERSION, Prompt, SYSTEM_PROMPT, ScadInterpretation,
};

fn env(registry: &DomainRegistry) -> WriteEnv<'_> {
    WriteEnv {
        registry,
        clock: Box::leak(Box::new(SystemClock)),
        ids: Box::leak(Box::new(UuidV7Generator)),
    }
}

/// A box project with two requirements: the first confirmed, the second
/// proposed.
fn project() -> Project {
    let domains = text2create_domains::registry();
    let name = Text::try_from("Box with a lid".to_owned()).unwrap();
    let (mut project, _) =
        Project::create(&Source::user_edit(), name, None, &mut env(&domains)).unwrap();
    let add = |title: &str| {
        json!({"op": "add_requirement", "kind": "constraint", "priority": "must",
               "title": title, "statement": format!("{title}."),
               "origin": {"type": "user", "quote": title}, "acceptance": []})
    };
    let changes: ChangeSet = serde_json::from_value(json!({
        "inputs": [], "operations": [add("Outer size 80 x 60 x 40 mm"), add("A hinge")]
    }))
    .unwrap();
    project
        .apply(&Source::user_edit(), &changes, &mut env(&domains))
        .unwrap();
    let first = project.document().requirements[0].id;
    let confirm: ChangeSet = serde_json::from_value(json!({"inputs": [], "operations": [
        {"op": "decide_requirement", "requirement": {"id": first.to_string()}, "decision": "confirm"}
    ]}))
    .unwrap();
    project
        .apply(&Source::user_edit(), &confirm, &mut env(&domains))
        .unwrap();
    project
}

fn path() -> ProjectPath {
    ProjectPath::try_from("models/box.scad".to_owned()).unwrap()
}

#[test]
fn the_request_sends_the_confirmed_requirements_and_the_file() {
    let project = project();
    let prompt = Prompt::new(project.document(), "Write the box", &path()).unwrap();
    let request = prompt.request();
    assert_eq!(PROMPT_VERSION, "scad-v1");
    assert_eq!(request.system.as_deref(), Some(SYSTEM_PROMPT));
    assert_eq!(request.messages.len(), 1);
    assert_eq!(request.messages[0].role, Role::User);
    let context: Value = serde_json::from_str(&request.messages[0].content).unwrap();
    assert_eq!(context["file"], "models/box.scad");
    assert_eq!(context["task"], "Write the box");
    assert_eq!(context["project"]["name"], "Box with a lid");
    // Only the confirmed requirement is sent.
    let requirements = context["requirements"].as_array().unwrap();
    assert_eq!(requirements.len(), 1);
    assert_eq!(requirements[0]["title"], "Outer size 80 x 60 x 40 mm");
    let OutputFormat::Json(output) = &request.output else {
        panic!("structured output")
    };
    assert!(output.require_schema);
    assert!(prompt.digest().as_str().starts_with("sha256:"));

    // The written file is derived from the confirmed requirement.
    let inputs = prompt.inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(
        inputs[0].record,
        RecordRef::Requirement(project.document().requirements[0].id)
    );
    assert_eq!(inputs[0].rev, Some(2));
}

#[test]
fn no_model_is_requested_without_confirmed_requirements() {
    let domains = DomainRegistry::new();
    let name = Text::try_from("Empty".to_owned()).unwrap();
    let (empty, _) = Project::create(&Source::user_edit(), name, None, &mut env(&domains)).unwrap();
    assert_eq!(
        Prompt::new(empty.document(), "Write it", &path()).unwrap_err(),
        ModelingError::NoConfirmedRequirements
    );
}

#[test]
fn the_written_file_names_the_model_and_the_task_run() {
    let project = project();
    let prompt = Prompt::new(project.document(), "Write the box", &path()).unwrap();
    let answer = json!({
        "feasible": true,
        "reason": null,
        "source": "width = 80;\ncube([width, 60, 40]);\n",
        "parameters": [{ "name": "width", "value": "80", "description": "Width in mm" }]
    })
    .to_string();
    let ScadInterpretation::Model(model) = prompt.interpret(&answer).unwrap() else {
        panic!("a model");
    };
    assert_eq!(model.parameters[0].name, "width");
    let task: TaskId = "tsk_01890000-0000-7000-8000-000000000001".parse().unwrap();
    let run: TaskRunId = "run_01890000-0000-7000-8000-000000000002".parse().unwrap();
    let source = prompt
        .source("ollama", "gemma3:27b", &answer, task, run)
        .unwrap();
    assert_eq!(
        source.actor(),
        &Actor::Model {
            provider: Text::try_from("ollama".to_owned()).unwrap(),
            model: Text::try_from("gemma3:27b".to_owned()).unwrap(),
        }
    );
    assert_eq!(source.activity(), &Activity::TaskRun { task, run });

    let error = prompt
        .interpret(
            &json!({
                "feasible": true, "reason": null,
                "source": "import(\"/Users/me/secret.stl\");", "parameters": []
            })
            .to_string(),
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("the model's 3D model cannot be used: "),
        "{error}"
    );
    assert!(error.contains("`import` on line 1"), "{error}");
    assert!(!error.contains("secret"), "{error}");
}
