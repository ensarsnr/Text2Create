//! The tools of this build, compiled into the application (ADR-0032).
//!
//! - `embedded.generate_firmware`: an application action that writes the
//!   Arduino sketch of a firmware with the AI model. It is declared and its
//!   steps are prepared here; generating the sketch is #34, and running it
//!   needs the execution broker (#26).
//!
//! Program tools, such as compiling with Arduino CLI (#33), are added here
//! with their reviewed declarations.

use text2create_ir::scalar::{Kind, ProjectPath};

use crate::descriptor::{
    Impact, OutputKind, OutputSpec, PathScope, Performer, Permissions, ToolDescriptor,
};
use crate::invocation::AppRun;
use crate::invocation::Run;
use crate::params::{ParamKind, ParamSpec, ValidParams};
use crate::registry::{Registry, Tool, ToolError};

/// The directory of the project that holds firmware sources.
pub const FIRMWARE_DIR: &str = "firmware";

/// A registry with every tool of this build.
pub fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(GenerateFirmware::new())
        .expect("the built-in tools are valid");
    registry
}

/// `embedded.generate_firmware`: writes the sketch of a firmware with the AI
/// model, from the project's confirmed requirements and design.
pub struct GenerateFirmware {
    descriptor: ToolDescriptor,
}

impl GenerateFirmware {
    pub fn new() -> Self {
        Self {
            descriptor: ToolDescriptor {
                id: kind("embedded.generate_firmware"),
                version: 1,
                title: "Generate the firmware",
                summary: "Writes the Arduino sketch of the firmware with the AI model chosen in \
                          the AI settings, from the confirmed requirements and the design.",
                performer: Performer::Application,
                params: vec![ParamSpec {
                    name: "sketch",
                    description: "The sketch to write, as firmware/<name>/<name>.ino",
                    required: true,
                    kind: ParamKind::Path,
                }],
                outputs: vec![OutputSpec {
                    name: "sketch",
                    description: "The Arduino sketch",
                    kind: OutputKind::Artifact {
                        kind: kind("embedded.sketch"),
                    },
                }],
                permissions: Permissions {
                    write: vec![PathScope::Under(path(FIRMWARE_DIR))],
                    ai_model: true,
                    ..Permissions::default()
                },
                impact: Impact::ProjectChange,
                time_limit: std::time::Duration::from_secs(10 * 60),
            },
        }
    }
}

impl Default for GenerateFirmware {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for GenerateFirmware {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prepare(&self, params: &ValidParams) -> Result<Run, ToolError> {
        let sketch = params.path("sketch").expect("a required parameter");
        if !is_sketch_path(sketch.as_str()) {
            return Err(ToolError {
                reason: format!(
                    "the sketch must be {FIRMWARE_DIR}/<name>/<name>.ino, because Arduino \
                     requires a sketch's main file to be named after its folder"
                ),
            });
        }
        Ok(Run::Application(AppRun {
            reads: Vec::new(),
            writes: vec![sketch],
            ai_model: true,
        }))
    }
}

/// `firmware/<name>/<name>.ino`.
fn is_sketch_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    matches!(
        parts.as_slice(),
        [dir, folder, file] if *dir == FIRMWARE_DIR
            && file.strip_suffix(".ino") == Some(*folder)
    )
}

fn kind(value: &str) -> Kind {
    Kind::try_from(value.to_owned()).expect("a valid kind")
}

fn path(value: &str) -> ProjectPath {
    ProjectPath::try_from(value.to_owned()).expect("a valid path")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generate_firmware_writes_one_sketch_with_the_ai_model() {
        let registry = registry();
        let id = kind("embedded.generate_firmware");
        let run = registry
            .prepare(
                &id,
                None,
                &json!({ "sketch": "firmware/fan_controller/fan_controller.ino" }),
            )
            .unwrap();
        assert_eq!(run.impact, Impact::ProjectChange);
        assert_eq!(
            run.run,
            Run::Application(AppRun {
                reads: vec![],
                writes: vec![path("firmware/fan_controller/fan_controller.ino")],
                ai_model: true,
            })
        );
        for bad in [
            "firmware/fan_controller/main.ino",
            "firmware/fan_controller.ino",
            "src/fan/fan.ino",
            "firmware/fan/fan.cpp",
        ] {
            let error = registry
                .prepare(&id, None, &json!({ "sketch": bad }))
                .unwrap_err();
            assert!(
                error.to_string().contains("Arduino requires"),
                "{bad}: {error}"
            );
        }
    }
}
