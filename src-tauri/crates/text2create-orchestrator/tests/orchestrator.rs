//! Tests of the orchestrator with fake tools, shell scripts as programs, and
//! real project databases in temporary directories.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use text2create_broker::{
    ApprovalDecision, AuditEvent, Broker, Cancellation, Programs, RunRequest,
};
use text2create_ir::change::ChangeSet;
use text2create_ir::domain::{DomainCodec, DomainRegistry};
use text2create_ir::ids::{PlanId, ProjectId, TaskId};
use text2create_ir::scalar::{Kind, ProjectPath, Timestamp};
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_orchestrator::{
    CANCELLED, CHANGED, Orchestrator, REJECTED, STOPPED, Step, duration,
};
use text2create_store::{
    ExecutionId, ExecutionState, FILES_DIRECTORY, INTERRUPTED, OpenProject, ProjectStore,
    TaskState, Transition,
};
use text2create_tools::fake::FakeTool;
use text2create_tools::{
    AppRun, Arg, Impact, Invocation, ParamKind, ParamSpec, PathScope, Performer, Permissions,
    Registry, ToolDescriptor, ToolError, ValidParams,
};

/// Appends its last argument to `ran.log` in its working directory.
const RECORD: &str = "#!/bin/sh\nfor a in \"$@\"; do last=$a; done\necho \"$last\" >> ran.log\n";

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("t2c-orchestrator-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestClock(u32);

impl Clock for TestClock {
    fn now(&mut self) -> Timestamp {
        self.0 += 1;
        Timestamp::try_from(format!(
            "2026-12-30T12:{:02}:{:02}.000Z",
            self.0 / 60,
            self.0 % 60
        ))
        .unwrap()
    }
}

struct TestIds(u128);

impl IdGenerator for TestIds {
    fn next_uuid(&mut self) -> uuid::Uuid {
        self.0 += 1;
        uuid::Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000 + self.0)
    }
}

struct TestDomain;

impl DomainCodec for TestDomain {
    fn id(&self) -> &'static str {
        "test"
    }
    fn version(&self) -> u32 {
        1
    }
    fn action_kinds(&self) -> &'static [&'static str] {
        &["compile", "download", "fail", "generate", "hang", "publish"]
    }
}

fn path(s: &str) -> ProjectPath {
    ProjectPath::try_from(s.to_owned()).unwrap()
}

fn descriptor(id: &str, impact: Impact, program: &'static str) -> ToolDescriptor {
    ToolDescriptor {
        id: Kind::try_from(id.to_owned()).unwrap(),
        version: 1,
        title: "Compile",
        summary: "Compiles a sketch.",
        performer: Performer::Program,
        params: vec![ParamSpec {
            name: "sketch",
            description: "The sketch",
            required: true,
            kind: ParamKind::Path,
        }],
        outputs: Vec::new(),
        permissions: Permissions {
            read: vec![PathScope::Under(path("firmware"))],
            executables: vec![program],
            network: if impact == Impact::Consequential {
                vec!["downloads.example.com"]
            } else {
                Vec::new()
            },
            ..Permissions::default()
        },
        impact,
        time_limit: std::time::Duration::from_secs(60),
    }
}

