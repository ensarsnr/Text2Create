//! The tool trait and the registry of tools.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;
use text2create_ir::ids::TaskId;
use text2create_ir::model::{Plan, TaskDisposition};
use text2create_ir::scalar::Kind;

use crate::descriptor::{Impact, ToolDescriptor, problem};
use crate::invocation::{Run, undeclared};
use crate::params::{ParamError, ValidParams, validate};

/// A tool: a typed, declared interface to an engineering program, or to a
/// step that the application performs itself (an application action,
/// ADR-0032).
///
/// A tool does not run anything. It turns validated parameters into a
/// [`Run`] (an [`crate::Invocation`] of its program, or an
/// [`crate::AppRun`]), which the registry checks against the tool's
/// declaration; the execution broker (#26) runs it after any approval.
pub trait Tool: Send + Sync {
    /// The tool's declaration. It must not change while the tool exists.
    fn descriptor(&self) -> &ToolDescriptor;

    /// The run for these parameters. It is only called with parameters that
    /// match the declaration, and must not have side effects. It may refuse
    /// parameters that are valid one by one but not together.
    fn prepare(&self, params: &ValidParams) -> Result<Run, ToolError>;
}

/// A tool refused its parameters.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct ToolError {
    /// Why, written for the user, such as "the sketch must be a `.ino` file".
    pub reason: String,
}

/// A tool could not be registered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RegistrationError {
    #[error("the tool {} version {version} is already registered", id.as_str())]
    Duplicate { id: Kind, version: u32 },
    #[error("the declaration of the tool {} is invalid: {reason}", id.as_str())]
    Invalid { id: Kind, reason: String },
}

/// A run could not be prepared. Nothing ran.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrepareError {
    #[error("no tool {} is registered{}", id.as_str(), version.map(|v| format!(" in version {v}")).unwrap_or_default())]
    UnknownTool { id: Kind, version: Option<u32> },
    #[error("the parameters of {} are invalid: {}", id.as_str(), list(problems))]
    InvalidParams { id: Kind, problems: Vec<ParamError> },
    #[error("{} refused the parameters: {error}", id.as_str())]
    Refused { id: Kind, error: ToolError },
    /// The tool prepared a run outside its declaration. This is an error in
    /// the tool, and the run is refused.
    #[error("{} prepared a run outside its declaration: {reason}", id.as_str())]
    Undeclared { id: Kind, reason: String },
}

fn list(problems: &[ParamError]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// A run that matches its tool's declaration, ready for the execution
/// broker's approval and execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedRun {
    pub tool: Kind,
    pub version: u32,
    pub impact: Impact,
    pub params: ValidParams,
    /// The program run or application step to perform.
    pub run: Run,
    /// The tool's time limit ([`ToolDescriptor::time_limit`]).
    pub time_limit: std::time::Duration,
}

/// A task of a plan that cannot run as planned: no tool is registered for
/// its action, or its parameters do not match the tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanProblem {
    pub task: TaskId,
    pub action: Kind,
    /// Why a run of the task could not be prepared.
    pub error: PrepareError,
}

impl fmt::Display for PlanProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.error {
            PrepareError::UnknownTool { .. } => write!(
                f,
                "the task {} needs the tool {}, which is not registered",
                self.task,
                self.action.as_str()
            ),
            error => write!(f, "the task {}: {error}", self.task),
        }
    }
}

impl std::error::Error for PlanProblem {}

/// The tools of the application, by identifier and version.
#[derive(Default)]
pub struct Registry {
    tools: BTreeMap<(Kind, u32), Box<dyn Tool>>,
}

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.tools.keys()).finish()
    }
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a tool after checking its declaration: valid names and
    /// versions, consistent parameters, and an impact at least as high as
    /// its permissions imply.
    pub fn register(&mut self, tool: impl Tool + 'static) -> Result<(), RegistrationError> {
        let descriptor = tool.descriptor();
        let key = (descriptor.id.clone(), descriptor.version);
        if let Some(reason) = problem(descriptor) {
            return Err(RegistrationError::Invalid { id: key.0, reason });
        }
        if self.tools.contains_key(&key) {
            return Err(RegistrationError::Duplicate {
                id: key.0,
                version: key.1,
            });
        }
        self.tools.insert(key, Box::new(tool));
        Ok(())
    }

    /// The declarations of every tool, by identifier and version.
    pub fn descriptors(&self) -> impl Iterator<Item = &ToolDescriptor> {
        self.tools.values().map(|tool| tool.descriptor())
    }

    /// A tool in one version.
    pub fn get(&self, id: &Kind, version: u32) -> Option<&dyn Tool> {
        self.tools.get(&(id.clone(), version)).map(Box::as_ref)
    }

    /// The highest version of a tool.
    pub fn latest(&self, id: &Kind) -> Option<&dyn Tool> {
        self.tools
            .range((id.clone(), 0)..=(id.clone(), u32::MAX))
            .next_back()
            .map(|(_, tool)| tool.as_ref())
    }

    /// Prepares a run of a tool, in a version or its latest one: checks the
    /// parameters, lets the tool prepare the run, and checks the run against
    /// the tool's permissions. Nothing runs.
    pub fn prepare(
        &self,
        id: &Kind,
        version: Option<u32>,
        params: &Value,
    ) -> Result<PreparedRun, PrepareError> {
        let tool = match version {
            Some(version) => self.get(id, version),
            None => self.latest(id),
        }
        .ok_or_else(|| PrepareError::UnknownTool {
            id: id.clone(),
            version,
        })?;
        let descriptor = tool.descriptor();
        let params = validate(&descriptor.params, params).map_err(|problems| {
            PrepareError::InvalidParams {
                id: id.clone(),
                problems,
            }
        })?;
        let run = tool
            .prepare(&params)
            .map_err(|error| PrepareError::Refused {
                id: id.clone(),
                error,
            })?;
        if let Some(reason) = undeclared(
            &run,
            descriptor.performer,
            &descriptor.permissions,
            &descriptor.outputs,
        ) {
            return Err(PrepareError::Undeclared {
                id: id.clone(),
                reason,
            });
        }
        Ok(PreparedRun {
            tool: id.clone(),
            version: descriptor.version,
            impact: descriptor.impact,
            params,
            run,
            time_limit: descriptor.time_limit,
        })
    }

    /// Checks every active task of a plan as the tool that performs it would
    /// see it: a tool is registered for its action, its parameters match the
    /// tool's latest declaration, and the tool prepares a run within its
    /// permissions. Returns every task that fails. Nothing runs. Skipped and
    /// cancelled tasks do not run and are not checked.
    pub fn check_plan(&self, plan: &Plan) -> Result<(), Vec<PlanProblem>> {
        let problems: Vec<PlanProblem> = plan
            .tasks
            .iter()
            .filter(|task| matches!(task.disposition, TaskDisposition::Active {}))
            .filter_map(|task| {
                self.prepare(&task.action, None, &task.params.to_value())
                    .err()
                    .map(|error| PlanProblem {
                        task: task.id,
                        action: task.action.clone(),
                        error,
                    })
            })
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }
}
