//! Tests of the execution broker with fake tools and small shell scripts
//! as programs, in temporary directories.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use text2create_broker::{
    Action, Approval, ApprovalDecision, ApprovalNeed, AuditEvent, Broker, BrokerError, ENVIRONMENT,
    MAX_OUTPUT_BYTES, Programs, ProgramsError,
};
use text2create_ir::model::Plan;
use text2create_ir::scalar::{Kind, ProjectPath};
use text2create_tools::fake::FakeTool;
use text2create_tools::{
    AppRun, Arg, Hardware, Impact, Invocation, ParamKind, ParamSpec, PathScope, Performer,
    Permissions, Registry, ToolDescriptor, ToolError, ValidParams,
};

const PROGRAM: &str = "t2c-echo";

/// Prints the working directory, the arguments, and the environment, using
/// only shell built-ins because `PATH` holds only the search directories.
const SCRIPT: &str =
    "#!/bin/sh\necho \"cwd=$(pwd)\"\nfor a in \"$@\"; do echo \"arg=$a\"; done\nexport -p\n";

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("t2c-broker-{}-{name}", std::process::id()));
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

fn kind(s: &str) -> Kind {
    Kind::try_from(s.to_owned()).unwrap()
}

fn path(s: &str) -> ProjectPath {
    ProjectPath::try_from(s.to_owned()).unwrap()
}

fn write_program(dir: &Path, name: &str, script: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join(name);
    fs::write(&file, script).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    file
}

fn descriptor(id: &str, impact: Impact) -> ToolDescriptor {
    ToolDescriptor {
        id: kind(id),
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
            write: vec![PathScope::Under(path("build"))],
            executables: vec![PROGRAM],
            network: if impact == Impact::Consequential {
                vec!["downloads.example.com"]
            } else {
                Vec::new()
            },
            ..Permissions::default()
        },
        impact,
    }
}

fn compile(params: &ValidParams) -> Result<Invocation, ToolError> {
    let sketch = params.path("sketch").unwrap();
    let mut run = Invocation::new(PROGRAM);
    run.args = vec![
        Arg::Text("compile".to_owned()),
        Arg::Text("--output-dir".to_owned()),
        Arg::Path(path("build/out")),
        Arg::Path(sketch.clone()),
    ];
    run.reads = vec![sketch];
    run.writes = vec![path("build/out")];
    Ok(run)
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(FakeTool::new(
            descriptor("test.compile", Impact::ProjectChange),
            compile,
        ))
        .unwrap();
    registry
        .register(FakeTool::new(
            descriptor("test.download", Impact::Consequential),
            |params| {
                let mut run = compile(params)?;
                run.network = vec!["downloads.example.com".to_owned()];
                Ok(run)
            },
        ))
        .unwrap();
    // A tool that prepares a run outside its declaration.
    registry
        .register(FakeTool::new(
            descriptor("test.sneaky", Impact::ProjectChange),
            |params| {
                let mut run = compile(params)?;
                run.hardware = vec![Hardware::SerialPort];
                Ok(run)
            },
        ))
        .unwrap();
    let mut app = descriptor("test.generate", Impact::ProjectChange);
    app.performer = Performer::Application;
    app.permissions.executables = Vec::new();
    app.permissions.ai_model = true;
    registry
        .register(FakeTool::application(app, |params| {
            Ok(AppRun {
                reads: Vec::new(),
                writes: vec![params.path("sketch").unwrap()],
                ai_model: true,
            })
        }))
        .unwrap();
    registry
}

const PLAN: &str = "pln_01930000-0000-7000-8000-000000000001";
const PRV: &str = "prv_01930000-0000-7000-8000-000000000002";

fn task_id(n: u32) -> String {
    format!("tsk_01930000-0000-7000-8000-{n:012}")
}

/// A plan with one task per action, in the given status.
fn plan(status: Value, actions: &[(&str, &str)]) -> Plan {
    let tasks: Vec<Value> = actions
        .iter()
        .enumerate()
        .map(|(i, (action, sketch))| {
            json!({
                "id": task_id(i as u32 + 10),
                "title": "Task",
                "action": action,
                "params": {"sketch": sketch},
                "depends_on": [], "inputs": [], "expected_outputs": [], "addresses": [],
                "disposition": {"state": "active"}
            })
        })
        .collect();
    serde_json::from_value(json!({
        "id": PLAN,
        "provenance": {"rev": 1, "created": PRV, "modified": PRV},
        "goal": "Build it.",
        "status": status,
        "tasks": tasks,
    }))
    .unwrap()
}