fn invocation(program: &'static str, params: &ValidParams) -> Result<Invocation, ToolError> {
    let sketch = params.path("sketch").unwrap();
    let mut run = Invocation::new(program);
    run.args = vec![Arg::Text("build".to_owned()), Arg::Path(sketch.clone())];
    run.reads = vec![sketch];
    Ok(run)
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(FakeTool::new(
            descriptor("test.compile", Impact::ProjectChange, "t2c-record"),
            |p| invocation("t2c-record", p),
        ))
        .unwrap();
    registry
        .register(FakeTool::new(
            descriptor("test.download", Impact::Consequential, "t2c-record"),
            |p| {
                let mut run = invocation("t2c-record", p)?;
                run.network = vec!["downloads.example.com".to_owned()];
                Ok(run)
            },
        ))
        .unwrap();
    registry
        .register(FakeTool::new(
            descriptor("test.fail", Impact::ProjectChange, "t2c-fail"),
            |p| invocation("t2c-fail", p),
        ))
        .unwrap();
    // A program that never ends, with the shortest time limit.
    let mut hang = descriptor("test.hang", Impact::ProjectChange, "t2c-hang");
    hang.time_limit = std::time::Duration::from_secs(1);
    registry
        .register(FakeTool::new(hang, |p| invocation("t2c-hang", p)))
        .unwrap();
    let mut app = descriptor("test.generate", Impact::ProjectChange, "unused");
    app.performer = Performer::Application;
    app.permissions.executables = Vec::new();
    app.permissions.read = Vec::new();
    app.permissions.write = vec![PathScope::Under(path("firmware"))];
    registry
        .register(FakeTool::application(app, |params| {
            Ok(AppRun {
                reads: Vec::new(),
                writes: vec![params.path("sketch").unwrap()],
                ai_model: false,
            })
        }))
        .unwrap();
    // A step of the application with effects outside the project.
    let mut publish = descriptor("test.publish", Impact::Consequential, "unused");
    publish.performer = Performer::Application;
    publish.permissions.executables = Vec::new();
    publish.permissions.network = Vec::new();
    registry
        .register(FakeTool::application(publish, |params| {
            Ok(AppRun {
                reads: vec![params.path("sketch").unwrap()],
                writes: Vec::new(),
                ai_model: false,
            })
        }))
        .unwrap();
    registry
}

fn write_program(dir: &Path, name: &str, script: &str) {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(name);
    fs::write(&file, script).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A project with one approved plan, in a temporary directory.
struct Env {
    root: TempDir,
    bin: PathBuf,
    registry: Registry,
    clock: TestClock,
    ids: TestIds,
    id: ProjectId,
    plan: PlanId,
    /// The plan's tasks, in order.
    tasks: Vec<TaskId>,
    /// Stops the program that is running.
    stop: Cancellation,
}

/// A task of the test plan: action, sketch, and the indices of the tasks it
/// depends on.
type Spec<'a> = (&'a str, &'a str, &'a [usize]);

