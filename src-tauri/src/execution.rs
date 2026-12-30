//! Executions of approved plans: the commands and progress events of the
//! orchestrator (#25, ADR-0035) and the approval contract of the execution
//! broker (#26, ADR-0034).
//!
//! The frontend starts an execution of an approved plan and calls
//! `run_execution`, which runs tasks one after another until the user is
//! needed: a run waits for approval, the execution is paused, blocked by
//! failed tasks, or finished. Each task that ends is reported on a channel.
//! A run that needs approval is returned with exactly what would run; the
//! user's decision is stored with `decide_run`, which prepares the run again
//! and refuses the decision if it is no longer the run the user saw. Only
//! the user's answer creates a decision; nothing from a model reaches it.
//!
//! Steps of the application (ADR-0032) are performed by
//! [`crate::app_steps`] between two locked steps, without the project lock,
//! because they wait for the AI model; the step's outcome is then recorded.
//!
//! **Limits.** The only program tool is OpenSCAD's renderer (#102), found
//! in [`default_search`]; configurable search directories are #33. Of the
//! steps of the application, only writing a 3D model is available (#102);
//! the others fail with [`STEP_NOT_AVAILABLE`] (#34). The project lock is
//! held while a program runs, so other project commands wait for it; a
//! running program or AI step can be stopped without it (#27).

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use text2create_broker::{
    Action, ApprovalDecision, Broker, Cancellation, ProgramOutput, Programs, RunRequest,
};
use text2create_ir::ids::{PlanId, TaskId, TaskRunId};
use text2create_ir::source::Clock;
use text2create_orchestrator::{CHANGED, Orchestrator, Step};
use text2create_store::{
    Execution, ExecutionId, ExecutionState, OpenProject, TaskRun, TaskState, Transition,
};
use text2create_tools::{Hardware, Impact, Registry};

use crate::projects::{ProjectService, ProjectState, lock};

/// The reason of a step of the application that this version cannot
/// perform yet.
pub const STEP_NOT_AVAILABLE: &str =
    "Text2Create cannot perform this step yet. It will be able to in a later version.";

/// The reason of a task the user cancelled.
pub const CANCELLED_TASK: &str = "You cancelled the task.";

// ------------------------------------------------------------------ views

/// An execution and the latest attempt of each of its tasks.
#[derive(Debug, Serialize)]
pub struct ExecutionView {
    pub id: i64,
    pub plan: String,
    /// `running`, `paused`, or `finished`.
    pub state: &'static str,
    pub started_at: String,
    pub updated_at: String,
    pub tasks: Vec<TaskRunView>,
}