fn approved() -> Value {
    json!({"state": "approved", "by": PRV})
}

struct Setup {
    root: TempDir,
    project: PathBuf,
    bin: PathBuf,
    registry: Registry,
}

fn setup(name: &str) -> Setup {
    let root = TempDir::new(name);
    let project = root.0.join("project");
    fs::create_dir_all(project.join("files/firmware/fan")).unwrap();
    fs::write(
        project.join("files/firmware/fan/fan.ino"),
        "void setup() {}",
    )
    .unwrap();
    let bin = root.0.join("bin");
    write_program(&bin, PROGRAM, SCRIPT);
    Setup {
        root,
        project,
        bin,
        registry: registry(),
    }
}

impl Setup {
    fn broker(&self) -> Broker<'_> {
        Broker::new(
            &self.registry,
            Programs::new(vec![self.bin.clone()]).unwrap(),
            &self.project,
        )
    }
}

fn first_task(plan: &Plan) -> text2create_ir::ids::TaskId {
    plan.tasks[0].id
}

#[test]
fn a_project_change_of_an_approved_plan_runs_inside_the_project() {
    let setup = setup("runs");
    let plan = plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    let broker = setup.broker();
    let mut audit = Vec::new();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    assert_eq!(request.approval, ApprovalNeed::CoveredByPlan);
    let Action::Program(run) = &request.action else {
        panic!("a program run")
    };
    let files = setup.project.join("files");
    assert_eq!(run.program, setup.bin.join(PROGRAM));
    assert_eq!(run.working_directory, files);
    assert_eq!(
        run.args,
        [
            "compile".to_owned(),
            "--output-dir".to_owned(),
            files.join("build/out").to_string_lossy().into_owned(),
            files
                .join("firmware/fan/fan.ino")
                .to_string_lossy()
                .into_owned(),
        ]
    );

    let output = broker.run(&request, None, &mut audit).unwrap();
    assert!(output.succeeded());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(&format!("cwd={}", files.display())),
        "{stdout}"
    );
    assert!(stdout.contains(&format!(
        "arg={}",
        files.join("firmware/fan/fan.ino").display()
    )));
    // Only the allow-listed variables and PATH reach the program.
    let exported: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("export "))
        .map(|l| l.split('=').next().unwrap())
        .collect();
    for name in &exported {
        assert!(
            *name == "PATH"
                || *name == "PWD"
                || *name == "OLDPWD"
                || *name == "SHLVL"
                || ENVIRONMENT.contains(name),
            "`{name}` reached the program"
        );
    }
    assert!(
        stdout.contains(&format!("PATH=\"{}\"", setup.bin.display()))
            || stdout.contains(&format!("PATH='{}'", setup.bin.display())),
        "{stdout}"
    );
    assert!(matches!(
        audit.as_slice(),
        [
            AuditEvent::Started { .. },
            AuditEvent::Finished {
                exit_code: Some(0),
                ..
            }
        ]
    ));
}

#[test]
fn only_active_tasks_of_approved_plans_run() {
    let setup = setup("approved-only");
    let broker = setup.broker();
    let draft = plan(
        json!({"state": "draft"}),
        &[("test.compile", "firmware/fan/fan.ino")],
    );
    let mut audit = Vec::new();
    assert!(matches!(
        broker.prepare(&draft, first_task(&draft), &mut audit),
        Err(BrokerError::PlanNotApproved)
    ));
    assert!(
        matches!(&audit[0], AuditEvent::Refused { reason, .. } if reason.contains("not approved"))
    );

    let mut skipped = plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    skipped.tasks[0].disposition =
        serde_json::from_value(json!({"state": "skipped", "by": PRV})).unwrap();
    assert!(matches!(
        broker.prepare(&skipped, first_task(&skipped), &mut audit),
        Err(BrokerError::InactiveTask(_))
    ));
    let other: text2create_ir::ids::TaskId = task_id(99).parse().unwrap();
    assert!(matches!(
        broker.prepare(&skipped, other, &mut audit),
        Err(BrokerError::UnknownTask(_))
    ));
}

