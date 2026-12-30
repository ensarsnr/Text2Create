//! Tests of tool declarations, parameter validation, prepared runs, and plan
//! checks, with fake tools. Nothing runs a program.

use std::time::Duration;

use serde_json::{Value, json};
use text2create_ir::model::Plan;
use text2create_ir::scalar::{Kind, ProjectPath};
use text2create_tools::fake::FakeTool;
use text2create_tools::{
    AppRun, Arg, Hardware, Impact, Invocation, MAX_TIME_LIMIT, MIN_TIME_LIMIT, OutputKind,
    OutputSpec, ParamKind, ParamProblem, ParamSpec, PathScope, Performer, Permissions, PlanProblem,
    PrepareError, RegistrationError, Registry, Run, ToolDescriptor, ToolError, json_schema,
};

fn kind(s: &str) -> Kind {
    Kind::try_from(s.to_owned()).unwrap()
}

fn path(s: &str) -> ProjectPath {
    ProjectPath::try_from(s.to_owned()).unwrap()
}

const BOARDS: &[&str] = &["esp32", "uno"];

/// A compile tool like the Arduino CLI's: it reads the sketch directory and
/// writes the build directory.
fn compile_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        id: kind("test.fake.compile"),
        version: 1,
        title: "Compile the firmware",
        summary: "Compiles a sketch for a board and reports errors and warnings.",
        performer: Performer::Program,
        params: vec![
            ParamSpec {
                name: "sketch",
                description: "The sketch file",
                required: true,
                kind: ParamKind::Path,
            },
            ParamSpec {
                name: "board",
                description: "The board",
                required: true,
                kind: ParamKind::Choice(BOARDS),
            },
            ParamSpec {
                name: "jobs",
                description: "Parallel jobs",
                required: false,
                kind: ParamKind::Integer { min: 1, max: 16 },
            },
            ParamSpec {
                name: "verbose",
                description: "Show every command",
                required: false,
                kind: ParamKind::Boolean,
            },
            ParamSpec {
                name: "defines",
                description: "Preprocessor definitions",
                required: false,
                kind: ParamKind::List {
                    item: Box::new(ParamKind::Text { max_chars: 20 }),
                    max_items: 3,
                },
            },
        ],
        outputs: vec![
            OutputSpec {
                name: "firmware",
                description: "The firmware image",
                kind: OutputKind::Artifact {
                    kind: kind("test.firmware"),
                },
            },
            OutputSpec {
                name: "diagnostics",
                description: "Compiler errors and warnings",
                kind: OutputKind::Diagnostics,
            },
        ],
        permissions: Permissions {
            read: vec![PathScope::Under(path("firmware"))],
            write: vec![PathScope::Under(path("build"))],
            executables: vec!["arduino-cli"],
            ..Permissions::default()
        },
        impact: Impact::ProjectChange,
        time_limit: std::time::Duration::from_secs(60),
    }
}

