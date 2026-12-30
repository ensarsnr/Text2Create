//! The broker: from an approved plan's task to a checked run.

use std::io::{self, Read};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use text2create_ir::ids::TaskId;
use text2create_ir::model::{Plan, PlanStatus, TaskDisposition};
use text2create_ir::scalar::{Digest, ProjectPath};
use text2create_ir::source::Clock;
use text2create_store::{
    ApprovalDecision, ApprovalRecord, ArtifactError, AuditEvent, FILES_DIRECTORY, OpenProject,
    StoreError, confine_path,
};
use text2create_tools::{Arg, PrepareError, Registry, Run};

use crate::programs::{Programs, ProgramsError, digest_file};
use crate::request::{Action, ApprovalNeed, ProgramRun, RunRequest};

/// The environment variables a program receives from the application's
/// environment, if they are set. Everything else is removed, so secrets in
/// the environment never reach a program. `PATH` is set to the broker's
/// search directories.
pub const ENVIRONMENT: &[&str] = &["HOME", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "USER"];

/// The most bytes kept of a program's standard output and of its standard
/// error. The rest is read and discarded, and the output is marked as
/// truncated.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// How long a program may take to end after it was asked to stop, before
/// it and every process it started are killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// How often a running program is checked for its end, its time limit, and
/// cancellation.
const POLL: Duration = Duration::from_millis(10);

/// A request to stop the program that is running, shared with another
/// thread (#27). Cancelling before a run starts stops that run as soon as it
/// starts; [`Cancellation::reset`] clears it.
#[derive(Clone, Debug, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Why the broker stopped a program before it ended on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The program ran longer than its tool's time limit.
    TimedOut(Duration),
    /// The user stopped it ([`Cancellation`]).
    Cancelled,
}

/// The user's decision about a run that needs approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    /// The digest of the request the user saw ([`RunRequest::digest`]).
    pub request: Digest,
    pub decision: ApprovalDecision,
}

impl From<&ApprovalRecord> for Approval {
    fn from(record: &ApprovalRecord) -> Self {
        Self {
            request: record.request.clone(),
            decision: record.decision,
        }
    }
}

/// Where the broker reports what it does. A program starts only after its
/// start was recorded; if an event cannot be recorded, the broker stops
/// with [`BrokerError::Audit`].
pub trait Audit {
    fn record(&mut self, event: AuditEvent) -> Result<(), StoreError>;
}

impl Audit for Vec<AuditEvent> {
    fn record(&mut self, event: AuditEvent) -> Result<(), StoreError> {
        self.push(event);
        Ok(())
    }
}

/// The audit log of a project's database ([`OpenProject::record_audit`]),
/// with the time of every event from `clock`.
pub struct ProjectAudit<'a> {
    pub project: &'a OpenProject,
    pub clock: &'a mut dyn Clock,
}

impl Audit for ProjectAudit<'_> {
    fn record(&mut self, event: AuditEvent) -> Result<(), StoreError> {
        self.project.record_audit(&self.clock.now(), &event)
    }
}