#[derive(Debug, Serialize)]
pub struct TaskRunView {
    pub task: String,
    pub run: String,
    pub attempt: u32,
    #[serde(flatten)]
    pub state: TaskStateView,
    pub updated_at: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TaskStateView {
    Pending,
    WaitingForApproval {
        request: String,
    },
    Running {
        request: String,
    },
    Succeeded {
        request: String,
    },
    Failed {
        reason: String,
        request: Option<String>,
    },
    Cancelled {
        reason: String,
    },
    Skipped {
        reason: String,
    },
}

impl From<&TaskState> for TaskStateView {
    fn from(state: &TaskState) -> Self {
        let digest = |d: &text2create_ir::scalar::Digest| d.as_str().to_owned();
        match state {
            TaskState::Pending => Self::Pending,
            TaskState::WaitingForApproval { request } => Self::WaitingForApproval {
                request: digest(request),
            },
            TaskState::Running { request } => Self::Running {
                request: digest(request),
            },
            TaskState::Succeeded { request } => Self::Succeeded {
                request: digest(request),
            },
            TaskState::Failed { reason, request } => Self::Failed {
                reason: reason.clone(),
                request: request.as_ref().map(digest),
            },
            TaskState::Cancelled { reason } => Self::Cancelled {
                reason: reason.clone(),
            },
            TaskState::Skipped { reason } => Self::Skipped {
                reason: reason.clone(),
            },
        }
    }
}

fn task_run_view(run: &TaskRun) -> TaskRunView {
    TaskRunView {
        task: run.task.to_string(),
        run: run.id.to_string(),
        attempt: run.attempt,
        state: (&run.state).into(),
        updated_at: run.updated_at.as_str().to_owned(),
    }
}

fn execution_view(execution: &Execution) -> ExecutionView {
    ExecutionView {
        id: execution.id.0,
        plan: execution.plan.to_string(),
        state: match execution.state {
            ExecutionState::Running => "running",
            ExecutionState::Paused => "paused",
            ExecutionState::Finished => "finished",
        },
        started_at: execution.started_at.as_str().to_owned(),
        updated_at: execution.updated_at.as_str().to_owned(),
        tasks: execution.tasks.iter().map(task_run_view).collect(),
    }
}

/// Exactly what a run that needs approval would do, as the approval dialog
/// shows it (ADR-0034).
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ApprovalView {
    pub task: String,
    /// The digest that names the request; the decision must name it.
    pub request: String,
    pub tool: String,
    pub version: u32,
    /// `read_only`, `project_change`, or `consequential`.
    pub impact: &'static str,
    /// The program file and its digest, if a program runs.
    pub program: Option<String>,
    pub program_digest: Option<String>,
    pub args: Vec<String>,
    pub working_directory: Option<String>,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub network: Vec<String>,
    /// `serial_port` or `usb_device`.
    pub hardware: Vec<&'static str>,
    /// Whether project content is sent to the AI model in the AI settings.
    pub ai_model: bool,
    /// How long the program may run before it is stopped, in seconds.
    pub time_limit_seconds: u64,
}

fn approval_view(request: &RunRequest) -> ApprovalView {
    let paths = |paths: &[text2create_ir::scalar::ProjectPath]| {
        paths.iter().map(|p| p.as_str().to_owned()).collect()
    };
    let impact = match request.impact {
        Impact::ReadOnly => "read_only",
        Impact::ProjectChange => "project_change",
        Impact::Consequential => "consequential",
    };
    let mut view = ApprovalView {
        task: request.task.to_string(),
        request: request.digest().as_str().to_owned(),
        tool: request.tool.as_str().to_owned(),
        version: request.version,
        impact,
        program: None,
        program_digest: None,
        args: Vec::new(),
        working_directory: None,
        reads: Vec::new(),
        writes: Vec::new(),
        network: Vec::new(),
        hardware: Vec::new(),
        ai_model: false,
        time_limit_seconds: request.time_limit.as_secs(),
    };
    match &request.action {
        Action::Program(run) => {
            view.program = Some(run.program.to_string_lossy().into_owned());
            view.program_digest = Some(run.program_digest.as_str().to_owned());
            view.args = run.args.clone();
            view.working_directory = Some(run.working_directory.to_string_lossy().into_owned());
            view.reads = paths(&run.reads);
            view.writes = paths(&run.writes);
            view.network = run.network.clone();
            view.hardware = run
                .hardware
                .iter()
                .map(|h| match h {
                    Hardware::SerialPort => "serial_port",
                    Hardware::UsbDevice => "usb_device",
                })
                .collect();
        }
        Action::Application(run) => {
            view.reads = paths(&run.reads);
            view.writes = paths(&run.writes);
            view.ai_model = run.ai_model;
        }
    }
    view
}

/// Why `run_execution` stopped, with the execution as it is now.
#[derive(Debug, Serialize)]
pub struct RunView {
    #[serde(flatten)]
    pub outcome: RunOutcome,
    pub execution: ExecutionView,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RunOutcome {
    /// Runs wait for the user's decision, shown in `approvals`.
    NeedsApproval {
        approvals: Vec<ApprovalView>,
    },
    Paused,
    /// No task can run until these failed or cancelled tasks are retried,
    /// or the execution is cancelled.
    Blocked {
        tasks: Vec<String>,
    },
    Finished,
}

/// A task of the execution ended.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecutionEvent {
    TaskEnded {
        task: String,
        /// The task's state, as in [`TaskStateView`].
        state: String,
        reason: Option<String>,
        output: Option<OutputView>,
        /// The check of the 3D mesh the task rendered, if it rendered one.
        mesh: Option<MeshView>,
    },
}

/// The check of an STL mesh that a task rendered (#102): its size and
/// whether its surface is closed. It does not say whether the part meets
/// the requirements.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MeshView {
    /// The project file, such as `models/box.stl`.
    pub path: String,
    /// The size along X, Y, and Z, in millimetres, if it was measured.
    pub size_mm: Option<[f64; 3]>,
    pub triangles: usize,
    /// Edges that are not shared by exactly two triangles; zero when the
    /// mesh is closed.
    pub open_edges: usize,
    /// Why the mesh could not be checked.
    pub problem: Option<String>,
}

/// The check of the mesh that the succeeded task `task` rendered, if it is
/// a render of `cad3d.openscad.render` and the project records the mesh.
fn rendered_mesh(project: &OpenProject, task: TaskId) -> Option<MeshView> {
    let document = project.project().document();
    let task = document
        .plans
        .iter()
        .flat_map(|p| &p.tasks)
        .find(|t| t.id == task)?;
    if task.action.as_str() != "cad3d.openscad.render" {
        return None;
    }
    let params = task.params.to_value();
    let path = text2create_tools::builtin::mesh_path(params.get("model")?.as_str()?);
    let artifact = document
        .artifacts
        .iter()
        .find(|a| a.path.as_str() == path)?;
    let checked = project
        .read_artifact(artifact.id)
        .map_err(|e| e.to_string())
        .and_then(|file| {
            text2create_domains::cad3d::stl::check(&file.bytes).map_err(|e| e.to_string())
        });
    Some(match checked {
        Ok(check) => MeshView {
            path,
            size_mm: Some(check.size()),
            triangles: check.triangles,
            open_edges: check.open_edges,
            problem: None,
        },
        Err(problem) => MeshView {
            path,
            size_mm: None,
            triangles: 0,
            open_edges: 0,
            problem: Some(problem),
        },
    })
}

/// What a program wrote, decoded as UTF-8 with replacement characters.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct OutputView {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Whether output beyond the broker's limit was discarded.
    pub truncated: bool,
}

fn output_view(output: &ProgramOutput) -> OutputView {
    OutputView {
        exit_code: output.exit_code,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        truncated: output.stdout_truncated || output.stderr_truncated,
    }
}