impl Env {
    fn new(name: &str, specs: &[Spec<'_>]) -> (Self, OpenProject) {
        let root = TempDir::new(name);
        let bin = root.0.join("bin");
        write_program(&bin, "t2c-record", RECORD);
        write_program(&bin, "t2c-fail", "#!/bin/sh\nexit 3\n");
        write_program(
            &bin,
            "t2c-hang",
            "#!/bin/sh\nwhile true; do /bin/sleep 1; done\n",
        );
        let mut env = Self {
            root,
            bin,
            registry: registry(),
            clock: TestClock(0),
            ids: TestIds(0),
            id: ProjectId::from_uuid(uuid::Uuid::nil()),
            plan: PlanId::from_uuid(uuid::Uuid::nil()),
            tasks: Vec::new(),
            stop: Cancellation::new(),
        };
        let mut project = env
            .store()
            .create(
                &Source::user_edit(),
                "Fan".to_owned().try_into().unwrap(),
                None,
                &mut env.clock,
                &mut env.ids,
            )
            .unwrap();
        env.id = project.id();
        let tasks: Vec<Value> = specs
            .iter()
            .enumerate()
            .map(|(i, (action, sketch, depends))| {
                // Only tasks that another task depends on have a temp.
                let needed = specs.iter().any(|(_, _, d)| d.contains(&i));
                let mut task = json!({
                    "title": format!("Task {i}"),
                    "action": action,
                    "params": {"sketch": sketch},
                    "depends_on": depends.iter().map(|d| json!({"temp": format!("t{d}")})).collect::<Vec<_>>(),
                    "inputs": [], "expected_outputs": [], "addresses": []
                });
                if needed {
                    task["temp"] = json!(format!("t{i}"));
                }
                task
            })
            .collect();
        env.apply(
            &mut project,
            json!({"inputs": [], "operations": [
                {"op": "declare_domain", "domain": "test"},
                {"op": "add_plan", "goal": "Build", "tasks": tasks}
            ]}),
        );
        let plan = &project.project().document().plans[0];
        env.plan = plan.id;
        // The IR keeps tasks sorted by ID, which follows their order here.
        env.tasks = plan.tasks.iter().map(|t| t.id).collect();
        let plan = env.plan;
        env.apply(
            &mut project,
            json!({"inputs": [], "operations": [
                {"op": "decide_plan", "plan": {"id": plan.to_string()}, "decision": "approve"}
            ]}),
        );
        fs::create_dir_all(project.directory().join(FILES_DIRECTORY).join("firmware")).unwrap();
        (env, project)
    }

    fn store(&self) -> ProjectStore {
        let registry = DomainRegistry::new().register(TestDomain).unwrap();
        ProjectStore::new(self.root.0.join("projects"), Arc::new(registry))
    }

    fn apply(&mut self, project: &mut OpenProject, changes: Value) {
        let changes = ChangeSet::from_json(changes.to_string().as_bytes()).unwrap();
        project
            .apply(
                &Source::user_edit(),
                &changes,
                &mut self.clock,
                &mut self.ids,
            )
            .unwrap();
    }

    /// Calls `f` with an orchestrator of the project, the clock, and the ID
    /// generator.
    fn with<R>(
        &mut self,
        project: &mut OpenProject,
        f: impl FnOnce(&Orchestrator<'_>, &mut OpenProject, &mut TestClock, &mut TestIds) -> R,
    ) -> R {
        let broker = Broker::new(
            &self.registry,
            Programs::new(vec![self.bin.clone()]).unwrap(),
            project.directory(),
        )
        .with_cancellation(self.stop.clone());
        f(
            &Orchestrator::new(&broker),
            project,
            &mut self.clock,
            &mut self.ids,
        )
    }

    fn start(&mut self, project: &mut OpenProject) -> ExecutionId {
        let now = self.clock.now();
        project
            .start_execution(self.plan, &now, &mut self.ids)
            .unwrap()
            .id
    }

    /// One step of the execution.
    fn step(&mut self, project: &mut OpenProject, execution: ExecutionId) -> Step {
        self.with(project, |o, p, clock, ids| {
            o.step(p, execution, clock, ids).unwrap()
        })
    }

    /// The sketches the programs ran for, in order.
    fn ran(&self, project: &OpenProject) -> Vec<String> {
        fs::read_to_string(project.directory().join(FILES_DIRECTORY).join("ran.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                Path::new(l)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    fn reopen(&self, project: OpenProject) -> OpenProject {
        project.close().unwrap();
        self.store().open(self.id).unwrap()
    }

    fn state(&self, project: &OpenProject, execution: ExecutionId, task: usize) -> TaskState {
        project
            .execution(execution)
            .unwrap()
            .task(self.tasks[task])
            .unwrap()
            .state
            .clone()
    }
}

fn ran_state(step: Step) -> (TaskId, TaskState) {
    match step {
        Step::Ran { task, state, .. } => (task, state),
        other => panic!("expected a run, got {other:?}"),
    }
}

fn needs_approval(step: Step) -> RunRequest {
    match step {
        Step::NeedsApproval { request, .. } => request,
        other => panic!("expected an approval request, got {other:?}"),
    }
}

#[test]
fn tasks_run_in_dependency_order_and_the_execution_finishes() {
    // The first task depends on the last one.
    let (mut env, mut project) = Env::new(
        "order",
        &[
            ("test.compile", "firmware/a.ino", &[2]),
            ("test.compile", "firmware/b.ino", &[]),
            ("test.compile", "firmware/c.ino", &[1]),
        ],
    );
    let execution = env.start(&mut project);
    for expected in [1, 2, 0] {
        let (task, state) = ran_state(env.step(&mut project, execution));
        assert_eq!(task, env.tasks[expected]);
        assert!(matches!(state, TaskState::Succeeded { .. }), "{state:?}");
    }
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
    assert_eq!(env.ran(&project), ["b.ino", "c.ino", "a.ino"]);
    assert_eq!(
        project.execution(execution).unwrap().state,
        ExecutionState::Finished
    );
    // Every run is in the audit log.
    let started = project
        .audit_log()
        .unwrap()
        .iter()
        .filter(|e| matches!(e.event, AuditEvent::Started { .. }))
        .count();
    assert_eq!(started, 3);
}

#[test]
fn a_consequential_task_runs_only_after_the_user_approved_it() {
    let (mut env, mut project) = Env::new(
        "approval",
        &[
            ("test.download", "firmware/a.ino", &[]),
            ("test.compile", "firmware/b.ino", &[0]),
        ],
    );
    let execution = env.start(&mut project);
    let request = needs_approval(env.step(&mut project, execution));
    assert_eq!(request.task, env.tasks[0]);
    assert!(matches!(
        env.state(&project, execution, 0),
        TaskState::WaitingForApproval { .. }
    ));
    // Nothing runs until the user decides; the dependent task waits too.
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Waiting { tasks } if tasks == [env.tasks[0]]
    ));
    assert!(env.ran(&project).is_empty());

    let now = env.clock.now();
    project
        .record_approval(&request.approval_record(ApprovalDecision::Approved, now))
        .unwrap();
    let (task, state) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[0]);
    assert!(matches!(state, TaskState::Succeeded { .. }));
    ran_state(env.step(&mut project, execution));
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
    assert_eq!(env.ran(&project), ["a.ino", "b.ino"]);
    let used = project.approvals().unwrap();
    assert_eq!(used.len(), 1);
    assert!(used[0].used_at.is_some());
}

#[test]
fn a_rejected_task_is_cancelled_and_can_be_retried() {
    let (mut env, mut project) = Env::new(
        "rejected",
        &[
            ("test.download", "firmware/a.ino", &[]),
            ("test.compile", "firmware/b.ino", &[0]),
        ],
    );
    let execution = env.start(&mut project);
    let request = needs_approval(env.step(&mut project, execution));
    let now = env.clock.now();
    project
        .record_approval(&request.approval_record(ApprovalDecision::Rejected, now))
        .unwrap();
    let (_, state) = ran_state(env.step(&mut project, execution));
    assert_eq!(
        state,
        TaskState::Cancelled {
            reason: REJECTED.to_owned()
        }
    );
    assert!(env.ran(&project).is_empty());
    assert!(
        project
            .audit_log()
            .unwrap()
            .iter()
            .any(|e| matches!(e.event, AuditEvent::Rejected { .. }))
    );
    // The dependent task cannot run.
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Blocked { tasks } if tasks == [env.tasks[0]]
    ));

    // A retry asks again.
    let task = env.tasks[0];
    env.with(&mut project, |o, p, clock, ids| {
        o.retry_task(p, execution, task, clock, ids).unwrap()
    });
    let again = needs_approval(env.step(&mut project, execution));
    assert_eq!(again.digest(), request.digest());
}