/// Why a task did not run.
#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    #[error("the plan is not approved; only tasks of an approved plan run")]
    PlanNotApproved,
    #[error("the task {0} is not a task of the plan")]
    UnknownTask(TaskId),
    #[error("the task {0} was skipped or cancelled")]
    InactiveTask(TaskId),
    #[error(transparent)]
    Prepare(#[from] PrepareError),
    #[error(transparent)]
    Program(#[from] ProgramsError),
    #[error("the file `{}` cannot be given to the program: {source}", path.as_str())]
    Path {
        path: ProjectPath,
        #[source]
        source: ArtifactError,
    },
    #[error("this run has effects outside the project and needs your approval")]
    ApprovalRequired,
    #[error("the approval is for a different request; review the run again")]
    ApprovalMismatch,
    #[error("you rejected this run; the task was stopped")]
    Rejected,
    #[error("the program `{}` changed after the run was prepared; review the run again", .0.display())]
    ProgramChanged(PathBuf),
    #[error("the project's files directory `{}` is not a directory", .0.display())]
    WorkingDirectory(PathBuf),
    #[error("this is a step of the application; the application performs it")]
    ApplicationStep,
    #[error("the program could not be started: {0}")]
    Start(#[source] io::Error),
    /// An event could not be recorded in the audit log. A program whose
    /// start was not recorded did not run; one whose end was not recorded
    /// ran, and its output is lost.
    #[error("the run could not be recorded: {0}")]
    Audit(#[source] StoreError),
}

/// What a program wrote and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramOutput {
    /// The exit code, or `None` if a signal ended the program.
    pub exit_code: Option<i32>,
    /// Why the broker stopped the program, if it did.
    pub stopped: Option<Stopped>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Whether output beyond [`MAX_OUTPUT_BYTES`] was discarded.
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl ProgramOutput {
    /// Whether the program ended on its own with exit code 0.
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0) && self.stopped.is_none()
    }
}

/// The execution broker of one project.
pub struct Broker<'a> {
    registry: &'a Registry,
    programs: Programs,
    /// The project directory, which contains `files/`.
    project: PathBuf,
    cancellation: Option<Cancellation>,
}

impl<'a> Broker<'a> {
    /// A broker for the project in `project` (the directory that contains
    /// `files/`), with the tools of `registry` and programs from `programs`.
    pub fn new(registry: &'a Registry, programs: Programs, project: impl Into<PathBuf>) -> Self {
        Self {
            registry,
            programs,
            project: project.into(),
            cancellation: None,
        }
    }

    /// The broker, with programs stopped when `cancellation` is cancelled.
    pub fn with_cancellation(mut self, cancellation: Cancellation) -> Self {
        self.cancellation = Some(cancellation);
        self
    }

    /// Prepares the run of the task `task` of `plan`: the plan must be
    /// approved and the task active, its tool must prepare a run within its
    /// declaration, the program must be found, and no file it is given may
    /// be reached through a symbolic link. Nothing runs. Refusals are
    /// reported to `audit`.
    pub fn prepare(
        &self,
        plan: &Plan,
        task: TaskId,
        audit: &mut dyn Audit,
    ) -> Result<RunRequest, BrokerError> {
        match self.prepare_checked(plan, task) {
            Ok(request) => Ok(request),
            Err(error) => {
                audit
                    .record(AuditEvent::Refused {
                        plan: plan.id,
                        task,
                        reason: error.to_string(),
                    })
                    .map_err(BrokerError::Audit)?;
                Err(error)
            }
        }
    }

    fn prepare_checked(&self, plan: &Plan, task_id: TaskId) -> Result<RunRequest, BrokerError> {
        if !matches!(plan.status, PlanStatus::Approved { .. }) {
            return Err(BrokerError::PlanNotApproved);
        }
        let task = plan
            .tasks
            .iter()
            .find(|t| t.id == task_id)
            .ok_or(BrokerError::UnknownTask(task_id))?;
        if !matches!(task.disposition, TaskDisposition::Active {}) {
            return Err(BrokerError::InactiveTask(task_id));
        }
        let prepared = self
            .registry
            .prepare(&task.action, None, &task.params.to_value())?;
        let action = match prepared.run {
            Run::Application(run) => {
                for path in run.reads.iter().chain(&run.writes) {
                    self.confine(path)?;
                }
                Action::Application(run)
            }
            Run::Program(invocation) => {
                let program = self
                    .programs
                    .resolve(invocation.executable, &self.project)?;
                for path in invocation.reads.iter().chain(&invocation.writes) {
                    self.confine(path)?;
                }
                let args = invocation
                    .args
                    .iter()
                    .map(|arg| match arg {
                        Arg::Text(text) => Ok(text.clone()),
                        Arg::Path(path) => Ok(self.confine(path)?.to_string_lossy().into_owned()),
                    })
                    .collect::<Result<_, BrokerError>>()?;
                Action::Program(ProgramRun {
                    program: program.path,
                    program_digest: program.digest,
                    args,
                    working_directory: self.project.join(FILES_DIRECTORY),
                    reads: invocation.reads,
                    writes: invocation.writes,
                    network: invocation.network,
                    hardware: invocation.hardware,
                    artifacts: invocation.artifacts,
                })
            }
        };
        Ok(RunRequest {
            plan: plan.id,
            task: task_id,
            tool: prepared.tool,
            version: prepared.version,
            impact: prepared.impact,
            approval: ApprovalNeed::of(prepared.impact),
            time_limit: prepared.time_limit,
            action,
        })
    }