/// The run the compile tool prepares: the sketch as a path argument, and
/// the parameters as separate arguments.
fn compile_run(params: &text2create_tools::ValidParams) -> Result<Invocation, ToolError> {
    let sketch = params.path("sketch").unwrap();
    if !sketch.as_str().ends_with(".ino") {
        return Err(ToolError {
            reason: "the sketch must be a `.ino` file".to_owned(),
        });
    }
    let mut run = Invocation::new("arduino-cli");
    run.args = vec![
        Arg::Text("compile".to_owned()),
        Arg::Text("--fqbn".to_owned()),
        Arg::Text(params.text("board").unwrap().to_owned()),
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
        .register(FakeTool::new(compile_descriptor(), compile_run))
        .unwrap();
    registry
}

fn valid() -> Value {
    json!({ "sketch": "firmware/fan.ino", "board": "esp32" })
}

fn problems(result: Result<text2create_tools::PreparedRun, PrepareError>) -> Vec<(String, String)> {
    match result.unwrap_err() {
        PrepareError::InvalidParams { problems, .. } => problems
            .into_iter()
            .map(|p| (p.at.clone(), p.problem.to_string()))
            .collect(),
        other => panic!("expected invalid parameters, got {other:?}"),
    }
}

#[test]
fn tools_are_registered_with_their_declarations_and_versions() {
    let mut registry = registry();
    let id = kind("test.fake.compile");
    let tool = registry.get(&id, 1).unwrap();
    assert_eq!(tool.descriptor(), &compile_descriptor());
    assert_eq!(tool.descriptor().impact, Impact::ProjectChange);
    assert_eq!(tool.descriptor().permissions.executables, ["arduino-cli"]);
    assert!(registry.get(&id, 2).is_none());
    assert!(registry.get(&kind("test.fake.other"), 1).is_none());

    let mut second = compile_descriptor();
    second.version = 2;
    second.title = "Compile the firmware, version 2";
    registry
        .register(FakeTool::new(second, compile_run))
        .unwrap();
    assert_eq!(registry.latest(&id).unwrap().descriptor().version, 2);
    assert_eq!(registry.get(&id, 1).unwrap().descriptor().version, 1);
    let listed: Vec<(String, u32)> = registry
        .descriptors()
        .map(|d| (d.id.as_str().to_owned(), d.version))
        .collect();
    assert_eq!(
        listed,
        [
            ("test.fake.compile".to_owned(), 1),
            ("test.fake.compile".to_owned(), 2)
        ]
    );

    assert_eq!(
        registry
            .register(FakeTool::new(compile_descriptor(), compile_run))
            .unwrap_err(),
        RegistrationError::Duplicate { id, version: 1 }
    );
}

/// A change, and a part of the error message it causes.
type Case<T> = (Box<dyn Fn(&mut T)>, &'static str);

#[test]
fn inconsistent_declarations_are_refused() {
    let cases: Vec<Case<ToolDescriptor>> = vec![
        (
            Box::new(|d| d.version = 0),
            "the version must be at least 1",
        ),
        (Box::new(|d| d.summary = " "), "the title and the summary"),
        (
            Box::new(|d| d.params[0].name = "Sketch"),
            "parameter name `Sketch`",
        ),
        (
            Box::new(|d| d.params[1].name = "sketch"),
            "`sketch` is declared twice",
        ),
        (
            Box::new(|d| d.params[1].kind = ParamKind::Choice(&[])),
            "must have choices",
        ),
        (
            Box::new(|d| d.params[1].kind = ParamKind::Choice(&["a", "a"])),
            "distinct, non-empty choices",
        ),
        (
            Box::new(|d| d.params[2].kind = ParamKind::Integer { min: 5, max: 1 }),
            "minimum below its maximum",
        ),
        (
            Box::new(|d| d.params[4].kind = ParamKind::Text { max_chars: 0 }),
            "1 to 16,384 characters",
        ),
        (
            Box::new(|d| {
                d.params[4].kind = ParamKind::List {
                    item: Box::new(ParamKind::List {
                        item: Box::new(ParamKind::Boolean),
                        max_items: 2,
                    }),
                    max_items: 2,
                }
            }),
            "list of lists",
        ),
        (
            Box::new(|d| d.outputs[1].name = "firmware"),
            "`firmware` is declared twice",
        ),
        (
            Box::new(|d| d.permissions.executables = vec!["/bin/sh"]),
            "program name `/bin/sh`",
        ),
        (
            Box::new(|d| d.permissions.executables = vec!["arduino cli"]),
            "program name `arduino cli`",
        ),
        (
            Box::new(|d| d.permissions.network = vec!["https://example.com"]),
            "host `https://example.com`",
        ),
        // Declarations may not understate their impact.
        (
            Box::new(|d| d.impact = Impact::ReadOnly),
            "lower than its permissions",
        ),
        (
            Box::new(|d| d.permissions.hardware = vec![Hardware::SerialPort]),
            "lower than its permissions imply (Consequential)",
        ),
        (
            Box::new(|d| d.permissions.network = vec!["downloads.example.com"]),
            "lower than its permissions imply (Consequential)",
        ),
    ];
    for (change, expected) in cases {
        let mut descriptor = compile_descriptor();
        change(&mut descriptor);
        let error = Registry::new()
            .register(FakeTool::new(descriptor, compile_run))
            .unwrap_err();
        assert!(
            matches!(&error, RegistrationError::Invalid { reason, .. } if reason.contains(expected)),
            "{error} does not mention {expected}"
        );
    }
    // A consequential tool may declare network and hardware access.
    let mut flash = compile_descriptor();
    flash.permissions.hardware = vec![Hardware::SerialPort];
    flash.permissions.network = vec!["downloads.example.com"];
    flash.impact = Impact::Consequential;
    Registry::new()
        .register(FakeTool::new(flash, compile_run))
        .unwrap();
}

#[test]
fn valid_parameters_prepare_a_run_with_an_argument_list() {
    let run = registry()
        .prepare(
            &kind("test.fake.compile"),
            None,
            &json!({
                "sketch": "firmware/fan.ino",
                "board": "esp32",
                "jobs": 4,
                "verbose": false,
                "defines": ["FAN_PIN=5", "DEBUG"],
            }),
        )
        .unwrap();
    assert_eq!(run.tool, kind("test.fake.compile"));
    assert_eq!(run.version, 1);
    assert_eq!(run.impact, Impact::ProjectChange);
    assert_eq!(run.params.integer("jobs"), Some(4));
    assert_eq!(run.params.boolean("verbose"), Some(false));
    assert_eq!(run.params.list("defines").unwrap().len(), 2);
    assert_eq!(run.params.text("missing"), None);
    let Run::Program(invocation) = &run.run else {
        panic!("a program run")
    };
    assert_eq!(invocation.executable, "arduino-cli");
    assert_eq!(invocation.args[2], Arg::Text("esp32".to_owned()));
    assert_eq!(invocation.args[5], Arg::Path(path("firmware/fan.ino")));

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Compile {
        sketch: String,
        board: String,
        jobs: Option<u8>,
    }
    assert_eq!(
        run.params.deserialize::<Compile>().unwrap(),
        Compile {
            sketch: "firmware/fan.ino".to_owned(),
            board: "esp32".to_owned(),
            jobs: Some(4),
        }
    );
}

#[test]
fn invalid_parameters_are_refused_with_every_problem_and_where_it_is() {
    let registry = registry();
    let id = kind("test.fake.compile");
    assert_eq!(
        problems(registry.prepare(
            &id,
            None,
            &json!({
                "board": "mega",
                "jobs": 0,
                "verbose": "yes",
                "defines": ["", "A\u{0}B", "x".repeat(21)],
                "shell": "rm -rf /",
            }),
        )),
        [
            (
                "/shell".to_owned(),
                "the tool has no such parameter".to_owned()
            ),
            (
                "/sketch".to_owned(),
                "this parameter is required".to_owned()
            ),
            (
                "/board".to_owned(),
                "expected one of: esp32, uno".to_owned()
            ),
            (
                "/jobs".to_owned(),
                "expected a whole number from 1 to 16".to_owned()
            ),
            ("/verbose".to_owned(), "expected true or false".to_owned()),
            ("/defines/0".to_owned(), "must not be empty".to_owned()),
            (
                "/defines/1".to_owned(),
                "contains a control character".to_owned()
            ),
            (
                "/defines/2".to_owned(),
                "longer than 20 characters".to_owned()
            ),
        ]
    );
    for (sketch, reason) in [
        ("/etc/passwd", "absolute path"),
        ("firmware/../../secret", "empty, '.', or '..' component"),
        ("firmware\\fan.ino", "backslash"),
    ] {
        assert_eq!(
            problems(registry.prepare(&id, None, &json!({ "sketch": sketch, "board": "uno" }))),
            [(
                "/sketch".to_owned(),
                format!("not a project path ({reason})")
            )]
        );
    }
    for (jobs, expected) in [
        (json!(2.5), "expected a whole number from 1 to 16"),
        (json!("4"), "expected a whole number"),
        (json!(1e300), "expected a whole number from 1 to 16"),
    ] {
        let mut params = valid();
        params["jobs"] = jobs;
        assert_eq!(
            problems(registry.prepare(&id, None, &params)),
            [("/jobs".to_owned(), expected.to_owned())]
        );
    }
    let mut params = valid();
    params["defines"] = json!(["A", "B", "C", "D"]);
    assert_eq!(
        problems(registry.prepare(&id, None, &params)),
        [("/defines".to_owned(), "more than 3 items".to_owned())]
    );
    assert_eq!(
        problems(registry.prepare(&id, None, &json!(["firmware/fan.ino"]))),
        [(
            String::new(),
            "the parameters must be a JSON object".to_owned()
        )]
    );
    // Unknown names are shown escaped and shortened.
    let long = format!("a/b~{}", "x".repeat(100));
    let mut params = valid();
    params[long.as_str()] = json!(1);
    let found = problems(registry.prepare(&id, None, &params));
    assert_eq!(found.len(), 1);
    assert!(found[0].0.starts_with("/a~1b~0xxx"), "{}", found[0].0);
    assert!(found[0].0.len() < 80);
}

#[test]
fn unknown_tools_and_refusals_are_reported_and_nothing_is_prepared() {
    let registry = registry();
    let id = kind("test.fake.compile");
    assert_eq!(
        registry
            .prepare(&kind("test.fake.flash"), None, &valid())
            .unwrap_err(),
        PrepareError::UnknownTool {
            id: kind("test.fake.flash"),
            version: None
        }
    );
    let error = registry.prepare(&id, Some(3), &valid()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "no tool test.fake.compile is registered in version 3"
    );

    // Valid parameters that the tool refuses together.
    let error = registry
        .prepare(
            &id,
            None,
            &json!({ "sketch": "firmware/fan.c", "board": "uno" }),
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "test.fake.compile refused the parameters: the sketch must be a `.ino` file"
    );
}

/// A registry with a tool that prepares the given run, whatever the
/// parameters.
fn preparing(run: Invocation) -> Registry {
    let mut registry = Registry::new();
    registry
        .register(FakeTool::new(
            compile_descriptor(),
            move |_| Ok(run.clone()),
        ))
        .unwrap();
    registry
}

#[test]
fn runs_beyond_the_declared_permissions_are_refused() {
    let id = kind("test.fake.compile");
    let ok = || {
        let mut run = Invocation::new("arduino-cli");
        run.reads = vec![path("firmware/fan.ino")];
        run.writes = vec![path("build/out")];
        run.artifacts = vec![(path("build/out"), kind("test.firmware"))];
        run
    };
    preparing(ok()).prepare(&id, None, &valid()).unwrap();

    let cases: Vec<Case<Invocation>> = vec![
        (
            Box::new(|r| r.executable = "sh"),
            "it runs `sh`, which is not declared",
        ),
        (
            Box::new(|r| r.reads.push(path("secrets/key.pem"))),
            "it reads `secrets/key.pem`",
        ),
        // A directory whose name only starts like a declared one.
        (
            Box::new(|r| r.reads.push(path("firmware-old/fan.ino"))),
            "it reads `firmware-old/fan.ino`",
        ),
        (
            Box::new(|r| r.writes.push(path("firmware/fan.ino"))),
            "it writes `firmware/fan.ino`",
        ),
        (
            Box::new(|r| r.network.push("downloads.example.com".to_owned())),
            "it connects to `downloads.example.com`",
        ),
        (
            Box::new(|r| r.hardware.push(Hardware::SerialPort)),
            "it uses SerialPort",
        ),
        (
            Box::new(|r| r.args.push(Arg::Path(path("firmware/other.ino")))),
            "argument 0 is the file `firmware/other.ino`, which the run neither reads nor writes",
        ),
        (
            Box::new(|r| r.args.push(Arg::Text("a\0b".to_owned()))),
            "argument 0 is longer than allowed or contains a NUL character",
        ),
        (
            Box::new(|r| r.args = vec![Arg::Text("x".to_owned()); 1025]),
            "more than 1024 arguments",
        ),
        // Artifacts are written files of declared output kinds.
        (
            Box::new(|r| r.artifacts = vec![(path("build/other"), kind("test.firmware"))]),
            "it keeps `build/other` as an artifact, but does not write it",
        ),
        (
            Box::new(|r| r.artifacts = vec![(path("build/out"), kind("test.sketch"))]),
            "it keeps `build/out` as a `test.sketch` artifact, which is not a declared output",
        ),
    ];
    for (change, expected) in cases {
        let mut run = ok();
        change(&mut run);
        let error = preparing(run).prepare(&id, None, &valid()).unwrap_err();
        assert!(
            matches!(&error, PrepareError::Undeclared { reason, .. } if reason.contains(expected)),
            "{error} does not mention {expected}"
        );
    }
}

#[test]
fn path_scopes_cover_only_their_files() {
    let dir = PathScope::Under(path("build"));
    assert!(dir.covers(&path("build")));
    assert!(dir.covers(&path("build/out/fan.bin")));
    assert!(!dir.covers(&path("build2/fan.bin")));
    assert!(!dir.covers(&path("firmware/build")));
    let file = PathScope::File(path("build/fan.bin"));
    assert!(file.covers(&path("build/fan.bin")));
    assert!(!file.covers(&path("build/fan.bin.map")));
    assert!(PathScope::Project.covers(&path("anything/at/all")));
}

#[test]
fn the_parameter_schema_describes_exactly_the_declared_parameters() {
    assert_eq!(
        json_schema(&compile_descriptor().params),
        json!({
            "type": "object",
            "properties": {
                "sketch": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 1024,
                    "description": "The sketch file",
                },
                "board": { "type": "string", "enum": ["esp32", "uno"], "description": "The board" },
                "jobs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 16,
                    "description": "Parallel jobs",
                },
                "verbose": { "type": "boolean", "description": "Show every command" },
                "defines": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1, "maxLength": 20 },
                    "maxItems": 3,
                    "description": "Preprocessor definitions",
                },
            },
            "required": ["sketch", "board"],
            "additionalProperties": false,
        })
    );
}