#[test]
fn a_run_that_changed_after_its_approval_does_not_start() {
    let (mut env, mut project) = Env::new("changed", &[("test.download", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    let request = needs_approval(env.step(&mut project, execution));
    let now = env.clock.now();
    project
        .record_approval(&request.approval_record(ApprovalDecision::Approved, now))
        .unwrap();
    // The program is replaced after the user saw the request.
    write_program(
        &env.bin,
        "t2c-record",
        "#!/bin/sh\necho replaced >> ran.log\n",
    );
    let (_, state) = ran_state(env.step(&mut project, execution));
    assert!(matches!(
        state,
        TaskState::Failed { ref reason, .. } if reason == CHANGED
    ));
    assert!(env.ran(&project).is_empty());
}

#[test]
fn a_failed_task_blocks_its_dependents_until_the_execution_is_cancelled() {
    let (mut env, mut project) = Env::new(
        "failed",
        &[
            ("test.fail", "firmware/a.ino", &[]),
            ("test.compile", "firmware/b.ino", &[0]),
            ("test.compile", "firmware/c.ino", &[]),
        ],
    );
    let execution = env.start(&mut project);
    let (task, state) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[0]);
    assert!(matches!(
        state,
        TaskState::Failed { ref reason, .. } if reason == "The program ended with exit code 3."
    ));
    // An independent task still runs.
    let (task, _) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[2]);
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Blocked { tasks } if tasks == [env.tasks[0]]
    ));

    env.with(&mut project, |o, p, clock, _| {
        o.cancel_execution(p, execution, clock).unwrap()
    });
    assert_eq!(
        env.state(&project, execution, 1),
        TaskState::Cancelled {
            reason: CANCELLED.to_owned()
        }
    );
    assert_eq!(
        project.execution(execution).unwrap().state,
        ExecutionState::Finished
    );
    assert_eq!(env.ran(&project), ["c.ino"]);
}

