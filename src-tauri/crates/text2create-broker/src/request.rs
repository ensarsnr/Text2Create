//! What the broker would run for a task, stated exactly.

use std::path::PathBuf;

use serde_json::json;
use sha2::Digest as _;
use text2create_ir::ids::{PlanId, TaskId};
use text2create_ir::scalar::{Digest, Kind, ProjectPath, Timestamp};
use text2create_store::{ApprovalDecision, ApprovalRecord};
use text2create_tools::{AppRun, Hardware, Impact};

use crate::programs::hex;

/// The run of one task, prepared by the broker. It is what an approval
/// prompt shows: the program, the arguments, and the directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRequest {
    pub plan: PlanId,
    pub task: TaskId,
    /// The tool and the version of its declaration that prepared the run.
    pub tool: Kind,
    pub version: u32,
    pub impact: Impact,
    /// Whether the run needs its own approval.
    pub approval: ApprovalNeed,
    /// How long the program may run before the broker stops it (#27). It
    /// is part of what an approval covers.
    pub time_limit: std::time::Duration,
    pub action: Action,
}

/// Whether a run needs an approval of its own (ADR-0034).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalNeed {
    /// The approved plan covers the run: it is read-only or changes only
    /// project files, which the history can restore.
    CoveredByPlan,
    /// The run is consequential and needs an approval of this request.
    Required,
}

impl ApprovalNeed {
    /// The need for a run of this impact.
    pub fn of(impact: Impact) -> Self {
        match impact {
            Impact::ReadOnly | Impact::ProjectChange => Self::CoveredByPlan,
            Impact::Consequential => Self::Required,
        }
    }
}

/// What a request runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A program, run by the broker.
    Program(ProgramRun),
    /// A step of the application (ADR-0032), performed by the application.
    Application(AppRun),
}

/// One run of a program, with everything resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramRun {
    /// The program file, without symbolic links.
    pub program: PathBuf,
    /// The digest of the program file when the request was made.
    pub program_digest: Digest,
    /// The arguments; project files are absolute paths in the project's
    /// `files/` directory.
    pub args: Vec<String>,
    /// The project's `files/` directory.
    pub working_directory: PathBuf,
    pub reads: Vec<ProjectPath>,
    pub writes: Vec<ProjectPath>,
    pub network: Vec<String>,
    pub hardware: Vec<Hardware>,
    /// Written files that become artifacts of these kinds when the run
    /// succeeds.
    pub artifacts: Vec<(ProjectPath, Kind)>,
}

impl RunRequest {
    /// The digest of everything the request states ([`RunRequest::description`]).
    /// An approval names the request by this digest, so a request that
    /// changes in any way needs a new approval.
    pub fn digest(&self) -> Digest {
        hex(&sha2::Sha256::digest(self.description().as_bytes()))
    }

    /// The record of the user's decision about this request, made at `at`.
    /// Only the application makes it, from the user's decision.
    pub fn approval_record(&self, decision: ApprovalDecision, at: Timestamp) -> ApprovalRecord {
        ApprovalRecord {
            plan: self.plan,
            task: self.task,
            request: self.digest(),
            description: self.description(),
            decision,
            decided_at: at,
        }
    }

    /// Everything the request states, as compact JSON (the same text for the
    /// same request):
    /// what an approval record keeps of what the user saw.
    pub fn description(&self) -> String {
        let action = match &self.action {
            Action::Program(run) => json!({
                "program": run.program.to_string_lossy(),
                "program_digest": run.program_digest.as_str(),
                "args": run.args,
                "working_directory": run.working_directory.to_string_lossy(),
                "reads": paths(&run.reads),
                "writes": paths(&run.writes),
                "network": run.network,
                "hardware": run.hardware.iter().map(|h| format!("{h:?}")).collect::<Vec<_>>(),
                "artifacts": run.artifacts.iter().map(|(path, kind)| json!({
                    "path": path.as_str(),
                    "kind": kind.as_str(),
                })).collect::<Vec<_>>(),
            }),
            Action::Application(run) => json!({
                "reads": paths(&run.reads),
                "writes": paths(&run.writes),
                "ai_model": run.ai_model,
            }),
        };
        let value = json!({
            "plan": self.plan.to_string(),
            "task": self.task.to_string(),
            "tool": self.tool.as_str(),
            "version": self.version,
            "impact": format!("{:?}", self.impact),
            "time_limit_seconds": self.time_limit.as_secs(),
            "action": action,
        });
        value.to_string()
    }
}

fn paths(paths: &[ProjectPath]) -> Vec<&str> {
    paths.iter().map(ProjectPath::as_str).collect()
}