/// A plan in the form of the Project IR, with tasks for these actions; the
/// last task is skipped. Compile tasks have valid parameters.
fn plan(actions: &[&str]) -> Plan {
    let with_params: Vec<(&str, Value)> = actions
        .iter()
        .map(|action| {
            let params = if *action == "test.fake.compile" {
                valid()
            } else {
                json!(null)
            };
            (*action, params)
        })
        .collect();
    plan_with(&with_params)
}

/// A plan with tasks for these actions and parameters (`null` for none);
/// the last task is skipped.
fn plan_with(tasks: &[(&str, Value)]) -> Plan {
    let count = tasks.len();
    let tasks: Vec<Value> = tasks
        .iter()
        .enumerate()
        .map(|(i, (action, params))| {
            let disposition = if i + 1 == count {
                json!({ "state": "skipped", "by": "prv_01a21c90-0000-7000-8000-000000000003" })
            } else {
                json!({ "state": "active" })
            };
            let mut task = json!({
                "id": format!("tsk_01a21c90-0000-7000-8000-00000000006{i}"),
                "title": format!("Task {i}"),
                "action": action,
                "depends_on": [],
                "inputs": [],
                "expected_outputs": [],
                "addresses": [],
                "disposition": disposition,
            });
            if !params.is_null() {
                task["params"] = params.clone();
            }
            task
        })
        .collect();
    serde_json::from_value(json!({
        "id": "pln_01a21c90-0000-7000-8000-000000000051",
        "provenance": {
            "rev": 1,
            "created": "prv_01a21c90-0000-7000-8000-000000000002",
            "modified": "prv_01a21c90-0000-7000-8000-000000000002",
        },
        "goal": "Build the firmware",
        "status": { "state": "draft" },
        "tasks": tasks,
    }))
    .unwrap()
}

