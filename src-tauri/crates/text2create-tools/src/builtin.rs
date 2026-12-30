//! The tools of this build, compiled into the application (ADR-0032).
//!
//! - `embedded.generate_firmware`: an application action that writes the
//!   Arduino sketch of a firmware with the AI model. It is declared and its
//!   steps are prepared here; generating the sketch is #34, and running it
//!   needs the execution broker (#26).
//!
//! - `cad3d.generate_scad`: an application action that writes the OpenSCAD
//!   source of a part with the AI model (#102).
//! - `cad3d.openscad.render`: a program tool that renders that source to an
//!   STL mesh with OpenSCAD, which the user installs (#102).
//!
//! Other program tools, such as compiling with Arduino CLI (#33), are added
//! here with their reviewed declarations.

use text2create_ir::scalar::{Kind, ProjectPath};

use crate::descriptor::{
    Impact, OutputKind, OutputSpec, PathScope, Performer, Permissions, ToolDescriptor,
};
use crate::invocation::{AppRun, Arg, Invocation, Run};
use crate::params::{ParamKind, ParamSpec, ValidParams};
use crate::registry::{Registry, Tool, ToolError};

/// The directory of the project that holds firmware sources.
pub const FIRMWARE_DIR: &str = "firmware";

/// The directory of the project that holds 3D models.
pub const MODELS_DIR: &str = "models";

/// The name of the OpenSCAD program.
pub const OPENSCAD: &str = "openscad";

/// A registry with every tool of this build.
pub fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(GenerateFirmware::new())
        .expect("the built-in tools are valid");
    registry
        .register(GenerateScad::new())
        .expect("the built-in tools are valid");
    registry
        .register(RenderStl::new())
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

/// `cad3d.generate_scad`: writes the OpenSCAD source of a part with the AI
/// model, from the project's confirmed requirements.
pub struct GenerateScad {
    descriptor: ToolDescriptor,
}

impl GenerateScad {
    pub fn new() -> Self {
        Self {
            descriptor: ToolDescriptor {
                id: kind("cad3d.generate_scad"),
                version: 1,
                title: "Generate the 3D model",
                summary: "Writes the OpenSCAD source of the part with the AI model chosen in \
                          the AI settings, from the confirmed requirements.",
                performer: Performer::Application,
                params: vec![model_param()],
                outputs: vec![OutputSpec {
                    name: "model",
                    description: "The OpenSCAD source of the part",
                    kind: OutputKind::Artifact {
                        kind: kind("cad3d.scad_model"),
                    },
                }],
                permissions: Permissions {
                    write: vec![PathScope::Under(path(MODELS_DIR))],
                    ai_model: true,
                    ..Permissions::default()
                },
                impact: Impact::ProjectChange,
                time_limit: std::time::Duration::from_secs(10 * 60),
            },
        }
    }
}