fn ended(task: TaskId, state: &TaskState, output: Option<&ProgramOutput>) -> ExecutionEvent {
    let reason = match state {
        TaskState::Failed { reason, .. }
        | TaskState::Cancelled { reason }
        | TaskState::Skipped { reason } => Some(reason.clone()),
        _ => None,
    };
    ExecutionEvent::TaskEnded {
        task: task.to_string(),
        state: state.name().to_owned(),
        reason,
        output: output.map(output_view),
        mesh: None,
    }
}

/// The user's decision about a run, from the approval dialog.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunDecision {
    Approve,
    Reject,
}

// --------------------------------------------------------------- service

/// The tools and programs of executions: the built-in registry and the
/// program search directories ([`default_search`]; configurable ones are
/// #33). `stop` stops the program that is running (#27); it is shared
/// without the project lock, which a running program's step holds.
pub struct Tools {
    pub registry: Registry,
    pub search: Vec<std::path::PathBuf>,
    pub stop: Cancellation,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            registry: text2create_tools::builtin::registry(),
            search: default_search(std::env::var_os("HOME").map(std::path::PathBuf::from)),
            stop: Cancellation::new(),
        }
    }
}

/// The directories where programs are found until they can be configured
/// (#33): where OpenSCAD's macOS application keeps its program, in
/// `/Applications` and in the user's `~/Applications` (#102). The program is
/// `OpenSCAD` there; the volumes of macOS ignore case by default, so the
/// declared name `openscad` finds it.
pub fn default_search(home: Option<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    const OPENSCAD: &str = "OpenSCAD.app/Contents/MacOS";
    let mut search = vec![std::path::Path::new("/Applications").join(OPENSCAD)];
    if let Some(home) = home.filter(|h| h.is_absolute()) {
        search.push(home.join("Applications").join(OPENSCAD));
    }
    search
}

impl Tools {
    fn broker(&self, project: &OpenProject) -> Result<Broker<'_>, String> {
        let programs = Programs::new(self.search.clone()).map_err(|e| e.to_string())?;
        Ok(Broker::new(&self.registry, programs, project.directory())
            .with_cancellation(self.stop.clone()))
    }
}

fn parse<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("The {what} is not valid."))
}

/// What one locked step did, for the run loop.
enum Next {
    /// A task ended; continue.
    Ended(ExecutionEvent),
    /// A step of the application is running; perform it without the lock.
    Application(AppStep),
    /// Stop and return to the user.
    Stop(RunOutcome, ExecutionId),
}

/// A step of the application that the orchestrator handed over: the task
/// run is recorded as running `request`, and its outcome must be recorded
/// with the step.
#[derive(Debug, Clone)]
pub struct AppStep {
    pub execution: ExecutionId,
    pub task: TaskId,
    pub run: TaskRunId,
    pub request: RunRequest,
}

impl ProjectService {
    /// The open project `id` with the clock and the ID generator.
    fn parts(
        &mut self,
        id: &str,
    ) -> Result<
        (
            &mut OpenProject,
            &mut text2create_ir::source::SystemClock,
            &mut text2create_ir::source::UuidV7Generator,
        ),
        String,
    > {
        self.open_project(id)?;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        Ok((project, &mut self.clock, &mut self.ids))
    }

    /// The unfinished execution of the open project `id`.
    fn unfinished(&self, id: &str) -> Result<ExecutionId, String> {
        self.open_project(id)?
            .current_execution()
            .map_err(|e| e.to_string())?
            .map(|e| e.id)
            .ok_or_else(|| "No execution is in progress.".to_owned())
    }

    fn execution_view_of(&self, id: &str, execution: ExecutionId) -> Result<ExecutionView, String> {
        let execution = self
            .open_project(id)?
            .execution(execution)
            .map_err(|e| e.to_string())?;
        Ok(execution_view(&execution))
    }

    /// Starts an execution of the approved plan `plan` of the open project
    /// `id`.
    pub fn start_execution(&mut self, id: &str, plan: &str) -> Result<ExecutionView, String> {
        self.check_changeable(id)?;
        let plan: PlanId = parse(plan, "plan")?;
        let (project, clock, ids) = self.parts(id)?;
        let now = clock.now();
        let execution = project
            .start_execution(plan, &now, ids)
            .map_err(|e| e.to_string())?;
        Ok(execution_view(&execution))
    }

    /// The unfinished execution of the open project `id`, if there is one.
    pub fn current_execution(&self, id: &str) -> Result<Option<ExecutionView>, String> {
        Ok(self
            .open_project(id)?
            .current_execution()
            .map_err(|e| e.to_string())?
            .as_ref()
            .map(execution_view))
    }

