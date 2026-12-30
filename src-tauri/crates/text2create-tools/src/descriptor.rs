//! What a tool declares about itself: who performs it, its parameters,
//! outputs, permissions, and impact.

use std::time::Duration;
use text2create_ir::scalar::{Kind, ProjectPath};

use crate::params::{ParamKind, ParamSpec};

/// The declaration of a tool. The registry exposes it, and refuses a tool
/// whose declaration is inconsistent ([`crate::RegistrationError`]).
///
/// The texts are written by the tool's authors and compiled into the
/// application; tools are never loaded from elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDescriptor {
    /// The action kind of the Project IR that the tool performs, such as
    /// `embedded.arduino_cli.compile`. Plan tasks name it in `action`.
    pub id: Kind,
    /// The version of the tool's declaration, from 1. It increases when the
    /// parameters, outputs, permissions, or impact change.
    pub version: u32,
    /// A short name shown to the user, such as "Compile the firmware".
    pub title: &'static str,
    /// One or two sentences on what the tool does, shown to the user.
    pub summary: &'static str,
    /// Whether a program or the application performs the action.
    pub performer: Performer,
    /// The parameters, in the order they are shown.
    pub params: Vec<ParamSpec>,
    /// What the tool produces.
    pub outputs: Vec<OutputSpec>,
    /// Everything the tool may touch.
    pub permissions: Permissions,
    /// How consequential running the tool is.
    pub impact: Impact,
    /// How long a run of the program may take before the execution broker
    /// stops it (#27), between [`MIN_TIME_LIMIT`] and [`MAX_TIME_LIMIT`].
    /// Steps of the application are bounded by the application.
    pub time_limit: Duration,
}

/// The shortest time limit a tool may declare.
pub const MIN_TIME_LIMIT: Duration = Duration::from_secs(1);

/// The longest time limit a tool may declare: one hour.
pub const MAX_TIME_LIMIT: Duration = Duration::from_secs(60 * 60);

/// Who performs a tool's action (ADR-0032).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Performer {
    /// A program on the user's computer, such as Arduino CLI. Its runs are
    /// [`crate::Invocation`]s.
    Program,
    /// Text2Create itself, such as generating firmware with the AI model.
    /// Its runs are [`crate::AppRun`]s. It runs no program and uses no
    /// network host or hardware other than the AI model, if it declares it.
    Application,
}

/// How consequential running a tool is. The execution broker (#26) decides
/// from it which runs need the user's approval (ADR-0011).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Impact {
    /// Only reads files of the project.
    ReadOnly,
    /// Creates or changes files inside the project directory, which the
    /// project history can restore.
    ProjectChange,
    /// Has effects outside the project that cannot be undone from it, such
    /// as network access or using hardware.
    Consequential,
}

/// Everything a tool may touch. A tool's invocations must stay within it
/// ([`crate::Invocation`]); nothing that is not declared is allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    /// Project files the tool may read.
    pub read: Vec<PathScope>,
    /// Project files the tool may create, change, or remove.
    pub write: Vec<PathScope>,
    /// Programs the tool may run, by name, such as `arduino-cli`. The
    /// execution broker finds the program; a name is never a path.
    pub executables: Vec<&'static str>,
    /// Network hosts the tool may connect to, such as `downloads.arduino.cc`.
    pub network: Vec<&'static str>,
    /// Hardware the tool may use.
    pub hardware: Vec<Hardware>,
    /// Whether the tool sends project content to the AI model chosen in the
    /// AI settings, through its provider. Only application actions may.
    pub ai_model: bool,
}

/// Project files that a permission covers. Paths outside the project cannot
/// be declared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathScope {
    /// Every file of the project.
    Project,
    /// The files in a directory of the project and its subdirectories.
    Under(ProjectPath),
    /// One file.
    File(ProjectPath),
}

impl PathScope {
    /// Whether the scope covers a path.
    pub fn covers(&self, path: &ProjectPath) -> bool {
        match self {
            Self::Project => true,
            Self::Under(dir) => path
                .as_str()
                .strip_prefix(dir.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
            Self::File(file) => file == path,
        }
    }
}

/// Hardware a tool may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hardware {
    /// A serial port, such as the USB serial port of a development board.
    SerialPort,
    /// A USB device other than a serial port, such as a programmer.
    UsbDevice,
}