#[test]
fn a_cancelled_task_can_be_retried_and_then_runs() {
    let (mut env, mut project) = Env::new(
        "cancel",
        &[
            ("test.compile", "firmware/a.ino", &[]),
            ("test.compile", "firmware/b.ino", &[]),
        ],
    );
    let execution = env.start(&mut project);
    let task = env.tasks[0];
    env.with(&mut project, |o, p, clock, _| {
        o.cancel_task(p, execution, task, "Later.", clock).unwrap()
    });
    let (task, _) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[1]);
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Blocked { .. }
    ));
    let task = env.tasks[0];
    env.with(&mut project, |o, p, clock, ids| {
        o.retry_task(p, execution, task, clock, ids).unwrap()
    });
    let (task, _) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[0]);
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
    assert_eq!(env.ran(&project), ["b.ino", "a.ino"]);
}

#[test]
fn an_execution_continues_after_a_restart_without_running_tasks_again() {
    let (mut env, mut project) = Env::new(
        "restart",
        &[
            ("test.compile", "firmware/a.ino", &[]),
            ("test.compile", "firmware/b.ino", &[0]),
            ("test.compile", "firmware/c.ino", &[1]),
        ],
    );
    let execution = env.start(&mut project);
    ran_state(env.step(&mut project, execution));
    // The application stops between two tasks.
    let mut project = env.reopen(project);
    assert!(
        project
            .recover_interrupted_runs(&env.clock.now())
            .unwrap()
            .is_empty()
    );
    ran_state(env.step(&mut project, execution));

    // The application stops while the last task runs: its start is stored,
    // but its end is not.
    let request =
        text2create_ir::scalar::Digest::try_from(format!("sha256:{}", "c".repeat(64))).unwrap();
    let now = env.clock.now();
    project
        .transition_task(execution, env.tasks[2], Transition::Start { request }, &now)
        .unwrap();
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Busy { task } if task == env.tasks[2]
    ));
    let mut project = env.reopen(project);
    let now = env.clock.now();
    assert_eq!(project.recover_interrupted_runs(&now).unwrap().len(), 1);
    assert!(matches!(
        env.state(&project, execution, 2),
        TaskState::Failed { ref reason, .. } if reason == INTERRUPTED
    ));
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Blocked { .. }
    ));
    let task = env.tasks[2];
    env.with(&mut project, |o, p, clock, ids| {
        o.retry_task(p, execution, task, clock, ids).unwrap()
    });
    ran_state(env.step(&mut project, execution));
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
    // Each task's program ran exactly once.
    assert_eq!(env.ran(&project), ["a.ino", "b.ino", "c.ino"]);
}

#[test]
fn a_step_of_the_application_is_handed_to_the_application() {
    let (mut env, mut project) = Env::new(
        "application",
        &[
            ("test.generate", "firmware/a.ino", &[]),
            ("test.compile", "firmware/a.ino", &[0]),
        ],
    );
    let execution = env.start(&mut project);
    let step = env.step(&mut project, execution);
    assert!(matches!(step, Step::ApplicationStep { task, .. } if task == env.tasks[0]));
    // Nothing else starts while it runs.
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Busy { .. }
    ));
    let (first, second) = (env.tasks[0], env.tasks[1]);
    let run = env.with(&mut project, |o, p, clock, _| {
        // Only a running step of the application can be finished.
        assert!(
            o.finish_application_step(p, execution, second, Ok(()), clock)
                .is_err()
        );
        o.finish_application_step(p, execution, first, Ok(()), clock)
            .unwrap()
    });
    assert!(matches!(run.state, TaskState::Succeeded { .. }));
    ran_state(env.step(&mut project, execution));
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
}