impl Default for GenerateScad {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for GenerateScad {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prepare(&self, params: &ValidParams) -> Result<Run, ToolError> {
        let model = model_path(params)?;
        Ok(Run::Application(AppRun {
            reads: Vec::new(),
            writes: vec![model],
            ai_model: true,
        }))
    }
}

/// `cad3d.openscad.render`: renders the OpenSCAD source of a part to an STL
/// mesh next to it, `models/<name>.scad` to `models/<name>.stl`, with
/// `openscad -o <mesh> <model>`.
pub struct RenderStl {
    descriptor: ToolDescriptor,
}

impl RenderStl {
    pub fn new() -> Self {
        Self {
            descriptor: ToolDescriptor {
                id: kind("cad3d.openscad.render"),
                version: 1,
                title: "Render the 3D model",
                summary: "Renders the OpenSCAD source of the part to an STL mesh with \
                          OpenSCAD, for a slicer or a viewer.",
                performer: Performer::Program,
                params: vec![model_param()],
                outputs: vec![OutputSpec {
                    name: "mesh",
                    description: "The STL mesh of the part",
                    kind: OutputKind::Artifact {
                        kind: kind("cad3d.stl_mesh"),
                    },
                }],
                permissions: Permissions {
                    read: vec![PathScope::Under(path(MODELS_DIR))],
                    write: vec![PathScope::Under(path(MODELS_DIR))],
                    executables: vec![OPENSCAD],
                    ..Permissions::default()
                },
                impact: Impact::ProjectChange,
                time_limit: std::time::Duration::from_secs(10 * 60),
            },
        }
    }
}

impl Default for RenderStl {
    fn default() -> Self {
        Self::new()
    }
}

impl Tool for RenderStl {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prepare(&self, params: &ValidParams) -> Result<Run, ToolError> {
        let model = model_path(params)?;
        let mesh = path(&mesh_path(model.as_str()));
        let mut run = Invocation::new(OPENSCAD);
        run.args = vec![
            Arg::Text("-o".to_owned()),
            Arg::Path(mesh.clone()),
            Arg::Path(model.clone()),
        ];
        run.reads = vec![model];
        run.writes = vec![mesh.clone()];
        run.artifacts = vec![(mesh, kind("cad3d.stl_mesh"))];
        Ok(Run::Program(run))
    }
}

fn model_param() -> ParamSpec {
    ParamSpec {
        name: "model",
        description: "The OpenSCAD source of the part, as models/<name>.scad",
        required: true,
        kind: ParamKind::Path,
    }
}

/// The `model` parameter, which must be `models/<name>.scad` with a name of
/// lowercase letters, digits, and underscores.
fn model_path(params: &ValidParams) -> Result<ProjectPath, ToolError> {
    let model = params.path("model").expect("a required parameter");
    let valid = model
        .as_str()
        .strip_prefix("models/")
        .and_then(|rest| rest.strip_suffix(".scad"))
        .is_some_and(|name| {
            (1..=64).contains(&name.len())
                && name.as_bytes()[0].is_ascii_lowercase()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        });
    if !valid {
        return Err(ToolError {
            reason: format!(
                "the model must be {MODELS_DIR}/<name>.scad, with a name of lowercase letters, \
                 digits, and underscores"
            ),
        });
    }
    Ok(model)
}

/// The mesh rendered from the model `models/<name>.scad`:
/// `models/<name>.stl`.
pub fn mesh_path(model: &str) -> String {
    let stem = model.strip_suffix(".scad").unwrap_or(model);
    format!("{stem}.stl")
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

    #[test]
    fn generate_scad_writes_one_model_with_the_ai_model() {
        let registry = registry();
        let id = kind("cad3d.generate_scad");
        let run = registry
            .prepare(&id, None, &json!({ "model": "models/box_with_lid.scad" }))
            .unwrap();
        assert_eq!(run.impact, Impact::ProjectChange);
        assert_eq!(
            run.run,
            Run::Application(AppRun {
                reads: vec![],
                writes: vec![path("models/box_with_lid.scad")],
                ai_model: true,
            })
        );
    }

    #[test]
    fn render_runs_openscad_on_the_model_and_writes_the_mesh_next_to_it() {
        let registry = registry();
        let id = kind("cad3d.openscad.render");
        let run = registry
            .prepare(&id, None, &json!({ "model": "models/box.scad" }))
            .unwrap();
        assert_eq!(run.impact, Impact::ProjectChange);
        assert_eq!(run.time_limit, std::time::Duration::from_secs(600));
        let Run::Program(invocation) = run.run else {
            panic!("a program run");
        };
        assert_eq!(invocation.executable, "openscad");
        assert_eq!(
            invocation.args,
            vec![
                Arg::Text("-o".to_owned()),
                Arg::Path(path("models/box.stl")),
                Arg::Path(path("models/box.scad")),
            ]
        );
        assert_eq!(invocation.reads, vec![path("models/box.scad")]);
        assert_eq!(invocation.writes, vec![path("models/box.stl")]);
        assert_eq!(
            invocation.artifacts,
            vec![(path("models/box.stl"), kind("cad3d.stl_mesh"))]
        );
        assert!(invocation.network.is_empty() && invocation.hardware.is_empty());
    }

    #[test]
    fn models_must_be_scad_files_in_the_models_directory() {
        let registry = registry();
        for id in ["cad3d.generate_scad", "cad3d.openscad.render"] {
            for bad in [
                "models/box.stl",
                "box.scad",
                "models/parts/box.scad",
                "models/Box.scad",
                "models/1box.scad",
                "models/.scad",
                "firmware/box.scad",
            ] {
                let error = registry
                    .prepare(&kind(id), None, &json!({ "model": bad }))
                    .unwrap_err();
                assert!(
                    error.to_string().contains("models/<name>.scad"),
                    "{id} {bad}: {error}"
                );
            }
        }
    }
}