#[test]
fn plans_with_tasks_for_unregistered_tools_fail_validation() {
    let registry = registry();
    registry
        .check_plan(&plan(&["test.fake.compile", "test.fake.compile"]))
        .unwrap();
    let problems = registry
        .check_plan(&plan(&[
            "test.fake.compile",
            "test.fake.flash",
            "test.fake.upload",
            "test.fake.compile",
        ]))
        .unwrap_err();
    let found: Vec<(String, &str)> = problems
        .iter()
        .map(|p: &PlanProblem| (p.task.to_string(), p.action.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (
                "tsk_01a21c90-0000-7000-8000-000000000061".to_owned(),
                "test.fake.flash"
            ),
            (
                "tsk_01a21c90-0000-7000-8000-000000000062".to_owned(),
                "test.fake.upload"
            ),
        ]
    );
    assert_eq!(
        problems[0].to_string(),
        "the task tsk_01a21c90-0000-7000-8000-000000000061 needs the tool test.fake.flash, which \
         is not registered"
    );
    // A skipped task does not run, so its tool is not needed.
    registry
        .check_plan(&plan(&["test.fake.compile", "test.fake.flash"]))
        .unwrap();
}

#[test]
fn plans_with_task_parameters_the_tool_refuses_fail_validation() {
    let registry = registry();
    let problems = registry
        .check_plan(&plan_with(&[
            ("test.fake.compile", json!({ "sketch": "firmware/fan.ino" })),
            (
                "test.fake.compile",
                json!({ "sketch": "firmware/fan.c", "board": "esp32" }),
            ),
            ("test.fake.compile", valid()),
            // Skipped, so not checked.
            ("test.fake.compile", json!(null)),
        ]))
        .unwrap_err();
    let messages: Vec<String> = problems.iter().map(ToString::to_string).collect();
    assert_eq!(
        messages,
        [
            "the task tsk_01a21c90-0000-7000-8000-000000000060: the parameters of \
             test.fake.compile are invalid: /board: this parameter is required",
            "the task tsk_01a21c90-0000-7000-8000-000000000061: test.fake.compile refused the \
             parameters: the sketch must be a `.ino` file",
        ]
    );
    assert!(matches!(
        problems[0].error,
        PrepareError::InvalidParams { .. }
    ));
}

