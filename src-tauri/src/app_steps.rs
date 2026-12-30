//! Steps of the application in executions (ADR-0032, ADR-0036): the work
//! that Text2Create performs itself when an approved plan runs, such as
//! writing a 3D model with the AI model.
//!
//! The orchestrator records the task as running and hands the step over;
//! [`perform`] does the work without the project lock, because it waits for
//! the AI model, and returns the outcome for the task. The model's answer is
//! validated before anything is written, and the written file names the
//! model, the prompt and answer digests, and the task run in its
//! provenance. A failure is returned as a reason for the user; nothing is
//! retried. `stop_running_task` cancels the AI request
//! ([`REQUEST_ID`]).
//!
//! - `cad3d.generate_scad` (#102): writes `models/<name>.scad` from the
//!   confirmed requirements.
//! - Every other step fails with [`STEP_NOT_AVAILABLE`], such as
//!   `embedded.generate_firmware` (#34).

use text2create_ai::Limits;
use text2create_ai::service::ErrorKind;
use text2create_broker::Action;
use text2create_ir::scalar::Kind;
use text2create_understand::modeling::{OUTPUT_TOKENS, Prompt, ScadInterpretation};

use crate::ai_requests::{AiFailure, RunningRequests, run_request};
use crate::ai_settings::AiSettingsState;
use crate::execution::{AppStep, STEP_NOT_AVAILABLE};
use crate::projects::{ProjectState, lock};

/// The identifier of the AI request of a running step. One step runs at a
/// time, because one execution runs at a time.
pub const REQUEST_ID: &str = "execution-step";

/// Why a step failed whose AI request the user stopped.
pub const STOPPED: &str = "You stopped the step.";

/// Performs the step of the application `step` of the open project `id`
/// and returns its outcome: success, or the reason for the user.
pub fn perform(
    settings: &AiSettingsState,
    running: &RunningRequests,
    projects: &ProjectState,
    id: &str,
    step: &AppStep,
    limits: Limits,
) -> Result<(), String> {
    match step.request.tool.as_str() {
        "cad3d.generate_scad" => generate_scad(settings, running, projects, id, step, limits),
        _ => Err(STEP_NOT_AVAILABLE.to_owned()),
    }
}

/// Writes the OpenSCAD source of the part with the chosen AI model.
fn generate_scad(
    settings: &AiSettingsState,
    running: &RunningRequests,
    projects: &ProjectState,
    id: &str,
    step: &AppStep,
    limits: Limits,
) -> Result<(), String> {
    let Action::Application(run) = &step.request.action else {
        return Err("The step is not a step of the application.".to_owned());
    };
    // The tool's preparation writes exactly one model file.
    let [path] = run.writes.as_slice() else {
        return Err("The step does not name the file to write.".to_owned());
    };
    let prompt = {
        let projects = lock(projects)?;
        projects.check_changeable(id)?;
        let document = projects.current(id)?.document;
        let title = document
            .plans
            .iter()
            .flat_map(|p| &p.tasks)
            .find(|t| t.id == step.task)
            .map(|t| t.title.as_str().to_owned())
            .ok_or("The task is no longer in the project.")?;
        Prompt::new(&document, &title, path).map_err(|e| format!("{}.", capitalize(&e)))?
    };

    let mut request = prompt.request();
    if let Some(model) = settings
        .lock()
        .map_err(|_| "The AI settings are unavailable.".to_owned())?
        .chosen_model()
    {
        request.max_output_tokens = Some(OUTPUT_TOKENS.min(model.max_output_tokens));
    }
    let response = tauri::async_runtime::block_on(run_request(
        settings,
        running,
        REQUEST_ID,
        request,
        limits,
        |_| true,
    ))
    .map_err(failure)?;

    let model = match prompt.interpret(&response.text) {
        Ok(ScadInterpretation::Model(model)) => model,
        Ok(ScadInterpretation::Infeasible { reason }) => {
            return Err(format!(
                "The AI model did not write the 3D model: {}",
                reason.as_str()
            ));
        }
        Err(error) => return Err(format!("{}.", capitalize(&error))),
    };
    let source = prompt
        .source(
            response.provider,
            &response.model,
            &response.text,
            step.task,
            step.run,
        )
        .map_err(|e| format!("{}.", capitalize(&e)))?;
    let kind = Kind::try_from("cad3d.scad_model".to_owned()).expect("a valid kind");
    lock(projects)?
        .write_generated_file(
            id,
            &source,
            kind,
            path,
            model.source.as_bytes(),
            prompt.inputs(),
        )
        .map_err(|e| format!("The 3D model was not saved: {e}"))
}

