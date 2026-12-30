//! What a tool would run: one program with an argument list, or a step of
//! the application, and the files, hosts, and hardware it uses. Nothing here
//! runs anything.

use text2create_ir::scalar::{Kind, ProjectPath};

use crate::descriptor::{Hardware, OutputKind, OutputSpec, Performer, Permissions, valid_host};
use crate::params::MAX_TEXT_BYTES;

/// The most arguments of one invocation.
pub const MAX_ARGS: usize = 1024;

/// One run of a program, prepared by a tool from validated parameters.
///
/// The program receives its arguments as a list, never as a shell command,
/// so no argument is interpreted by a shell. Arguments that are project
/// files are kept as paths, and the execution broker (#26) turns them into
/// paths inside the project directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// The program, by one of the names the tool declared.
    pub executable: &'static str,
    pub args: Vec<Arg>,
    /// Project files the run reads.
    pub reads: Vec<ProjectPath>,
    /// Project files the run creates, changes, or removes.
    pub writes: Vec<ProjectPath>,
    /// Hosts the run connects to.
    pub network: Vec<String>,
    /// Hardware the run uses.
    pub hardware: Vec<Hardware>,
    /// Files the run writes that become artifacts of these kinds when it
    /// succeeds, with the tool and the task run as their source. Each is
    /// one of `writes`, and its kind is an artifact output of the tool.
    pub artifacts: Vec<(ProjectPath, Kind)>,
}

impl Invocation {
    /// A run of a program with no arguments that touches nothing.
    pub fn new(executable: &'static str) -> Self {
        Self {
            executable,
            args: Vec::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            network: Vec::new(),
            hardware: Vec::new(),
            artifacts: Vec::new(),
        }
    }
}

/// A step that Text2Create performs itself for an application action
/// (ADR-0032), such as generating a sketch with the AI model. The step is
/// identified by the tool's action; this records what it touches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppRun {
    /// Project files the step reads.
    pub reads: Vec<ProjectPath>,
    /// Project files the step creates, changes, or removes.
    pub writes: Vec<ProjectPath>,
    /// Whether the step sends project content to the AI model.
    pub ai_model: bool,
}

/// A prepared run of a tool: a program or an application step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    Program(Invocation),
    Application(AppRun),
}

impl From<Invocation> for Run {
    fn from(invocation: Invocation) -> Self {
        Self::Program(invocation)
    }
}

impl From<AppRun> for Run {
    fn from(run: AppRun) -> Self {
        Self::Application(run)
    }
}

/// One argument of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    /// A text, passed as it is.
    Text(String),
    /// A project file, passed as its path in the project directory. It must
    /// be one of the files the run reads or writes.
    Path(ProjectPath),
}

/// The first part of a run that its tool did not declare, or that is
/// invalid, or `None` if it is within the permissions and matches who
/// performs the tool.
pub(crate) fn undeclared(
    run: &Run,
    performer: Performer,
    permissions: &Permissions,
    outputs: &[OutputSpec],
) -> Option<String> {
    match (run, performer) {
        (Run::Program(invocation), Performer::Program) => {
            undeclared_invocation(invocation, permissions, outputs)
        }
        (Run::Application(run), Performer::Application) => {
            if run.ai_model && !permissions.ai_model {
                return Some("it uses the AI model, which is not declared".to_owned());
            }
            undeclared_files(&run.reads, &run.writes, permissions)
        }
        (Run::Program(_), Performer::Application) => {
            Some("it runs a program, but the application performs it".to_owned())
        }
        (Run::Application(_), Performer::Program) => {
            Some("it is an application step, but a program performs it".to_owned())
        }
    }
}

fn undeclared_files(
    reads: &[ProjectPath],
    writes: &[ProjectPath],
    permissions: &Permissions,
) -> Option<String> {
    if let Some(path) = reads
        .iter()
        .find(|p| !permissions.read.iter().any(|scope| scope.covers(p)))
    {
        return Some(format!(
            "it reads `{}`, which is not declared",
            path.as_str()
        ));
    }
    writes
        .iter()
        .find(|p| !permissions.write.iter().any(|scope| scope.covers(p)))
        .map(|path| format!("it writes `{}`, which is not declared", path.as_str()))
}

fn undeclared_invocation(
    invocation: &Invocation,
    permissions: &Permissions,
    outputs: &[OutputSpec],
) -> Option<String> {
    if !permissions.executables.contains(&invocation.executable) {
        return Some(format!(
            "it runs `{}`, which is not declared",
            invocation.executable
        ));
    }
    if invocation.args.len() > MAX_ARGS {
        return Some(format!("it has more than {MAX_ARGS} arguments"));
    }
    for (i, arg) in invocation.args.iter().enumerate() {
        match arg {
            Arg::Text(text) if text.len() > MAX_TEXT_BYTES || text.contains('\0') => {
                return Some(format!(
                    "argument {i} is longer than allowed or contains a NUL character"
                ));
            }
            Arg::Text(_) => {}
            Arg::Path(path) => {
                if !invocation.reads.contains(path) && !invocation.writes.contains(path) {
                    return Some(format!(
                        "argument {i} is the file `{}`, which the run neither reads nor writes",
                        path.as_str()
                    ));
                }
            }
        }
    }
    if let Some(problem) = undeclared_files(&invocation.reads, &invocation.writes, permissions) {
        return Some(problem);
    }
    if let Some(host) = invocation
        .network
        .iter()
        .find(|h| !valid_host(h) || !permissions.network.contains(&h.as_str()))
    {
        return Some(format!("it connects to `{host}`, which is not declared"));
    }
    if let Some(hardware) = invocation
        .hardware
        .iter()
        .find(|h| !permissions.hardware.contains(h))
    {
        return Some(format!("it uses {hardware:?}, which is not declared"));
    }
    for (path, kind) in &invocation.artifacts {
        if !invocation.writes.contains(path) {
            return Some(format!(
                "it keeps `{}` as an artifact, but does not write it",
                path.as_str()
            ));
        }
        let declared = outputs
            .iter()
            .any(|o| matches!(&o.kind, OutputKind::Artifact { kind: k } if k == kind));
        if !declared {
            return Some(format!(
                "it keeps `{}` as a `{}` artifact, which is not a declared output",
                path.as_str(),
                kind.as_str()
            ));
        }
    }
    None
}