#[test]
fn problems_are_readable() {
    assert_eq!(
        ParamProblem::InvalidPath {
            reason: "absolute path"
        }
        .to_string(),
        "not a project path (absolute path)"
    );
    let error = registry()
        .prepare(
            &kind("test.fake.compile"),
            None,
            &json!({ "board": "uno", "x": 1 }),
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the parameters of test.fake.compile are invalid: /x: the tool has no such parameter; \
         /sketch: this parameter is required"
    );
}

/// An application action that writes a sketch with the AI model.
fn generate_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        id: kind("test.fake.generate"),
        version: 1,
        title: "Generate the firmware",
        summary: "Writes the sketch with the AI model.",
        performer: Performer::Application,
        params: vec![ParamSpec {
            name: "sketch",
            description: "Where to write the sketch",
            required: true,
            kind: ParamKind::Path,
        }],
        outputs: vec![],
        permissions: Permissions {
            write: vec![PathScope::Under(path("firmware"))],
            ai_model: true,
            ..Permissions::default()
        },
        impact: Impact::ProjectChange,
        time_limit: std::time::Duration::from_secs(60),
    }
}

fn generate_run(params: &text2create_tools::ValidParams) -> Result<AppRun, ToolError> {
    Ok(AppRun {
        reads: vec![],
        writes: vec![params.path("sketch").unwrap()],
        ai_model: true,
    })
}