/// Something a tool produces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputSpec {
    /// An identifier, unique among the tool's outputs, such as `firmware`.
    pub name: &'static str,
    /// What it is, shown to the user.
    pub description: &'static str,
    pub kind: OutputKind,
}

/// The kind of an output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// A file of the project, recorded as an artifact of this kind, such as
    /// `embedded.firmware_binary`.
    Artifact { kind: Kind },
    /// Findings, such as compiler errors and warnings, with a severity and
    /// a location.
    Diagnostics,
    /// A value of this form, such as the size of a firmware image.
    Value(ParamKind),
}

/// The least impact that permissions imply: network and hardware access are
/// consequential, and writing files changes the project.
pub(crate) fn least_impact(permissions: &Permissions) -> Impact {
    if !permissions.network.is_empty() || !permissions.hardware.is_empty() {
        Impact::Consequential
    } else if !permissions.write.is_empty() {
        Impact::ProjectChange
    } else {
        Impact::ReadOnly
    }
}

/// Program names: lowercase letters, digits, `.`, `_`, and `-`, starting
/// with a letter or digit, at most 64 bytes. They cannot be paths.
pub(crate) fn valid_executable(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// Host names: lowercase letters, digits, `.`, and `-`, at most 253 bytes,
/// with at least one dot.
pub(crate) fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Identifiers of parameters and outputs: a lowercase letter followed by
/// lowercase letters, digits, and `_`, at most 64 bytes.
pub(crate) fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The first problem of a descriptor, or `None` if it is consistent.
pub(crate) fn problem(descriptor: &ToolDescriptor) -> Option<String> {
    if descriptor.version == 0 {
        return Some("the version must be at least 1".to_owned());
    }
    if descriptor.title.trim().is_empty() || descriptor.summary.trim().is_empty() {
        return Some("the title and the summary must not be empty".to_owned());
    }
    if !(MIN_TIME_LIMIT..=MAX_TIME_LIMIT).contains(&descriptor.time_limit) {
        return Some("the time limit must be between 1 second and 1 hour".to_owned());
    }
    let mut names = Vec::new();
    for param in &descriptor.params {
        if !valid_name(param.name) {
            return Some(format!("the parameter name `{}` is invalid", param.name));
        }
        if names.contains(&param.name) {
            return Some(format!("the parameter `{}` is declared twice", param.name));
        }
        names.push(param.name);
        if let Some(problem) = param.kind.problem() {
            return Some(format!("the parameter `{}` {problem}", param.name));
        }
    }
    let mut names = Vec::new();
    for output in &descriptor.outputs {
        if !valid_name(output.name) {
            return Some(format!("the output name `{}` is invalid", output.name));
        }
        if names.contains(&output.name) {
            return Some(format!("the output `{}` is declared twice", output.name));
        }
        names.push(output.name);
        if let OutputKind::Value(kind) = &output.kind
            && let Some(problem) = kind.problem()
        {
            return Some(format!("the output `{}` {problem}", output.name));
        }
    }
    let permissions = &descriptor.permissions;
    match descriptor.performer {
        Performer::Program if permissions.executables.is_empty() => {
            return Some("a program tool must declare its program".to_owned());
        }
        Performer::Program if permissions.ai_model => {
            return Some("only an application action may use the AI model".to_owned());
        }
        Performer::Application
            if !permissions.executables.is_empty()
                || !permissions.network.is_empty()
                || !permissions.hardware.is_empty() =>
        {
            return Some(
                "an application action runs no program and uses no network host or hardware"
                    .to_owned(),
            );
        }
        _ => {}
    }
    if let Some(name) = permissions
        .executables
        .iter()
        .find(|e| !valid_executable(e))
    {
        return Some(format!("the program name `{name}` is invalid"));
    }
    if let Some(host) = permissions.network.iter().find(|h| !valid_host(h)) {
        return Some(format!("the host `{host}` is invalid"));
    }
    if descriptor.impact < least_impact(permissions) {
        return Some(format!(
            "the impact {:?} is lower than its permissions imply ({:?})",
            descriptor.impact,
            least_impact(permissions)
        ));
    }
    None
}