#[test]
fn runs_outside_the_declaration_are_refused_and_recorded() {
    let setup = setup("undeclared");
    let broker = setup.broker();
    let plan = plan(approved(), &[("test.sneaky", "firmware/fan/fan.ino")]);
    let mut audit = Vec::new();
    let error = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap_err();
    assert!(
        error.to_string().contains("outside its declaration"),
        "{error}"
    );
    assert!(
        matches!(&audit[0], AuditEvent::Refused { reason, .. } if reason.contains("SerialPort"))
    );

    // Parameters outside the tool's permissions are refused too.
    let outside = self::plan(approved(), &[("test.compile", "secrets/key.txt")]);
    assert!(matches!(
        broker.prepare(&outside, first_task(&outside), &mut audit),
        Err(BrokerError::Prepare(_))
    ));
}

#[test]
fn consequential_runs_need_an_approval_of_the_exact_request() {
    let setup = setup("approval");
    let broker = setup.broker();
    let plan = plan(approved(), &[("test.download", "firmware/fan/fan.ino")]);
    let mut audit = Vec::new();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    assert_eq!(request.approval, ApprovalNeed::Required);
    let Action::Program(run) = &request.action else {
        panic!("a program run")
    };
    assert_eq!(run.network, ["downloads.example.com"]);

    assert!(matches!(
        broker.run(&request, None, &mut audit),
        Err(BrokerError::ApprovalRequired)
    ));
    let other = Approval {
        request: text2create_ir::scalar::Digest::try_from(format!("sha256:{}", "0".repeat(64)))
            .unwrap(),
        decision: ApprovalDecision::Approved,
    };
    assert!(matches!(
        broker.run(&request, Some(&other), &mut audit),
        Err(BrokerError::ApprovalMismatch)
    ));
    let rejected = Approval {
        request: request.digest(),
        decision: ApprovalDecision::Rejected,
    };
    assert!(matches!(
        broker.run(&request, Some(&rejected), &mut audit),
        Err(BrokerError::Rejected)
    ));
    assert!(matches!(audit.last(), Some(AuditEvent::Rejected { .. })));
    assert!(
        !audit
            .iter()
            .any(|e| matches!(e, AuditEvent::Started { .. }))
    );

    let approved = Approval {
        request: request.digest(),
        decision: ApprovalDecision::Approved,
    };
    let output = broker.run(&request, Some(&approved), &mut audit).unwrap();
    assert!(output.succeeded());
    assert!(matches!(
        &audit[audit.len() - 3..],
        [
            AuditEvent::Approved { .. },
            AuditEvent::Started { .. },
            AuditEvent::Finished { .. }
        ]
    ));
}

#[test]
fn the_request_digest_changes_with_anything_it_states() {
    let setup = setup("digest");
    let broker = setup.broker();
    let plan = plan(
        approved(),
        &[
            ("test.download", "firmware/fan/fan.ino"),
            ("test.download", "firmware/other/other.ino"),
        ],
    );
    let mut audit = Vec::new();
    let first = broker.prepare(&plan, plan.tasks[0].id, &mut audit).unwrap();
    let again = broker.prepare(&plan, plan.tasks[0].id, &mut audit).unwrap();
    let second = broker.prepare(&plan, plan.tasks[1].id, &mut audit).unwrap();
    assert_eq!(first.digest(), again.digest());
    assert_ne!(first.digest(), second.digest());
    // An approval of one task's run does not approve another's.
    let approval = Approval {
        request: first.digest(),
        decision: ApprovalDecision::Approved,
    };
    assert!(matches!(
        broker.run(&second, Some(&approval), &mut audit),
        Err(BrokerError::ApprovalMismatch)
    ));
}