    /// Does one step of the unfinished execution of the open project `id`.
    fn execution_step(&mut self, id: &str, tools: &Tools) -> Result<Next, String> {
        self.check_changeable(id)?;
        let execution = self.unfinished(id)?;
        let (project, clock, ids) = self.parts(id)?;
        let broker = tools.broker(project)?;
        let orchestrator = Orchestrator::new(&broker);
        let step = orchestrator
            .step(project, execution, clock, ids)
            .map_err(|e| e.to_string())?;
        let stop = |outcome| Next::Stop(outcome, execution);
        Ok(match step {
            Step::Ran {
                task,
                state,
                output,
            } => {
                let mut event = ended(task, &state, output.as_ref());
                if matches!(state, TaskState::Succeeded { .. }) {
                    let ExecutionEvent::TaskEnded { mesh, .. } = &mut event;
                    *mesh = rendered_mesh(project, task);
                }
                Next::Ended(event)
            }
            Step::ApplicationStep { task, request } => {
                let run = project
                    .execution(execution)
                    .map_err(|e| e.to_string())?
                    .task(task)
                    .map(|t| t.id)
                    .ok_or("The task of the step is no longer in the execution.")?;
                Next::Application(AppStep {
                    execution,
                    task,
                    run,
                    request,
                })
            }
            Step::NeedsApproval { request, .. } => stop(RunOutcome::NeedsApproval {
                approvals: vec![approval_view(&request)],
            }),
            Step::Waiting { tasks } => {
                // The requests are shown again, for example after a restart.
                // One that changed since it waited stops its task.
                let plan = project
                    .execution(execution)
                    .map_err(|e| e.to_string())?
                    .plan;
                let plan = project
                    .project()
                    .document()
                    .plans
                    .iter()
                    .find(|p| p.id == plan)
                    .cloned()
                    .ok_or("The plan of the execution is no longer in the project.")?;
                let mut approvals = Vec::new();
                for task in tasks {
                    let waiting = project
                        .execution(execution)
                        .map_err(|e| e.to_string())?
                        .task(task)
                        .map(|t| t.state.clone());
                    let Some(TaskState::WaitingForApproval { request: digest }) = waiting else {
                        continue;
                    };
                    let prepared = {
                        let mut audit = text2create_broker::ProjectAudit {
                            project,
                            clock: &mut *clock,
                        };
                        broker.prepare(&plan, task, &mut audit)
                    };
                    match prepared {
                        Ok(request) if request.digest() == digest => {
                            approvals.push(approval_view(&request));
                        }
                        result => {
                            let reason = match result {
                                Err(error) => error.to_string(),
                                Ok(_) => CHANGED.to_owned(),
                            };
                            let now = clock.now();
                            let run = project
                                .transition_task(execution, task, Transition::Fail { reason }, &now)
                                .map_err(|e| e.to_string())?;
                            return Ok(Next::Ended(ended(task, &run.state, None)));
                        }
                    }
                }
                stop(RunOutcome::NeedsApproval { approvals })
            }
            Step::Busy { task } => {
                return Err(format!(
                    "The task {task} is still running. Wait until it ends."
                ));
            }
            Step::Paused => stop(RunOutcome::Paused),
            Step::Blocked { tasks } => stop(RunOutcome::Blocked {
                tasks: tasks.iter().map(ToString::to_string).collect(),
            }),
            Step::Finished => stop(RunOutcome::Finished),
        })
    }

    /// Records the outcome of the step of the application `step`: success,
    /// or a failure with the reason for the user.
    fn finish_step(
        &mut self,
        id: &str,
        tools: &Tools,
        step: &AppStep,
        outcome: Result<(), String>,
    ) -> Result<ExecutionEvent, String> {
        let (project, clock, _) = self.parts(id)?;
        let broker = tools.broker(project)?;
        let run = Orchestrator::new(&broker)
            .finish_application_step(project, step.execution, step.task, outcome, clock)
            .map_err(|e| e.to_string())?;
        Ok(ended(step.task, &run.state, None))
    }

    /// Stores the user's decision about the run of the waiting task `task`
    /// whose request is `request` (the digest the approval dialog showed).
    /// The run is prepared again, and the decision is refused if it is no
    /// longer the run the user saw.
    pub fn decide_run(
        &mut self,
        id: &str,
        task: &str,
        request: &str,
        decision: RunDecision,
        tools: &Tools,
    ) -> Result<ExecutionView, String> {
        self.check_changeable(id)?;
        let task: TaskId = parse(task, "task")?;
        let execution = self.unfinished(id)?;
        let (project, clock, _) = self.parts(id)?;
        let current = project.execution(execution).map_err(|e| e.to_string())?;
        let waiting = current.task(task).map(|t| &t.state);
        if !matches!(waiting, Some(TaskState::WaitingForApproval { request: d }) if d.as_str() == request)
        {
            return Err(
                "This run is not waiting for your decision. Review the execution again.".to_owned(),
            );
        }
        let plan = project
            .project()
            .document()
            .plans
            .iter()
            .find(|p| p.id == current.plan)
            .cloned()
            .ok_or("The plan of the execution is no longer in the project.")?;
        let broker = tools.broker(project)?;
        let prepared = {
            let mut audit = text2create_broker::ProjectAudit {
                project,
                clock: &mut *clock,
            };
            broker.prepare(&plan, task, &mut audit)
        };
        let prepared = prepared.map_err(|e| e.to_string())?;
        if prepared.digest().as_str() != request {
            return Err("The run changed after it was shown. Review it again.".to_owned());
        }
        let decision = match decision {
            RunDecision::Approve => ApprovalDecision::Approved,
            RunDecision::Reject => ApprovalDecision::Rejected,
        };
        let record = prepared.approval_record(decision, clock.now());
        project
            .record_approval(&record)
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }

