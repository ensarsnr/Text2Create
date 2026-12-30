//! The `cad3d` domain (#102): 3D parts modeled in OpenSCAD.
//!
//! - Artifact kinds: `cad3d.scad_model`, the OpenSCAD source of a part
//!   (`.scad`), and `cad3d.stl_mesh`, the mesh OpenSCAD renders from it
//!   (`.stl`).
//! - Action kinds: `cad3d.generate_scad`, which writes the source with the
//!   AI model, and `cad3d.openscad.render`, which renders it with OpenSCAD.
//!
//! The domain has no entity kinds yet: a part's dimensions are requirements
//! of the project, and its geometry is the source. [`scad`] checks that
//! generated source reads no other file before it is written, and [`stl`]
//! measures the rendered mesh.

pub mod scad;
pub mod stl;

use text2create_ir::domain::DomainCodec;

/// The identifier of the domain.
pub const DOMAIN: &str = "cad3d";

/// The version of the domain's payloads.
pub const VERSION: u32 = 1;

/// The `cad3d` domain codec.
#[derive(Debug, Default, Clone, Copy)]
pub struct Cad3d;

impl DomainCodec for Cad3d {
    fn id(&self) -> &'static str {
        DOMAIN
    }

    fn version(&self) -> u32 {
        VERSION
    }

    fn artifact_kinds(&self) -> &'static [&'static str] {
        &["scad_model", "stl_mesh"]
    }

    fn action_kinds(&self) -> &'static [&'static str] {
        &["generate_scad", "openscad.render"]
    }
}