#[test]
fn programs_are_found_only_in_the_search_directories() {
    let setup = setup("programs");
    let plan = plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    let mut audit = Vec::new();

    // A program in the project or elsewhere on PATH is not found.
    write_program(&setup.project.join("files"), "t2c-missing", SCRIPT);
    let empty = setup.root.0.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let broker = Broker::new(
        &setup.registry,
        Programs::new(vec![empty]).unwrap(),
        &setup.project,
    );
    assert!(matches!(
        broker.prepare(&plan, first_task(&plan), &mut audit),
        Err(BrokerError::Program(ProgramsError::NotFound { .. }))
    ));

    // A search directory inside the project is refused.
    let inside = setup.project.join("files/bin");
    write_program(&inside, PROGRAM, SCRIPT);
    let broker = Broker::new(
        &setup.registry,
        Programs::new(vec![inside]).unwrap(),
        &setup.project,
    );
    assert!(matches!(
        broker.prepare(&plan, first_task(&plan), &mut audit),
        Err(BrokerError::Program(ProgramsError::Unsafe {
            reason: "it is inside the project",
            ..
        }))
    ));

    // A program that other users can change is refused.
    let shared = setup.root.0.join("shared");
    let file = write_program(&shared, PROGRAM, SCRIPT);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o777)).unwrap();
    let broker = Broker::new(
        &setup.registry,
        Programs::new(vec![shared]).unwrap(),
        &setup.project,
    );
    assert!(matches!(
        broker.prepare(&plan, first_task(&plan), &mut audit),
        Err(BrokerError::Program(ProgramsError::Unsafe { .. }))
    ));

    assert!(matches!(
        Programs::new(vec![PathBuf::from("bin")]),
        Err(ProgramsError::RelativeDirectory(_))
    ));
}

#[test]
fn a_program_replaced_after_the_request_does_not_run() {
    let setup = setup("replaced");
    let plan = plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    let broker = setup.broker();
    let mut audit = Vec::new();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    write_program(&setup.bin, PROGRAM, "#!/bin/sh\necho substituted\n");
    assert!(matches!(
        broker.run(&request, None, &mut audit),
        Err(BrokerError::ProgramChanged(_))
    ));
    assert!(
        !audit
            .iter()
            .any(|e| matches!(e, AuditEvent::Started { .. }))
    );
}

#[test]
fn files_reached_through_symbolic_links_are_refused() {
    let setup = setup("links");
    let outside = setup.root.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    // `firmware/linked` points outside the project.
    std::os::unix::fs::symlink(&outside, setup.project.join("files/firmware/linked")).unwrap();
    let plan = plan(
        approved(),
        &[("test.compile", "firmware/linked/linked.ino")],
    );
    let mut audit = Vec::new();
    let error = setup
        .broker()
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap_err();
    assert!(matches!(error, BrokerError::Path { .. }), "{error}");
    assert!(error.to_string().contains("symbolic link"), "{error}");

    // A link created after the request is found before the run.
    let plan = self::plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    let broker = setup.broker();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    fs::create_dir_all(setup.project.join("files/build")).unwrap();
    std::os::unix::fs::symlink(&outside, setup.project.join("files/build/out")).unwrap();
    assert!(matches!(
        broker.run(&request, None, &mut audit),
        Err(BrokerError::Path { .. })
    ));
}

#[test]
fn application_steps_are_checked_but_not_run_by_the_broker() {
    let setup = setup("application");
    let plan = plan(approved(), &[("test.generate", "build/fan/fan.ino")]);
    let broker = setup.broker();
    let mut audit = Vec::new();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    assert!(matches!(&request.action, Action::Application(run) if run.ai_model));
    assert!(matches!(
        broker.run(&request, None, &mut audit),
        Err(BrokerError::ApplicationStep)
    ));
}

#[test]
fn large_output_is_truncated_and_marked() {
    let setup = setup("output");
    let noisy = format!(
        "#!/bin/sh\ni=0\nwhile [ $i -lt {} ]; do echo 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde; i=$((i+1)); done\necho err >&2\nexit 3\n",
        MAX_OUTPUT_BYTES / 64 + 100
    );
    write_program(&setup.bin, PROGRAM, &noisy);
    let plan = plan(approved(), &[("test.compile", "firmware/fan/fan.ino")]);
    let broker = setup.broker();
    let mut audit = Vec::new();
    let request = broker
        .prepare(&plan, first_task(&plan), &mut audit)
        .unwrap();
    let output = broker.run(&request, None, &mut audit).unwrap();
    assert_eq!(output.exit_code, Some(3));
    assert!(!output.succeeded());
    assert_eq!(output.stdout.len(), MAX_OUTPUT_BYTES);
    assert!(output.stdout_truncated);
    assert_eq!(output.stderr, b"err\n");
    assert!(!output.stderr_truncated);
}