    pub fn pause_execution(&mut self, id: &str) -> Result<ExecutionView, String> {
        let execution = self.unfinished(id)?;
        let (project, clock, _) = self.parts(id)?;
        project
            .pause_execution(execution, &clock.now())
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }

    pub fn resume_execution(&mut self, id: &str) -> Result<ExecutionView, String> {
        let execution = self.unfinished(id)?;
        let (project, clock, _) = self.parts(id)?;
        project
            .resume_execution(execution, &clock.now())
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }

    /// Cancels every task that has not started and finishes the execution.
    pub fn cancel_execution(&mut self, id: &str, tools: &Tools) -> Result<ExecutionView, String> {
        let execution = self.unfinished(id)?;
        let (project, clock, _) = self.parts(id)?;
        let broker = tools.broker(project)?;
        Orchestrator::new(&broker)
            .cancel_execution(project, execution, clock)
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }

    /// Cancels the task `task` if it has not started.
    pub fn cancel_task(
        &mut self,
        id: &str,
        task: &str,
        tools: &Tools,
    ) -> Result<ExecutionView, String> {
        let task: TaskId = parse(task, "task")?;
        let execution = self.unfinished(id)?;
        let (project, clock, _) = self.parts(id)?;
        let broker = tools.broker(project)?;
        Orchestrator::new(&broker)
            .cancel_task(project, execution, task, CANCELLED_TASK, clock)
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }

    /// Makes a new attempt of the failed or cancelled task `task`.
    pub fn retry_task(
        &mut self,
        id: &str,
        task: &str,
        tools: &Tools,
    ) -> Result<ExecutionView, String> {
        let task: TaskId = parse(task, "task")?;
        let execution = self.unfinished(id)?;
        let (project, clock, ids) = self.parts(id)?;
        let broker = tools.broker(project)?;
        Orchestrator::new(&broker)
            .retry_task(project, execution, task, clock, ids)
            .map_err(|e| e.to_string())?;
        self.execution_view_of(id, execution)
    }
}

/// Runs the unfinished execution of the open project `id` until the user is
/// needed, reporting every task that ends to `events`. The project lock is
/// taken for one step at a time, so a pause between steps takes effect.
/// `perform` performs a step of the application without the lock and
/// returns its outcome, which is then recorded.
pub fn run_execution_for(
    projects: &ProjectState,
    tools: &Tools,
    id: &str,
    perform: &mut dyn FnMut(&AppStep) -> Result<(), String>,
    mut events: impl FnMut(ExecutionEvent) -> bool,
) -> Result<RunView, String> {
    loop {
        // A stop applies to the program that is running; one asked for
        // between programs does not stop the next.
        tools.stop.reset();
        let next = lock(projects)?.execution_step(id, tools)?;
        match next {
            Next::Ended(event) => {
                // A closed channel does not stop the execution.
                let _ = events(event);
            }
            Next::Application(step) => {
                let outcome = perform(&step);
                let event = lock(projects)?.finish_step(id, tools, &step, outcome)?;
                let _ = events(event);
            }
            Next::Stop(outcome, execution) => {
                let execution = lock(projects)?.execution_view_of(id, execution)?;
                return Ok(RunView { outcome, execution });
            }
        }
    }
}

// --------------------------------------------------------------- commands

/// Whether `run_execution` is running, so that it runs once at a time.
#[derive(Default)]
pub struct ExecutionRunner(AtomicBool);

/// The tools of executions, managed by the application.
pub type ToolsState = Tools;

#[tauri::command]
pub fn start_execution(
    state: tauri::State<'_, ProjectState>,
    project: String,
    plan: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.start_execution(&project, &plan)
}

#[tauri::command]
pub fn current_execution(
    state: tauri::State<'_, ProjectState>,
    project: String,
) -> Result<Option<ExecutionView>, String> {
    lock(&state)?.current_execution(&project)
}

/// Runs the execution of the open project `project` until the user is
/// needed. Every task that ends is sent on `events`.
#[tauri::command]
pub async fn run_execution(
    app: tauri::AppHandle,
    project: String,
    events: Channel<ExecutionEvent>,
) -> Result<RunView, String> {
    use tauri::Manager;
    tauri::async_runtime::spawn_blocking(move || {
        let runner = app.state::<ExecutionRunner>();
        if runner.0.swap(true, Ordering::SeqCst) {
            return Err("The execution is already running.".to_owned());
        }
        let projects = app.state::<ProjectState>();
        let settings = app.state::<crate::ai_settings::AiSettingsState>();
        let running = app.state::<crate::ai_requests::RunningRequests>();
        let result = run_execution_for(
            &projects,
            &app.state::<ToolsState>(),
            &project,
            &mut |step| {
                crate::app_steps::perform(
                    &settings,
                    &running,
                    &projects,
                    &project,
                    step,
                    text2create_ai::Limits::default(),
                )
            },
            |event| events.send(event).is_ok(),
        );
        runner.0.store(false, Ordering::SeqCst);
        result
    })
    .await
    .map_err(|_| "The execution stopped unexpectedly.".to_owned())?
}