#[test]
fn application_actions_prepare_steps_of_the_application() {
    let mut registry = registry();
    registry
        .register(FakeTool::application(generate_descriptor(), generate_run))
        .unwrap();
    let run = registry
        .prepare(
            &kind("test.fake.generate"),
            None,
            &json!({ "sketch": "firmware/fan.ino" }),
        )
        .unwrap();
    assert_eq!(
        run.run,
        Run::Application(AppRun {
            reads: vec![],
            writes: vec![path("firmware/fan.ino")],
            ai_model: true,
        })
    );
    // Writing outside the declaration is refused.
    let error = registry
        .prepare(
            &kind("test.fake.generate"),
            None,
            &json!({ "sketch": "build/fan.ino" }),
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "test.fake.generate prepared a run outside its declaration: it writes `build/fan.ino`, \
         which is not declared"
    );
    // A plan may mix program tools and application actions.
    registry
        .check_plan(&plan_with(&[
            (
                "test.fake.generate",
                json!({ "sketch": "firmware/fan.ino" }),
            ),
            ("test.fake.compile", valid()),
            ("test.fake.compile", json!(null)),
        ]))
        .unwrap();
}

#[test]
fn runs_must_match_who_performs_the_tool() {
    let undeclared = |descriptor: ToolDescriptor, tool: FakeTool| {
        let mut registry = Registry::new();
        registry.register(tool).unwrap();
        registry
            .prepare(
                &descriptor.id,
                None,
                &json!({ "sketch": "firmware/fan.ino" }),
            )
            .unwrap_err()
            .to_string()
    };
    // An application action that returns a program run.
    let descriptor = generate_descriptor();
    let message = undeclared(
        descriptor.clone(),
        FakeTool::new(descriptor, |_| Ok(Invocation::new("arduino-cli"))),
    );
    assert!(
        message.ends_with("it runs a program, but the application performs it"),
        "{message}"
    );
    // An application step that uses the AI model without declaring it.
    let mut descriptor = generate_descriptor();
    descriptor.permissions.ai_model = false;
    let message = undeclared(
        descriptor.clone(),
        FakeTool::application(descriptor, generate_run),
    );
    assert!(
        message.ends_with("it uses the AI model, which is not declared"),
        "{message}"
    );
    // A program tool that returns an application step.
    let mut descriptor = compile_descriptor();
    descriptor.params = generate_descriptor().params;
    let message = undeclared(
        descriptor.clone(),
        FakeTool::application(descriptor, |_| Ok(AppRun::default())),
    );
    assert!(
        message.ends_with("it is an application step, but a program performs it"),
        "{message}"
    );
}