    fn confine(&self, path: &ProjectPath) -> Result<PathBuf, BrokerError> {
        confine_path(&self.project, path).map_err(|source| BrokerError::Path {
            path: path.clone(),
            source,
        })
    }

    /// Runs the program of `request`, which [`Broker::prepare`] returned.
    /// A request that needs approval runs only with an approval of exactly
    /// this request; a rejection stops it. The program file and the paths
    /// are checked again just before it starts. Every outcome is reported
    /// to `audit`.
    pub fn run(
        &self,
        request: &RunRequest,
        approval: Option<&Approval>,
        audit: &mut dyn Audit,
    ) -> Result<ProgramOutput, BrokerError> {
        let (plan, task) = (request.plan, request.task);
        let digest = request.digest();
        let refuse = |audit: &mut dyn Audit, error: BrokerError| {
            audit
                .record(AuditEvent::Refused {
                    plan,
                    task,
                    reason: error.to_string(),
                })
                .map_err(BrokerError::Audit)?;
            Err(error)
        };
        let Action::Program(run) = &request.action else {
            return refuse(audit, BrokerError::ApplicationStep);
        };
        if request.approval == ApprovalNeed::Required {
            match approval {
                None => return refuse(audit, BrokerError::ApprovalRequired),
                Some(a) if a.request != digest => {
                    return refuse(audit, BrokerError::ApprovalMismatch);
                }
                Some(Approval {
                    decision: ApprovalDecision::Rejected,
                    ..
                }) => {
                    audit
                        .record(AuditEvent::Rejected {
                            plan,
                            task,
                            request: digest,
                        })
                        .map_err(BrokerError::Audit)?;
                    return Err(BrokerError::Rejected);
                }
                Some(_) => audit
                    .record(AuditEvent::Approved {
                        plan,
                        task,
                        request: digest.clone(),
                    })
                    .map_err(BrokerError::Audit)?,
            }
        }
        if digest_file(&run.program).ok().as_ref() != Some(&run.program_digest) {
            return refuse(audit, BrokerError::ProgramChanged(run.program.clone()));
        }
        for path in run.reads.iter().chain(&run.writes) {
            if let Err(error) = self.confine(path) {
                return refuse(audit, error);
            }
        }
        if let Err(error) = working_directory(&run.working_directory) {
            return refuse(audit, error);
        }

        let mut command = Command::new(&run.program);
        command
            // A process group of its own, so that the program and every
            // process it starts can be stopped together.
            .process_group(0)
            .args(&run.args)
            .current_dir(&run.working_directory)
            .env_clear()
            .env("PATH", join_paths(self.programs.search()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in ENVIRONMENT {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        audit
            .record(AuditEvent::Started {
                plan,
                task,
                request: digest.clone(),
            })
            .map_err(BrokerError::Audit)?;
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return refuse(audit, BrokerError::Start(error)),
        };
        let stdout = reader(child.stdout.take().expect("piped"));
        let stderr = reader(child.stderr.take().expect("piped"));
        let (exit_code, stopped) = self.wait(&mut child, request.time_limit);
        let (stdout, stdout_truncated) = collect(stdout);
        let (stderr, stderr_truncated) = collect(stderr);
        audit
            .record(AuditEvent::Finished {
                plan,
                task,
                request: digest,
                exit_code,
            })
            .map_err(BrokerError::Audit)?;
        Ok(ProgramOutput {
            exit_code,
            stopped,
            stdout,
            stderr,
            stdout_truncated,
            stderr_truncated,
        })
    }
}

impl Broker<'_> {
    /// Waits for `child` to end. A program that runs longer than
    /// `time_limit`, or whose run is cancelled, is asked to stop (`SIGTERM`
    /// to its process group) and killed with every process it started
    /// (`SIGKILL`) if it has not ended after [`STOP_GRACE`]. Processes the
    /// program started and left behind are killed when it ends.
    fn wait(&self, child: &mut Child, time_limit: Duration) -> (Option<i32>, Option<Stopped>) {
        let group = Pid::from_child(child);
        let deadline = Instant::now() + time_limit;
        let mut stopped = None;
        let mut kill_at = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break None,
            }
            let now = Instant::now();
            if stopped.is_none() {
                if self
                    .cancellation
                    .as_ref()
                    .is_some_and(Cancellation::is_cancelled)
                {
                    stopped = Some(Stopped::Cancelled);
                } else if now >= deadline {
                    stopped = Some(Stopped::TimedOut(time_limit));
                }
                if stopped.is_some() {
                    let _ = kill_process_group(group, Signal::TERM);
                    kill_at = Some(now + STOP_GRACE);
                }
            }
            if kill_at.is_some_and(|at| now >= at) {
                let _ = kill_process_group(group, Signal::KILL);
                kill_at = None;
            }
            std::thread::sleep(POLL);
        };
        // No process of the run outlives it.
        let _ = kill_process_group(group, Signal::KILL);
        (status.and_then(|s| s.code()), stopped)
    }
}