/// Stops the program or the AI request of a step of the application that
/// is running, if any: a program and every process it started are stopped,
/// and its task fails (#27). The project lock is not taken, because the
/// running program's step holds it.
#[tauri::command]
pub fn stop_running_task(
    tools: tauri::State<'_, ToolsState>,
    running: tauri::State<'_, crate::ai_requests::RunningRequests>,
) {
    tools.stop.cancel();
    running.cancel(crate::app_steps::REQUEST_ID);
}

/// Stores the user's decision about a run that waits for approval.
/// `request` is the digest the approval dialog showed; `decision` is
/// `approve` or `reject`.
#[tauri::command]
pub fn decide_run(
    state: tauri::State<'_, ProjectState>,
    tools: tauri::State<'_, ToolsState>,
    project: String,
    task: String,
    request: String,
    decision: RunDecision,
) -> Result<ExecutionView, String> {
    lock(&state)?.decide_run(&project, &task, &request, decision, &tools)
}

#[tauri::command]
pub fn pause_execution(
    state: tauri::State<'_, ProjectState>,
    project: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.pause_execution(&project)
}

#[tauri::command]
pub fn resume_execution(
    state: tauri::State<'_, ProjectState>,
    project: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.resume_execution(&project)
}

#[tauri::command]
pub fn cancel_execution(
    state: tauri::State<'_, ProjectState>,
    tools: tauri::State<'_, ToolsState>,
    project: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.cancel_execution(&project, &tools)
}

#[tauri::command]
pub fn cancel_task(
    state: tauri::State<'_, ProjectState>,
    tools: tauri::State<'_, ToolsState>,
    project: String,
    task: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.cancel_task(&project, &task, &tools)
}

