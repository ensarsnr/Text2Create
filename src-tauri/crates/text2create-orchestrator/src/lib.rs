//! The single orchestrator of Text2Create (#25, ADR-0010, ADR-0035).
//!
//! The orchestrator drives an [`Execution`] of an approved plan, one task at
//! a time. Each call of [`Orchestrator::step`] looks at the stored task runs
//! and does at most one thing:
//!
//! - It picks the first task, in the plan's order, whose dependencies have
//!   all succeeded (or that the plan skips) and that is pending, or waiting
//!   for an approval the user has decided.
//! - It prepares the task's run through the [`Broker`]. A refusal fails the
//!   task.
//! - A run that needs the user's approval is recorded as waiting, and the
//!   step returns [`Step::NeedsApproval`] with the exact request to show. Once
//!   the user's decision is stored (`OpenProject::record_approval`), the next
//!   step takes it: a rejection cancels the task; an approval runs the
//!   request, but only if preparing the task again gives the same request.
//! - A step of the application (ADR-0032) is recorded as running and
//!   returned as [`Step::ApplicationStep`]; the application performs it and
//!   reports the outcome with [`Orchestrator::finish_application_step`]. A
//!   consequential one waits for the user's approval first, like any other
//!   run.
//! - Any other run is recorded as running before the broker starts the
//!   program, and as succeeded or failed after it ended. When it succeeded,
//!   the files it declares as artifacts are recorded with the tool and the
//!   task run as their source; a file that is missing or cannot be
//!   recorded fails the task.
//!
//! The orchestrator never runs a tool itself: every program runs through the
//! broker, which checks the plan, the declaration, the program, the files,
//! and the approval again, and records every decision in the audit log. Every
//! state change is stored before the next one, so an execution can be
//! continued after a restart from the stored task runs; a task that was
//! running when the application stopped is failed by
//! `OpenProject::recover_interrupted_runs` and can be retried.
//!
//! Execution is sequential: no task starts while another task of the
//! execution is running. Time limits and cancelling a running program are
//! #27.
//!
//! This crate has no Tauri dependency.

#![forbid(unsafe_code)]

use text2create_broker::{
    Action, Approval, ApprovalDecision, ApprovalNeed, Broker, BrokerError, ProgramOutput,
    ProjectAudit, RunRequest, Stopped,
};
use text2create_ir::ids::{RecordRef, TaskId, TaskRunId};
use text2create_ir::model::{InputRef, Plan};
use text2create_ir::scalar::Text;
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_store::{
    ArtifactError, Execution, ExecutionId, ExecutionState, OpenProject, StoreError, TaskRun,
    TaskState, Transition,
};

/// The reason of a task whose approval the user rejected.
pub const REJECTED: &str = "You rejected the run.";

/// The reason of tasks cancelled with the whole execution.
pub const CANCELLED: &str = "You cancelled the execution.";

/// The reason of a task whose run changed after the user approved it.
/// Why a task failed whose program the user stopped (#27).
pub const STOPPED: &str = "You stopped the program.";

pub const CHANGED: &str = "The run changed after you approved it, so it did not start. Retry the task to review it again.";

/// What one step of an execution did, or why it did nothing.
#[derive(Debug)]
pub enum Step {
    /// A task's run ended, or the task was refused or cancelled, in `state`.
    /// `output` is the program's output if a program ran.
    Ran {
        task: TaskId,
        state: TaskState,
        output: Option<ProgramOutput>,
    },
    /// The task's run needs the user's approval of `request`. The task waits
    /// until the decision is stored.
    NeedsApproval { task: TaskId, request: RunRequest },
    /// The task is a step of the application, which must perform `request`
    /// and report it with [`Orchestrator::finish_application_step`].
    ApplicationStep { task: TaskId, request: RunRequest },
    /// A task is running, so no other task starts.
    Busy { task: TaskId },
    /// Tasks wait for the user's approval and no other task is ready.
    Waiting { tasks: Vec<TaskId> },
    /// The execution is paused.
    Paused,
    /// No task can run: these tasks failed or were cancelled, and the other
    /// unfinished tasks depend on them. Retry them, or cancel the execution.
    Blocked { tasks: Vec<TaskId> },
    /// Every task succeeded or was skipped; the execution has finished.
    Finished,
}