/// The reason of a failed AI request.
fn failure(failure: AiFailure) -> String {
    if failure.kind == ErrorKind::Cancelled.as_str() {
        STOPPED.to_owned()
    } else {
        failure.message
    }
}

/// An error message as a sentence.
fn capitalize(error: &impl std::fmt::Display) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use text2create_ai::fake::FakeProvider;
    use text2create_ai::service::{KeyRequirement, ProviderRegistration, Registry};
    use text2create_ai::{ModelDescriptor, StructuredOutput};
    use text2create_broker::Cancellation;
    use text2create_ir::model::{Activity, Actor};

    use super::*;
    use crate::ai_settings::AiSettingsService;
    use crate::ai_settings::tests::TempDir;
    use crate::execution::{ExecutionEvent, RunOutcome, Tools, run_execution_for};
    use crate::projects::ProjectService;
    use crate::secrets::ApiKey;
    use crate::secrets::memory::MemoryStore;

    const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";
    const SOURCE: &str =
        "width = 80; // mm\ndepth = 60;\nheight = 40;\ncube([width, depth, height]);\n";
    const LIMITS: Limits = Limits {
        total: Duration::from_secs(30),
        idle: Duration::from_secs(10),
    };

    struct Setup {
        settings: AiSettingsState,
        projects: ProjectState,
        running: RunningRequests,
        tools: Tools,
        fake: Arc<FakeProvider>,
        project: String,
        files: PathBuf,
        _dir: TempDir,
    }

    /// A fake provider with the chosen model and a stored key, a fake
    /// `openscad` that runs `script`, and an open project whose approved plan
    /// writes `models/box.scad` and renders it.
    fn setup(name: &str, script: &str) -> Setup {
        let dir = TempDir::new(&format!("app-steps-{name}"));
        fs::create_dir_all(&dir.0).unwrap();
        let root = dir.0.canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("openscad");
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();

        let model = ModelDescriptor {
            structured_output: StructuredOutput::JsonSchema,
            ..FakeProvider::model("cloud-model")
        };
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
        let settings = AiSettingsService::new(
            Box::new(MemoryStore::default()),
            root.join("settings"),
            registry,
        );
        settings.select_model("cloud", "cloud-model").unwrap();
        settings
            .save_key("cloud", ApiKey::parse(KEY.to_owned()).unwrap())
            .unwrap();

        let mut projects = ProjectService::new(root.join("projects"));
        let project = projects.create("Box", None).unwrap().id;
        let view = projects
            .apply_user_changes(
                &serde_json::json!({"inputs": [], "operations": [
                    {"op": "add_requirement", "kind": "constraint", "priority": "must",
                     "title": "Outer size 80 x 60 x 40 mm", "statement": "The box is 80 x 60 x 40 mm.",
                     "origin": {"type": "user", "quote": "80 x 60 x 40 mm"}, "acceptance": []}
                ]})
                .to_string(),
            )
            .unwrap();
        let requirement = view.document.requirements[0].id.to_string();
        let view = projects
            .apply_user_changes(
                &serde_json::json!({"inputs": [], "operations": [
                    {"op": "decide_requirement", "requirement": {"id": requirement}, "decision": "confirm"},
                    {"op": "declare_domain", "domain": "cad3d"},
                    {"op": "add_plan", "goal": "Make the box.", "tasks": [
                        {"temp": "generate", "title": "Write the box", "action": "cad3d.generate_scad",
                         "params": {"model": "models/box.scad"}, "depends_on": [],
                         "inputs": [], "expected_outputs": [], "addresses": []},
                        {"title": "Render the box", "action": "cad3d.openscad.render",
                         "params": {"model": "models/box.scad"}, "depends_on": [{"temp": "generate"}],
                         "inputs": [], "expected_outputs": [], "addresses": []}
                    ]}
                ]})
                .to_string(),
            )
            .unwrap();
        let plan = view.document.plans[0].id.to_string();
        let rev = view.document.plans[0].provenance.rev;
        projects
            .decide_plan(
                &project,
                &plan,
                rev,
                text2create_ir::change::PlanDecision::Approve,
            )
            .unwrap();
        projects.start_execution(&project, &plan).unwrap();
        let files = root.join("projects").join(&project).join("files");
        Setup {
            settings: Mutex::new(settings),
            projects: Mutex::new(projects),
            running: RunningRequests::default(),
            tools: Tools {
                registry: text2create_tools::builtin::registry(),
                search: vec![bin],
                stop: Cancellation::new(),
            },
            fake,
            project,
            files,
            _dir: dir,
        }
    }

    impl Setup {
        fn run(&self) -> (RunOutcome, Vec<ExecutionEvent>) {
            let mut events = Vec::new();
            let view = run_execution_for(
                &self.projects,
                &self.tools,
                &self.project,
                &mut |step| {
                    perform(
                        &self.settings,
                        &self.running,
                        &self.projects,
                        &self.project,
                        step,
                        LIMITS,
                    )
                },
                |event| {
                    events.push(event);
                    true
                },
            )
            .unwrap();
            (view.outcome, events)
        }
    }

    fn answer(source: &str) -> String {
        serde_json::json!({
            "feasible": true,
            "reason": null,
            "source": source,
            "parameters": [{ "name": "width", "value": "80", "description": "Width in mm" }]
        })
        .to_string()
    }

    /// Writes a closed tetrahedron of 80 x 60 x 40 mm to the file after
    /// `-o`, and fails without it. The broker's `PATH` holds only the search
    /// directories, so the script uses shell built-ins only.
    const OPENSCAD: &str = "#!/bin/sh\n[ \"$1\" = \"-o\" ] || exit 2\nexec > \"$2\"\n\
        echo 'solid box'\n\
        echo 'facet normal 0 0 0 outer loop vertex 0 0 0 vertex 0 60 0 vertex 80 0 0 endloop endfacet'\n\
        echo 'facet normal 0 0 0 outer loop vertex 0 0 0 vertex 80 0 0 vertex 0 0 40 endloop endfacet'\n\
        echo 'facet normal 0 0 0 outer loop vertex 0 0 0 vertex 0 0 40 vertex 0 60 0 endloop endfacet'\n\
        echo 'facet normal 0 0 0 outer loop vertex 80 0 0 vertex 0 60 0 vertex 0 0 40 endloop endfacet'\n\
        echo 'endsolid box'\n";

    fn ended(events: &[ExecutionEvent]) -> Vec<(String, Option<String>)> {
        events
            .iter()
            .map(|ExecutionEvent::TaskEnded { state, reason, .. }| (state.clone(), reason.clone()))
            .collect()
    }

    #[test]
    fn the_model_writes_the_source_and_openscad_renders_it() {
        let setup = setup("renders", OPENSCAD);
        setup.fake.push_text([answer(SOURCE).as_str()]);
        let (outcome, events) = setup.run();
        assert_eq!(outcome, RunOutcome::Finished, "{events:?}");
        assert_eq!(
            ended(&events),
            [
                ("succeeded".to_owned(), None),
                ("succeeded".to_owned(), None)
            ]
        );
        assert_eq!(
            fs::read_to_string(setup.files.join("models/box.scad")).unwrap(),
            SOURCE
        );
        assert!(
            fs::read_to_string(setup.files.join("models/box.stl"))
                .unwrap()
                .starts_with("solid box\n")
        );
        // The rendered mesh is measured and closed.
        let ExecutionEvent::TaskEnded { mesh, .. } = &events[1];
        assert_eq!(
            mesh.as_ref().unwrap(),
            &crate::execution::MeshView {
                path: "models/box.stl".to_owned(),
                size_mm: Some([80.0, 60.0, 40.0]),
                triangles: 4,
                open_edges: 0,
                problem: None,
            }
        );
        let ExecutionEvent::TaskEnded { mesh, .. } = &events[0];
        assert!(mesh.is_none(), "writing the source checks no mesh");

        // The source is an artifact that names the model and the task run.
        let projects = setup.projects.lock().unwrap();
        let document = projects.current(&setup.project).unwrap().document;
        let artifact = &document.artifacts[0];
        assert_eq!(artifact.kind.as_str(), "cad3d.scad_model");
        assert_eq!(artifact.path.as_str(), "models/box.scad");
        assert!(artifact.content.is_some());
        let record = document
            .provenance
            .iter()
            .find(|p| p.id == artifact.provenance.modified)
            .unwrap();
        assert!(
            matches!(&record.actor, Actor::Model { provider, .. } if provider.as_str() == "cloud")
        );
        let task = document.plans[0].tasks[0].id;
        assert!(matches!(record.activity, Activity::TaskRun { task: t, .. } if t == task));
        assert!(record.model.is_some());
        // The confirmed requirement is the input.
        assert_eq!(record.inputs.len(), 1);

        // The mesh is an artifact of the render, derived from the source.
        let mesh = &document.artifacts[1];
        assert_eq!(mesh.kind.as_str(), "cad3d.stl_mesh");
        assert_eq!(mesh.path.as_str(), "models/box.stl");
        assert_eq!(mesh.ownership, text2create_ir::model::Ownership::ToolOutput);
        let record = document
            .provenance
            .iter()
            .find(|p| p.id == mesh.provenance.modified)
            .unwrap();
        assert!(
            matches!(&record.actor, Actor::Tool { name, version } if name.as_str() == "cad3d.openscad.render" && version.as_str() == "1")
        );
        let render = document.plans[0].tasks[1].id;
        assert!(matches!(record.activity, Activity::TaskRun { task: t, .. } if t == render));
        assert_eq!(
            record.inputs[0].record,
            text2create_ir::ids::RecordRef::Artifact(artifact.id)
        );
        assert_eq!(
            record.inputs[0].digest,
            artifact.content.as_ref().map(|c| c.digest.clone())
        );

        // The prompt was sent with the requirement, and the key reached only
        // the provider.
        let sent = &setup.fake.requests()[0];
        assert!(
            sent.messages[0]
                .content
                .contains("Outer size 80 x 60 x 40 mm")
        );
        assert!(sent.messages[0].content.contains("models/box.scad"));
    }

    #[test]
    fn source_that_reads_other_files_is_refused_before_anything_runs() {
        let setup = setup("refused", OPENSCAD);
        setup
            .fake
            .push_text([answer("width = 1;\nimport(\"/etc/hosts\");\n").as_str()]);
        let (outcome, events) = setup.run();
        assert!(matches!(outcome, RunOutcome::Blocked { .. }), "{outcome:?}");
        let ended = ended(&events);
        assert_eq!(ended.len(), 1, "the render did not run: {ended:?}");
        let (state, reason) = &ended[0];
        assert_eq!(state, "failed");
        let reason = reason.as_deref().unwrap();
        assert!(reason.contains("`import` on line 2"), "{reason}");
        assert!(!reason.contains("/etc/hosts"), "{reason}");
        assert!(!setup.files.join("models").exists());
        let projects = setup.projects.lock().unwrap();
        assert!(
            projects
                .current(&setup.project)
                .unwrap()
                .document
                .artifacts
                .is_empty()
        );
    }

    #[test]
    fn a_render_that_fails_shows_openscad_s_error() {
        let setup = setup(
            "fails",
            "#!/bin/sh\necho 'ERROR: Parser error in file box.scad, line 4: syntax error' >&2\nexit 1\n",
        );
        setup.fake.push_text([answer(SOURCE).as_str()]);
        let (outcome, events) = setup.run();
        assert!(matches!(outcome, RunOutcome::Blocked { .. }), "{outcome:?}");
        assert_eq!(
            ended(&events),
            [
                ("succeeded".to_owned(), None),
                (
                    "failed".to_owned(),
                    Some("The program ended with exit code 1.".to_owned())
                )
            ]
        );
        let ExecutionEvent::TaskEnded {
            output: Some(output),
            ..
        } = &events[1]
        else {
            panic!("the program's output");
        };
        assert!(
            output
                .stderr
                .contains("Parser error in file box.scad, line 4")
        );
    }

    #[test]
    fn a_render_that_writes_no_mesh_fails() {
        let setup = setup("no-mesh", "#!/bin/sh\nexit 0\n");
        setup.fake.push_text([answer(SOURCE).as_str()]);
        let (outcome, events) = setup.run();
        assert!(matches!(outcome, RunOutcome::Blocked { .. }), "{outcome:?}");
        assert_eq!(
            ended(&events)[1],
            (
                "failed".to_owned(),
                Some("The program ended without writing `models/box.stl`.".to_owned())
            )
        );
        let projects = setup.projects.lock().unwrap();
        assert_eq!(
            projects
                .current(&setup.project)
                .unwrap()
                .document
                .artifacts
                .len(),
            1
        );
    }

    #[test]
    fn an_infeasible_answer_or_a_missing_model_fails_the_step_with_the_reason() {
        let setup = setup("infeasible", OPENSCAD);
        setup.fake.push_text([serde_json::json!({
            "feasible": false,
            "reason": "This is software, not a part.",
            "source": null,
            "parameters": []
        })
        .to_string()
        .as_str()]);
        let (_, events) = setup.run();
        assert_eq!(
            ended(&events)[0].1.as_deref(),
            Some("The AI model did not write the 3D model: This is software, not a part.")
        );

        // Without a chosen model, the step fails with what to do.
        let setup = setup_without_model();
        let (_, events) = setup.run();
        let reason = ended(&events)[0].1.clone().unwrap();
        assert!(reason.contains("AI settings"), "{reason}");
        assert!(!reason.contains(KEY));
    }

    fn setup_without_model() -> Setup {
        let mut setup = setup("no-model", OPENSCAD);
        let dir = setup._dir.0.join("empty-settings");
        setup.settings = Mutex::new(AiSettingsService::new(
            Box::new(MemoryStore::default()),
            dir,
            Registry::new(),
        ));
        setup
    }
}
