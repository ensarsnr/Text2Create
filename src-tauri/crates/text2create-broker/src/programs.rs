//! Finding programs by name in fixed search directories.

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sha2::Digest as _;
use text2create_ir::scalar::Digest;

/// The directories programs are found in, in order. They are absolute and
/// fixed by the application; the user's `PATH` and the project directory
/// are never searched, so a file in a project or a changed `PATH` cannot
/// take the place of a program.
#[derive(Clone, Debug)]
pub struct Programs {
    search: Vec<PathBuf>,
}

/// A program found for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// The canonical path of the program file, without symbolic links.
    pub path: PathBuf,
    /// The SHA-256 digest of the file. A run is refused if the file changed
    /// after the request was made.
    pub digest: Digest,
}

/// Why a program cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ProgramsError {
    #[error("the search directory `{0}` is not an absolute path")]
    RelativeDirectory(PathBuf),
    #[error("the program `{name}` was not found in {}", list(.search))]
    NotFound { name: String, search: Vec<PathBuf> },
    #[error("the program `{name}` at `{}` cannot be used: {reason}", path.display())]
    Unsafe {
        name: String,
        path: PathBuf,
        reason: &'static str,
    },
    #[error("the program `{name}` at `{}` could not be read: {source}", path.display())]
    Unreadable {
        name: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn list(search: &[PathBuf]) -> String {
    search
        .iter()
        .map(|p| format!("`{}`", p.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Programs {
    /// The search directories, which must be absolute paths.
    pub fn new(search: Vec<PathBuf>) -> Result<Self, ProgramsError> {
        if let Some(relative) = search.iter().find(|d| !d.is_absolute()) {
            return Err(ProgramsError::RelativeDirectory(relative.clone()));
        }
        Ok(Self { search })
    }

    /// The search directories, in order.
    pub fn search(&self) -> &[PathBuf] {
        &self.search
    }

    /// Finds the program `name` in the first search directory that has it.
    /// The program must be a regular executable file that only its owner
    /// can change, and not inside `project`, the project directory.
    pub fn resolve(&self, name: &str, project: &Path) -> Result<Program, ProgramsError> {
        if name.is_empty() || name.contains('/') || name.contains('\0') {
            return Err(ProgramsError::NotFound {
                name: name.to_owned(),
                search: self.search.clone(),
            });
        }
        let project = project
            .canonicalize()
            .unwrap_or_else(|_| project.to_path_buf());
        for directory in &self.search {
            let candidate = directory.join(name);
            if std::fs::symlink_metadata(&candidate).is_err() {
                continue;
            }
            let unsafe_program = |path: &Path, reason| ProgramsError::Unsafe {
                name: name.to_owned(),
                path: path.to_path_buf(),
                reason,
            };
            let path = candidate
                .canonicalize()
                .map_err(|_| unsafe_program(&candidate, "it is a broken symbolic link"))?;
            if path.starts_with(&project) || directory.starts_with(&project) {
                return Err(unsafe_program(&path, "it is inside the project"));
            }
            let metadata =
                std::fs::metadata(&path).map_err(|source| ProgramsError::Unreadable {
                    name: name.to_owned(),
                    path: path.clone(),
                    source,
                })?;
            let mode = metadata.permissions().mode();
            if !metadata.is_file() {
                return Err(unsafe_program(&path, "it is not a regular file"));
            }
            if mode & 0o111 == 0 {
                return Err(unsafe_program(&path, "it is not executable"));
            }
            if mode & 0o022 != 0 {
                return Err(unsafe_program(
                    &path,
                    "other users can change it (group or world writable)",
                ));
            }
            let digest = digest_file(&path).map_err(|source| ProgramsError::Unreadable {
                name: name.to_owned(),
                path: path.clone(),
                source,
            })?;
            return Ok(Program { path, digest });
        }
        Err(ProgramsError::NotFound {
            name: name.to_owned(),
            search: self.search.clone(),
        })
    }
}

/// The SHA-256 digest of a file.
pub(crate) fn digest_file(path: &Path) -> io::Result<Digest> {
    let mut file = File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn hex(hash: &[u8]) -> Digest {
    use std::fmt::Write as _;
    let mut text = String::from("sha256:");
    for byte in hash {
        write!(text, "{byte:02x}").expect("writing to a string");
    }
    Digest::try_from(text).expect("a SHA-256 digest is valid")
}