#[test]
fn a_paused_execution_starts_no_task_until_it_is_resumed() {
    let (mut env, mut project) = Env::new("pause", &[("test.compile", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    let now = env.clock.now();
    project.pause_execution(execution, &now).unwrap();
    assert!(matches!(env.step(&mut project, execution), Step::Paused));
    // Pause survives a restart.
    let mut project = env.reopen(project);
    assert!(matches!(env.step(&mut project, execution), Step::Paused));
    assert!(env.ran(&project).is_empty());
    let now = env.clock.now();
    project.resume_execution(execution, &now).unwrap();
    ran_state(env.step(&mut project, execution));
    assert!(matches!(env.step(&mut project, execution), Step::Finished));
}

#[test]
fn a_task_the_broker_refuses_fails_with_the_reason() {
    // The plan is archived after the execution started.
    let (mut env, mut project) = Env::new("refused", &[("test.compile", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    let plan = env.plan;
    env.apply(
        &mut project,
        json!({"inputs": [], "operations": [
            {"op": "decide_plan", "plan": {"id": plan.to_string()}, "decision": "archive"}
        ]}),
    );
    let (_, state) = ran_state(env.step(&mut project, execution));
    assert!(matches!(
        state,
        TaskState::Failed { ref reason, request: None } if reason.contains("not approved")
    ));
    assert!(env.ran(&project).is_empty());
}

#[test]
fn a_consequential_step_of_the_application_waits_for_approval_first() {
    let (mut env, mut project) =
        Env::new("app-approval", &[("test.publish", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    let request = needs_approval(env.step(&mut project, execution));
    assert!(matches!(
        env.step(&mut project, execution),
        Step::Waiting { .. }
    ));
    let now = env.clock.now();
    project
        .record_approval(&request.approval_record(ApprovalDecision::Approved, now))
        .unwrap();
    assert!(matches!(
        env.step(&mut project, execution),
        Step::ApplicationStep { task, .. } if task == env.tasks[0]
    ));
    assert!(matches!(
        env.state(&project, execution, 0),
        TaskState::Running { .. }
    ));
}

#[test]
fn a_program_that_runs_too_long_fails_with_its_time_limit() {
    let (mut env, mut project) = Env::new("hang", &[("test.hang", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    let (task, state) = ran_state(env.step(&mut project, execution));
    assert_eq!(task, env.tasks[0]);
    assert!(
        matches!(
            state,
            TaskState::Failed { ref reason, request: Some(_) }
                if reason == "The program ran longer than its time limit of 1 second and was stopped."
        ),
        "{state:?}"
    );
    // It can be retried like any failed task.
    let task = env.tasks[0];
    env.with(&mut project, |o, p, clock, ids| {
        o.retry_task(p, execution, task, clock, ids).unwrap()
    });
    assert_eq!(env.state(&project, execution, 0), TaskState::Pending);
}

#[test]
fn a_program_the_user_stops_fails_and_says_so() {
    let (mut env, mut project) = Env::new("stop", &[("test.hang", "firmware/a.ino", &[])]);
    let execution = env.start(&mut project);
    // A stop asked for before the program starts stops it as it starts.
    env.stop.cancel();
    let (_, state) = ran_state(env.step(&mut project, execution));
    assert!(
        matches!(state, TaskState::Failed { ref reason, .. } if reason == STOPPED),
        "{state:?}"
    );
}

#[test]
fn time_limits_are_shown_in_words() {
    use std::time::Duration;
    assert_eq!(duration(Duration::from_secs(1)), "1 second");
    assert_eq!(duration(Duration::from_secs(90)), "90 seconds");
    assert_eq!(duration(Duration::from_secs(60)), "1 minute");
    assert_eq!(duration(Duration::from_secs(600)), "10 minutes");
}