#[test]
fn declarations_match_who_performs_the_tool() {
    let invalid = |change: fn(&mut ToolDescriptor)| {
        let mut descriptor = generate_descriptor();
        change(&mut descriptor);
        match Registry::new().register(FakeTool::application(descriptor, generate_run)) {
            Err(RegistrationError::Invalid { reason, .. }) => reason,
            other => panic!("expected an invalid declaration, got {other:?}"),
        }
    };
    assert_eq!(
        invalid(|d| d.permissions.executables = vec!["arduino-cli"]),
        "an application action runs no program and uses no network host or hardware"
    );
    assert_eq!(
        invalid(|d| d.permissions.network = vec!["example.com"]),
        "an application action runs no program and uses no network host or hardware"
    );
    assert_eq!(
        invalid(|d| d.performer = Performer::Program),
        "a program tool must declare its program"
    );
    assert_eq!(
        invalid(|d| {
            d.performer = Performer::Program;
            d.permissions.executables = vec!["arduino-cli"];
        }),
        "only an application action may use the AI model"
    );
}

#[test]
fn time_limits_must_be_between_one_second_and_one_hour() {
    for (limit, valid) in [
        (Duration::ZERO, false),
        (Duration::from_millis(999), false),
        (MIN_TIME_LIMIT, true),
        (MAX_TIME_LIMIT, true),
        (MAX_TIME_LIMIT + Duration::from_secs(1), false),
    ] {
        let mut descriptor = compile_descriptor();
        descriptor.time_limit = limit;
        let mut registry = Registry::new();
        let result = registry.register(FakeTool::new(descriptor, compile_run));
        assert_eq!(result.is_ok(), valid, "{limit:?}: {result:?}");
        if let Err(error) = result {
            assert!(error.to_string().contains("time limit"), "{error}");
        }
    }
}

#[test]
fn a_prepared_run_carries_its_tools_time_limit() {
    let mut descriptor = compile_descriptor();
    descriptor.time_limit = Duration::from_secs(90);
    let mut registry = Registry::new();
    registry
        .register(FakeTool::new(descriptor, compile_run))
        .unwrap();
    let prepared = registry
        .prepare(
            &kind("test.fake.compile"),
            None,
            &json!({"sketch": "firmware/fan.ino", "board": "uno"}),
        )
        .unwrap();
    assert_eq!(prepared.time_limit, Duration::from_secs(90));
}