#[tauri::command]
pub fn retry_task(
    state: tauri::State<'_, ProjectState>,
    tools: tauri::State<'_, ToolsState>,
    project: String,
    task: String,
) -> Result<ExecutionView, String> {
    lock(&state)?.retry_task(&project, &task, &tools)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use text2create_ir::scalar::{Kind, ProjectPath};
    use text2create_tools::fake::FakeTool;
    use text2create_tools::{
        Arg, Invocation, ParamKind, ParamSpec, PathScope, Performer, Permissions, ToolDescriptor,
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "text2create-app-execution-{}-{name}",
                std::process::id()
            ));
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

    fn path(s: &str) -> ProjectPath {
        ProjectPath::try_from(s.to_owned()).unwrap()
    }

    #[test]
    fn programs_are_found_where_openscad_is_installed() {
        assert_eq!(
            default_search(Some(PathBuf::from("/Users/someone"))),
            [
                PathBuf::from("/Applications/OpenSCAD.app/Contents/MacOS"),
                PathBuf::from("/Users/someone/Applications/OpenSCAD.app/Contents/MacOS"),
            ]
        );
        // A home that is not an absolute path is not searched.
        assert_eq!(
            default_search(Some(PathBuf::from("relative"))),
            [PathBuf::from("/Applications/OpenSCAD.app/Contents/MacOS")]
        );
        assert_eq!(default_search(None).len(), 1);
    }

    /// Tools with a fake `embedded.compile_firmware` that runs `t2c-build`,
    /// a script that prints its last argument.
    fn tools(dir: &TempDir, impact: Impact) -> Tools {
        let bin = dir.0.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("t2c-build");
        fs::write(
            &program,
            "#!/bin/sh\nfor a in \"$@\"; do last=$a; done\necho \"built $last\"\n",
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let descriptor = ToolDescriptor {
            id: Kind::try_from("embedded.compile_firmware".to_owned()).unwrap(),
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
                executables: vec!["t2c-build"],
                network: if impact == Impact::Consequential {
                    vec!["downloads.example.com"]
                } else {
                    Vec::new()
                },
                ..Permissions::default()
            },
            impact,
            time_limit: std::time::Duration::from_secs(60),
        };
        let mut registry = Registry::new();
        registry
            .register(FakeTool::new(descriptor, move |params| {
                let sketch = params.path("sketch").unwrap();
                let mut run = Invocation::new("t2c-build");
                run.args = vec![Arg::Text("compile".to_owned()), Arg::Path(sketch.clone())];
                run.reads = vec![sketch];
                if impact == Impact::Consequential {
                    run.network = vec!["downloads.example.com".to_owned()];
                }
                Ok(run)
            }))
            .unwrap();
        Tools {
            registry,
            search: vec![bin],
            stop: Cancellation::new(),
        }
    }

    /// A service with an open project whose plan with one task of `action`
    /// is approved. Returns the project and the plan.
    fn service(dir: &TempDir, action: &str) -> (ProjectState, String, String) {
        let mut service = ProjectService::new(dir.0.join("projects"));
        let id = service.create("Fan", None).unwrap().id;
        let view = service
            .apply_user_changes(
                &serde_json::json!({"inputs": [], "operations": [
                    {"op": "declare_domain", "domain": "embedded"},
                    {"op": "add_plan", "goal": "Build the firmware.", "tasks": [{
                        "title": "Build", "action": action,
                        "params": {"sketch": "firmware/fan/fan.ino"}, "depends_on": [],
                        "inputs": [], "expected_outputs": [], "addresses": []
                    }]}
                ]})
                .to_string(),
            )
            .unwrap();
        let plan = view.document.plans[0].id.to_string();
        service
            .apply_user_changes(
                &serde_json::json!({"inputs": [], "operations": [
                    {"op": "decide_plan", "plan": {"id": plan}, "decision": "approve"}
                ]})
                .to_string(),
            )
            .unwrap();
        (Mutex::new(service), id, plan)
    }

    fn run(state: &ProjectState, tools: &Tools, id: &str) -> (RunView, Vec<ExecutionEvent>) {
        let mut events = Vec::new();
        let view = run_execution_for(
            state,
            tools,
            id,
            &mut |_| Err(STEP_NOT_AVAILABLE.to_owned()),
            |event| {
                events.push(event);
                true
            },
        )
        .unwrap();
        (view, events)
    }

    #[test]
    fn an_execution_runs_its_tasks_and_reports_each_one() {
        let dir = TempDir::new("runs");
        let tools = tools(&dir, Impact::ProjectChange);
        let (state, id, plan) = service(&dir, "embedded.compile_firmware");
        let started = lock(&state).unwrap().start_execution(&id, &plan).unwrap();
        assert_eq!(started.state, "running");
        assert_eq!(started.tasks[0].state, TaskStateView::Pending);

        let (view, events) = run(&state, &tools, &id);
        assert_eq!(view.outcome, RunOutcome::Finished, "{events:?}");
        assert_eq!(view.execution.state, "finished");
        assert!(matches!(
            view.execution.tasks[0].state,
            TaskStateView::Succeeded { .. }
        ));
        let [
            ExecutionEvent::TaskEnded {
                state: ended,
                output,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("one event: {events:?}");
        };
        assert_eq!(ended, "succeeded");
        let output = output.as_ref().unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert!(
            output.stdout.ends_with("firmware/fan/fan.ino\n"),
            "{}",
            output.stdout
        );
        assert_eq!(
            lock(&state)
                .unwrap()
                .current_execution(&id)
                .unwrap()
                .map(|e| e.id),
            None
        );
        // The serialized outcome is tagged.
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["outcome"], "finished");
        assert_eq!(json["execution"]["tasks"][0]["state"], "succeeded");
    }

    #[test]
    fn a_consequential_run_waits_for_the_users_decision_on_what_was_shown() {
        let dir = TempDir::new("approval");
        let tools = tools(&dir, Impact::Consequential);
        let (state, id, plan) = service(&dir, "embedded.compile_firmware");
        lock(&state).unwrap().start_execution(&id, &plan).unwrap();

        let (view, events) = run(&state, &tools, &id);
        assert!(events.is_empty());
        let RunOutcome::NeedsApproval { approvals } = view.outcome else {
            panic!("an approval: {:?}", view.outcome);
        };
        let [approval] = approvals.as_slice() else {
            panic!("one approval");
        };
        assert_eq!(approval.impact, "consequential");
        assert_eq!(approval.network, ["downloads.example.com"]);
        assert!(
            approval
                .program
                .as_deref()
                .unwrap()
                .ends_with("/bin/t2c-build")
        );
        assert_eq!(approval.args[0], "compile");
        assert!(approval.args[1].ends_with("/files/firmware/fan/fan.ino"));
        let task = approval.task.clone();
        let request = approval.request.clone();

        // A decision about another request is refused.
        let other = format!("sha256:{}", "0".repeat(64));
        let error = lock(&state)
            .unwrap()
            .decide_run(&id, &task, &other, RunDecision::Approve, &tools)
            .unwrap_err();
        assert!(error.contains("not waiting"), "{error}");

        // After a restart, the same request is shown again.
        let service = state.into_inner().unwrap();
        drop(service);
        let mut service = ProjectService::new(dir.0.join("projects"));
        service.open(&id).unwrap();
        let state = Mutex::new(service);
        let (view, _) = run(&state, &tools, &id);
        assert!(matches!(
            &view.outcome,
            RunOutcome::NeedsApproval { approvals } if approvals[0].request == request
        ));

        lock(&state)
            .unwrap()
            .decide_run(&id, &task, &request, RunDecision::Approve, &tools)
            .unwrap();
        let (view, events) = run(&state, &tools, &id);
        assert_eq!(view.outcome, RunOutcome::Finished);
        assert!(matches!(
            events.as_slice(),
            [ExecutionEvent::TaskEnded { state, .. }] if state == "succeeded"
        ));
    }

    #[test]
    fn a_rejected_run_cancels_its_task() {
        let dir = TempDir::new("rejected");
        let tools = tools(&dir, Impact::Consequential);
        let (state, id, plan) = service(&dir, "embedded.compile_firmware");
        lock(&state).unwrap().start_execution(&id, &plan).unwrap();
        let (view, _) = run(&state, &tools, &id);
        let RunOutcome::NeedsApproval { approvals } = view.outcome else {
            panic!("an approval");
        };
        lock(&state)
            .unwrap()
            .decide_run(
                &id,
                &approvals[0].task,
                &approvals[0].request,
                RunDecision::Reject,
                &tools,
            )
            .unwrap();
        let (view, events) = run(&state, &tools, &id);
        assert_eq!(
            view.outcome,
            RunOutcome::Blocked {
                tasks: vec![approvals[0].task.clone()]
            }
        );
        assert!(matches!(
            events.as_slice(),
            [ExecutionEvent::TaskEnded { state, reason: Some(reason), .. }]
                if state == "cancelled" && reason == text2create_orchestrator::REJECTED
        ));
    }

    #[test]
    fn a_step_of_the_application_fails_until_it_is_available_and_can_be_retried() {
        let dir = TempDir::new("application");
        let tools = Tools::default();
        let (state, id, plan) = service(&dir, "embedded.generate_firmware");
        lock(&state).unwrap().start_execution(&id, &plan).unwrap();
        let (view, events) = run(&state, &tools, &id);
        let RunOutcome::Blocked { tasks } = &view.outcome else {
            panic!("blocked: {:?}", view.outcome);
        };
        assert!(matches!(
            events.as_slice(),
            [ExecutionEvent::TaskEnded { state, reason: Some(reason), .. }]
                if state == "failed" && reason == STEP_NOT_AVAILABLE
        ));

        let retried = lock(&state)
            .unwrap()
            .retry_task(&id, &tasks[0], &tools)
            .unwrap();
        assert_eq!(retried.tasks[0].attempt, 2);
        assert_eq!(retried.tasks[0].state, TaskStateView::Pending);
        let cancelled = lock(&state)
            .unwrap()
            .cancel_task(&id, &tasks[0], &tools)
            .unwrap();
        assert!(matches!(
            &cancelled.tasks[0].state,
            TaskStateView::Cancelled { reason } if reason == CANCELLED_TASK
        ));
        let finished = lock(&state).unwrap().cancel_execution(&id, &tools).unwrap();
        assert_eq!(finished.state, "finished");
        assert!(
            lock(&state)
                .unwrap()
                .current_execution(&id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_paused_execution_runs_nothing_until_it_is_resumed() {
        let dir = TempDir::new("pause");
        let tools = tools(&dir, Impact::ProjectChange);
        let (state, id, plan) = service(&dir, "embedded.compile_firmware");
        lock(&state).unwrap().start_execution(&id, &plan).unwrap();
        let paused = lock(&state).unwrap().pause_execution(&id).unwrap();
        assert_eq!(paused.state, "paused");
        let (view, events) = run(&state, &tools, &id);
        assert_eq!(view.outcome, RunOutcome::Paused);
        assert!(events.is_empty());
        lock(&state).unwrap().resume_execution(&id).unwrap();
        let (view, _) = run(&state, &tools, &id);
        assert_eq!(view.outcome, RunOutcome::Finished);
    }

    #[test]
    fn executions_need_the_open_project_and_an_approved_plan() {
        let dir = TempDir::new("refused");
        let (state, id, _) = service(&dir, "embedded.compile_firmware");
        let mut service = lock(&state).unwrap();
        assert!(service.start_execution("prj_x", "pln_x").is_err());
        assert_eq!(
            service.start_execution(&id, "pln_x").unwrap_err(),
            "The plan is not valid."
        );
        assert_eq!(
            service.pause_execution(&id).unwrap_err(),
            "No execution is in progress."
        );
    }

    #[test]
    fn a_running_program_is_stopped_without_waiting_for_the_project_lock() {
        let dir = TempDir::new("stop");
        let tools = tools(&dir, Impact::ProjectChange);
        // The program writes a file once it has started and never ends.
        fs::write(
            dir.0.join("bin/t2c-build"),
            "#!/bin/sh\necho started > started\nwhile true; do /bin/sleep 1; done\n",
        )
        .unwrap();
        let (state, id, plan) = service(&dir, "embedded.compile_firmware");
        lock(&state).unwrap().start_execution(&id, &plan).unwrap();
        let files = dir
            .0
            .join("projects")
            .join(&id)
            .join(text2create_store::FILES_DIRECTORY);
        let (view, events) = std::thread::scope(|scope| {
            let runner = scope.spawn(|| run(&state, &tools, &id));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !files.join("started").exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // What `stop_running_task` does; the runner holds the lock.
            assert!(state.try_lock().is_err());
            tools.stop.cancel();
            runner.join().unwrap()
        });
        assert!(
            matches!(&view.outcome, RunOutcome::Blocked { tasks } if tasks.len() == 1),
            "{:?}",
            view.outcome
        );
        assert!(
            matches!(&view.execution.tasks[0].state, TaskStateView::Failed { reason, .. } if reason == text2create_orchestrator::STOPPED),
            "{:?}",
            view.execution.tasks[0].state
        );
        assert!(matches!(
            events.as_slice(),
            [ExecutionEvent::TaskEnded { state, .. }] if state == "failed"
        ));
        // The next run is not stopped by the earlier stop.
        fs::write(dir.0.join("bin/t2c-build"), "#!/bin/sh\necho built\n").unwrap();
        lock(&state)
            .unwrap()
            .retry_task(&id, &view.execution.tasks[0].task, &tools)
            .unwrap();
        let (view, _) = run(&state, &tools, &id);
        assert_eq!(view.outcome, RunOutcome::Finished);
    }
}
