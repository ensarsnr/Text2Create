//! What a tool would run: one program with an argument list, and the files,
//! hosts, and hardware it uses. Nothing here runs anything.

use text2create_ir::scalar::ProjectPath;

use crate::descriptor::{Hardware, Permissions, valid_host};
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
        }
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

/// The first part of an invocation that its tool did not declare, or that
/// is invalid, or `None` if it is within the permissions.
pub(crate) fn undeclared(invocation: &Invocation, permissions: &Permissions) -> Option<String> {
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
    if let Some(path) = invocation
        .reads
        .iter()
        .find(|p| !permissions.read.iter().any(|scope| scope.covers(p)))
    {
        return Some(format!(
            "it reads `{}`, which is not declared",
            path.as_str()
        ));
    }
    if let Some(path) = invocation
        .writes
        .iter()
        .find(|p| !permissions.write.iter().any(|scope| scope.covers(p)))
    {
        return Some(format!(
            "it writes `{}`, which is not declared",
            path.as_str()
        ));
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
    None
}