/// Why a step did not complete. Every state change made before the error
/// is stored.
#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the plan of the execution is no longer in the project")]
    PlanMissing,
    #[error("the run could not be recorded: {0}")]
    Audit(#[source] StoreError),
    #[error("the task {0} is not a running step of the application")]
    NotAnApplicationStep(TaskId),
}

/// The orchestrator of one project, running tools through `broker`.
pub struct Orchestrator<'a> {
    broker: &'a Broker<'a>,
}

impl<'a> Orchestrator<'a> {
    pub fn new(broker: &'a Broker<'a>) -> Self {
        Self { broker }
    }

    /// Does the next thing the execution `execution` of `project` can do.
    pub fn step(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<Step, OrchestratorError> {
        let current = project.execution(execution)?;
        if current.state == ExecutionState::Finished {
            return Err(StoreError::Execution(text2create_store::ExecutionError::Finished).into());
        }
        if let Some(running) = current
            .tasks
            .iter()
            .find(|t| matches!(t.state, TaskState::Running { .. }))
        {
            return Ok(Step::Busy { task: running.task });
        }
        if current.state == ExecutionState::Paused {
            return Ok(Step::Paused);
        }
        let plan = project
            .project()
            .document()
            .plans
            .iter()
            .find(|p| p.id == current.plan)
            .cloned()
            .ok_or(OrchestratorError::PlanMissing)?;

        let mut waiting = Vec::new();
        for run in ready(&current, &plan) {
            match &run.state {
                TaskState::Pending => {
                    return self.start(project, &current, &plan, run.task, clock, ids);
                }
                TaskState::WaitingForApproval { request } => {
                    let now = clock.now();
                    match project.take_approval(request, &now)? {
                        Some(record) => {
                            return self.decided(
                                project,
                                &current,
                                &plan,
                                run.task,
                                Approval::from(&record),
                                clock,
                                ids,
                            );
                        }
                        None => waiting.push(run.task),
                    }
                }
                _ => {}
            }
        }
        if !waiting.is_empty() {
            return Ok(Step::Waiting { tasks: waiting });
        }
        if current.tasks.iter().all(|t| {
            matches!(
                t.state,
                TaskState::Succeeded { .. } | TaskState::Skipped { .. }
            )
        }) {
            project.finish_execution(execution, &clock.now())?;
            return Ok(Step::Finished);
        }
        Ok(Step::Blocked {
            tasks: current
                .tasks
                .iter()
                .filter(|t| t.state.can_retry())
                .map(|t| t.task)
                .collect(),
        })
    }

    /// Prepares and, if the plan's approval covers it, runs the pending task
    /// `task`.
    fn start(
        &self,
        project: &mut OpenProject,
        execution: &Execution,
        plan: &Plan,
        task: TaskId,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<Step, OrchestratorError> {
        let prepared = {
            let mut audit = ProjectAudit {
                project,
                clock: &mut *clock,
            };
            self.broker.prepare(plan, task, &mut audit)
        };
        let request = match prepared {
            Ok(request) => request,
            Err(error) => return self.failed(project, execution.id, task, error, None, clock),
        };
        // Every consequential run waits for the user, whoever performs it.
        if request.approval == ApprovalNeed::Required {
            project.transition_task(
                execution.id,
                task,
                Transition::AwaitApproval {
                    request: request.digest(),
                },
                &clock.now(),
            )?;
            return Ok(Step::NeedsApproval { task, request });
        }
        self.run(project, execution.id, task, &request, None, clock, ids)
    }

    /// Acts on the user's decision about the waiting task `task`.
    // The clock and the ID generator are passed as the store takes them.
    #[allow(clippy::too_many_arguments)]
    fn decided(
        &self,
        project: &mut OpenProject,
        execution: &Execution,
        plan: &Plan,
        task: TaskId,
        approval: Approval,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<Step, OrchestratorError> {
        // The task is prepared again: the plan, the tool, the program, or
        // the files may have changed since the user saw the request.
        let prepared = {
            let mut audit = ProjectAudit {
                project,
                clock: &mut *clock,
            };
            self.broker.prepare(plan, task, &mut audit)
        };
        let request = match prepared {
            Ok(request) => request,
            Err(error) => return self.failed(project, execution.id, task, error, None, clock),
        };
        if approval.decision == ApprovalDecision::Rejected {
            // The broker records the rejection in the audit log.
            let result = {
                let mut audit = ProjectAudit {
                    project,
                    clock: &mut *clock,
                };
                self.broker.run(&request, Some(&approval), &mut audit)
            };
            if let Err(BrokerError::Audit(error)) = result {
                return Err(OrchestratorError::Audit(error));
            }
            let run = project.transition_task(
                execution.id,
                task,
                Transition::Cancel {
                    reason: REJECTED.to_owned(),
                },
                &clock.now(),
            )?;
            return Ok(ran(run, None));
        }
        if request.digest() != approval.request {
            let run = project.transition_task(
                execution.id,
                task,
                Transition::Fail {
                    reason: CHANGED.to_owned(),
                },
                &clock.now(),
            )?;
            return Ok(ran(run, None));
        }
        self.run(
            project,
            execution.id,
            task,
            &request,
            Some(&approval),
            clock,
            ids,
        )
    }

    /// Records the task as running, runs its request through the broker,
    /// and records how it ended.
    // The clock and the ID generator are passed as the store takes them.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        task: TaskId,
        request: &RunRequest,
        approval: Option<&Approval>,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<Step, OrchestratorError> {
        let started = project.transition_task(
            execution,
            task,
            Transition::Start {
                request: request.digest(),
            },
            &clock.now(),
        )?;
        // A step of the application is performed by the application.
        if let Action::Application(_) = request.action {
            return Ok(Step::ApplicationStep {
                task,
                request: request.clone(),
            });
        }
        let result = {
            let mut audit = ProjectAudit {
                project,
                clock: &mut *clock,
            };
            self.broker.run(request, approval, &mut audit)
        };
        match result {
            Ok(output) if output.succeeded() => {
                let transition = match record_outputs(project, request, started.id, clock, ids) {
                    Ok(()) => Transition::Succeed,
                    Err(reason) => Transition::Fail { reason },
                };
                let run = project.transition_task(execution, task, transition, &clock.now())?;
                Ok(ran(run, Some(output)))
            }
            Ok(output) => {
                let reason = match (output.stopped, output.exit_code) {
                    (Some(Stopped::Cancelled), _) => STOPPED.to_owned(),
                    (Some(Stopped::TimedOut(limit)), _) => format!(
                        "The program ran longer than its time limit of {} and was stopped.",
                        duration(limit)
                    ),
                    (None, Some(code)) => format!("The program ended with exit code {code}."),
                    (None, None) => "The program was stopped by a signal.".to_owned(),
                };
                let run = project.transition_task(
                    execution,
                    task,
                    Transition::Fail { reason },
                    &clock.now(),
                )?;
                Ok(ran(run, Some(output)))
            }
            Err(error) => self.failed(project, execution, task, error, None, clock),
        }
    }

    /// Fails the task because of `error`. An audit error is returned after
    /// the task was failed, since the audit log is incomplete.
    fn failed(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        task: TaskId,
        error: BrokerError,
        output: Option<ProgramOutput>,
        clock: &mut dyn Clock,
    ) -> Result<Step, OrchestratorError> {
        let run = project.transition_task(
            execution,
            task,
            Transition::Fail {
                reason: error.to_string(),
            },
            &clock.now(),
        )?;
        match error {
            BrokerError::Audit(error) => Err(OrchestratorError::Audit(error)),
            _ => Ok(ran(run, output)),
        }
    }

    /// Records the outcome of the step of the application `task`, which
    /// [`Step::ApplicationStep`] handed to the application: success, or a
    /// failure with a reason for the user.
    pub fn finish_application_step(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        task: TaskId,
        outcome: Result<(), String>,
        clock: &mut dyn Clock,
    ) -> Result<TaskRun, OrchestratorError> {
        let run = project
            .execution(execution)?
            .task(task)
            .cloned()
            .filter(|t| matches!(t.state, TaskState::Running { .. }))
            .ok_or(OrchestratorError::NotAnApplicationStep(task))?;
        let transition = match outcome {
            Ok(()) => Transition::Succeed,
            Err(reason) => Transition::Fail { reason },
        };
        Ok(project.transition_task(execution, run.task, transition, &clock.now())?)
    }

    /// Cancels the task `task` if it has not started: it is pending or
    /// waiting for an approval.
    pub fn cancel_task(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        task: TaskId,
        reason: &str,
        clock: &mut dyn Clock,
    ) -> Result<TaskRun, OrchestratorError> {
        Ok(project.transition_task(
            execution,
            task,
            Transition::Cancel {
                reason: reason.to_owned(),
            },
            &clock.now(),
        )?)
    }

    /// Makes a new attempt of the failed or cancelled task `task`.
    pub fn retry_task(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        task: TaskId,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<TaskRun, OrchestratorError> {
        Ok(project.retry_task(execution, task, &clock.now(), ids)?)
    }

    /// Cancels every task that has not started and finishes the execution.
    /// Refused while a task is running.
    pub fn cancel_execution(
        &self,
        project: &mut OpenProject,
        execution: ExecutionId,
        clock: &mut dyn Clock,
    ) -> Result<(), OrchestratorError> {
        let current = project.execution(execution)?;
        if let Some(running) = current
            .tasks
            .iter()
            .find(|t| matches!(t.state, TaskState::Running { .. }))
        {
            return Err(
                StoreError::Execution(text2create_store::ExecutionError::Unfinished(running.task))
                    .into(),
            );
        }
        for run in current.tasks.iter().filter(|t| !t.state.is_final()) {
            self.cancel_task(project, execution, run.task, CANCELLED, clock)?;
        }
        project.finish_execution(execution, &clock.now())?;
        Ok(())
    }
}

/// The task runs whose dependencies have all succeeded or are skipped, in
/// the plan's order.
fn ready<'e>(execution: &'e Execution, plan: &Plan) -> impl Iterator<Item = &'e TaskRun> {
    let done = |task: &TaskId| {
        execution.task(*task).is_some_and(|t| {
            matches!(
                t.state,
                TaskState::Succeeded { .. } | TaskState::Skipped { .. }
            )
        })
    };
    let ready: Vec<TaskId> = plan
        .tasks
        .iter()
        .filter(|t| t.depends_on.iter().all(done))
        .map(|t| t.id)
        .collect();
    execution
        .tasks
        .iter()
        .filter(move |t| ready.contains(&t.task))
}

/// Records the files that the succeeded program run `request` declares as
/// artifacts, with the tool and the task run `run` as their source. Returns
/// the reason for the user if one cannot be recorded.
fn record_outputs(
    project: &mut OpenProject,
    request: &RunRequest,
    run: TaskRunId,
    clock: &mut dyn Clock,
    ids: &mut dyn IdGenerator,
) -> Result<(), String> {
    let Action::Program(program) = &request.action else {
        return Ok(());
    };
    if program.artifacts.is_empty() {
        return Ok(());
    }
    let name = Text::<64>::try_from(request.tool.as_str().to_owned())
        .map_err(|_| "The tool's name cannot be recorded.".to_owned())?;
    let version = Text::<64>::try_from(request.version.to_string()).expect("a short number");
    let source = Source::tool_task_run(name, version, request.task, run);
    // The run read these files; they are its inputs where the project
    // records them.
    let inputs: Vec<InputRef> = program
        .reads
        .iter()
        .filter_map(|path| {
            let artifact = project
                .project()
                .document()
                .artifacts
                .iter()
                .find(|a| &a.path == path)?;
            Some(InputRef {
                record: RecordRef::Artifact(artifact.id),
                rev: Some(artifact.provenance.rev),
                digest: artifact.content.as_ref().map(|c| c.digest.clone()),
            })
        })
        .collect();
    for (path, kind) in &program.artifacts {
        project
            .record_output(&source, path, kind.clone(), inputs.clone(), clock, ids)
            .map_err(|error| match error {
                StoreError::Artifact(ArtifactError::Missing { .. }) => {
                    format!("The program ended without writing `{}`.", path.as_str())
                }
                error => format!("`{}` was not recorded: {error}", path.as_str()),
            })?;
    }
    Ok(())
}

fn ran(run: TaskRun, output: Option<ProgramOutput>) -> Step {
    Step::Ran {
        task: run.task,
        state: run.state,
        output,
    }
}

/// A time limit for the user: "90 seconds", "1 minute", "10 minutes".
pub fn duration(limit: std::time::Duration) -> String {
    let seconds = limit.as_secs();
    let (n, unit) = if seconds >= 60 && seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}