/// Reads a program's output on a thread of its own.
fn reader(stream: impl Read + Send + 'static) -> mpsc::Receiver<(Vec<u8>, bool)> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(read_limited(stream));
    });
    receiver
}

/// The output read by [`reader`]. A process outside the run's process group
/// could keep the output open; it is not waited for longer than
/// [`STOP_GRACE`], and what it wrote is then marked as truncated.
fn collect(receiver: mpsc::Receiver<(Vec<u8>, bool)>) -> (Vec<u8>, bool) {
    receiver
        .recv_timeout(STOP_GRACE)
        .unwrap_or((Vec::new(), true))
}

/// Makes sure that the working directory, the project's `files/`
/// directory, is a directory and not a symbolic link, and creates it if a
/// new project has no files yet.
fn working_directory(directory: &std::path::Path) -> Result<(), BrokerError> {
    match std::fs::create_dir(directory) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(BrokerError::Start(error)),
    }
    let metadata = std::fs::symlink_metadata(directory).map_err(BrokerError::Start)?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err(BrokerError::WorkingDirectory(directory.to_owned()))
    }
}

fn join_paths(paths: &[PathBuf]) -> std::ffi::OsString {
    std::env::join_paths(paths).unwrap_or_default()
}

/// Reads everything from `reader`, keeping at most [`MAX_OUTPUT_BYTES`].
fn read_limited(mut reader: impl Read) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let room = MAX_OUTPUT_BYTES - kept.len();
                if read > room {
                    truncated = true;
                }
                kept.extend_from_slice(&buffer[..read.min(room)]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    (kept, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_working_directory_must_be_a_directory() {
        let root = std::env::temp_dir().join(format!("t2c-workdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let files = root.join("files");
        working_directory(&files).unwrap();
        assert!(files.is_dir());
        working_directory(&files).unwrap();
        std::fs::remove_dir(&files).unwrap();
        std::os::unix::fs::symlink(&root, &files).unwrap();
        assert!(matches!(
            working_directory(&files),
            Err(BrokerError::WorkingDirectory(_))
        ));
        std::fs::remove_file(&files).unwrap();
        std::fs::write(&files, "").unwrap();
        assert!(matches!(
            working_directory(&files),
            Err(BrokerError::WorkingDirectory(_))
        ));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
