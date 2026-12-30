//! Checks of STL meshes rendered by OpenSCAD (#102, ADR-0036): the size of
//! the part and whether its surface is closed, so that the user can compare
//! it with the requirements before printing it.
//!
//! [`check`] reads binary and ASCII STL. A mesh is closed when every edge
//! is shared by exactly two triangles; vertices are the same when their
//! coordinates are exactly equal, which holds for meshes that OpenSCAD
//! writes. A closed mesh can still be wrong: the check says nothing about
//! whether the part meets the requirements.

use std::collections::HashMap;

/// The most triangles checked.
pub const MAX_TRIANGLES: usize = 5_000_000;

/// What the check found.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshCheck {
    pub triangles: usize,
    /// The smallest and largest coordinates, in the file's units
    /// (millimetres for OpenSCAD's output).
    pub min: [f64; 3],
    pub max: [f64; 3],
    /// Edges that are not shared by exactly two triangles. Zero for a
    /// closed mesh.
    pub open_edges: usize,
}

impl MeshCheck {
    /// The size along X, Y, and Z.
    pub fn size(&self) -> [f64; 3] {
        [0, 1, 2].map(|i| self.max[i] - self.min[i])
    }

    /// Whether every edge is shared by exactly two triangles.
    pub fn closed(&self) -> bool {
        self.open_edges == 0
    }
}

/// Why a mesh could not be checked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StlError {
    #[error("the file is not an STL mesh")]
    NotStl,
    #[error("the mesh has no triangles")]
    Empty,
    #[error("the mesh has more than 5,000,000 triangles, so it was not checked")]
    TooLarge,
    #[error("the mesh has a coordinate that is not a finite number")]
    NotFinite,
}

/// Checks the STL mesh `bytes`.
pub fn check(bytes: &[u8]) -> Result<MeshCheck, StlError> {
    let triangles = match binary(bytes) {
        Some(triangles) => triangles?,
        None => ascii(bytes)?,
    };
    if triangles.is_empty() {
        return Err(StlError::Empty);
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for vertex in triangles.iter().flatten() {
        for i in 0..3 {
            if !vertex[i].is_finite() {
                return Err(StlError::NotFinite);
            }
            min[i] = min[i].min(vertex[i]);
            max[i] = max[i].max(vertex[i]);
        }
    }
    Ok(MeshCheck {
        triangles: triangles.len(),
        min,
        max,
        open_edges: open_edges(&triangles),
    })
}

type Vertex = [f64; 3];
type Triangle = [Vertex; 3];

/// The triangles of a binary STL, or `None` if the size does not fit one.
fn binary(bytes: &[u8]) -> Option<Result<Vec<Triangle>, StlError>> {
    let count = u32::from_le_bytes(bytes.get(80..84)?.try_into().ok()?) as usize;
    if bytes.len() != 84 + count.checked_mul(50)? {
        return None;
    }
    if count > MAX_TRIANGLES {
        return Some(Err(StlError::TooLarge));
    }
    let float = |at: usize| {
        f64::from(f32::from_le_bytes(
            bytes[at..at + 4].try_into().expect("four bytes"),
        ))
    };
    Some(Ok((0..count)
        .map(|t| {
            // A normal (12 bytes), three vertices, and two attribute bytes.
            let at = 84 + t * 50 + 12;
            [0, 1, 2].map(|v| [0, 1, 2].map(|c| float(at + v * 12 + c * 4)))
        })
        .collect()))
}

/// The triangles of an ASCII STL: every `vertex x y z`, three per facet.
fn ascii(bytes: &[u8]) -> Result<Vec<Triangle>, StlError> {
    let text = std::str::from_utf8(bytes).map_err(|_| StlError::NotStl)?;
    let mut words = text.split_ascii_whitespace();
    if words.next() != Some("solid") {
        return Err(StlError::NotStl);
    }
    let mut vertices = Vec::new();
    while let Some(word) = words.next() {
        match word {
            "vertex" => {
                let mut vertex = [0.0; 3];
                for coordinate in &mut vertex {
                    *coordinate = words
                        .next()
                        .and_then(|w| w.parse().ok())
                        .ok_or(StlError::NotStl)?;
                }
                vertices.push(vertex);
                if vertices.len() > MAX_TRIANGLES * 3 {
                    return Err(StlError::TooLarge);
                }
            }
            "endsolid" => break,
            _ => {}
        }
    }
    if !vertices.len().is_multiple_of(3) {
        return Err(StlError::NotStl);
    }
    let (triangles, _) = vertices.as_chunks::<3>();
    Ok(triangles.to_vec())
}

/// The edges that are not shared by exactly two triangles.
fn open_edges(triangles: &[Triangle]) -> usize {
    let mut ids: HashMap<[u64; 3], usize> = HashMap::new();
    let mut id = |v: &Vertex| {
        // -0.0 and 0.0 are the same point.
        let key = v.map(|c| (c + 0.0).to_bits());
        let next = ids.len();
        *ids.entry(key).or_insert(next)
    };
    let mut edges: HashMap<(usize, usize), u32> = HashMap::new();
    for triangle in triangles {
        let [a, b, c] = [id(&triangle[0]), id(&triangle[1]), id(&triangle[2])];
        for (x, y) in [(a, b), (b, c), (c, a)] {
            *edges.entry((x.min(y), x.max(y))).or_default() += 1;
        }
    }
    edges.values().filter(|count| **count != 2).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 12 triangles of a closed box from the origin to `size`.
    fn cube(size: [f64; 3]) -> Vec<Triangle> {
        let corner = |i: usize| {
            [
                if i & 1 == 1 { size[0] } else { 0.0 },
                if i & 2 == 2 { size[1] } else { 0.0 },
                if i & 4 == 4 { size[2] } else { 0.0 },
            ]
        };
        let faces = [
            [0, 1, 3, 2],
            [4, 6, 7, 5],
            [0, 4, 5, 1],
            [2, 3, 7, 6],
            [0, 2, 6, 4],
            [1, 5, 7, 3],
        ];
        faces
            .iter()
            .flat_map(|f| {
                [
                    [corner(f[0]), corner(f[1]), corner(f[2])],
                    [corner(f[0]), corner(f[2]), corner(f[3])],
                ]
            })
            .collect()
    }

    fn to_ascii(triangles: &[Triangle]) -> Vec<u8> {
        let mut text = String::from("solid OpenSCAD_Model\n");
        for t in triangles {
            text.push_str("  facet normal 0 0 0\n    outer loop\n");
            for v in t {
                text.push_str(&format!("      vertex {} {} {}\n", v[0], v[1], v[2]));
            }
            text.push_str("    endloop\n  endfacet\n");
        }
        text.push_str("endsolid OpenSCAD_Model\n");
        text.into_bytes()
    }

    fn to_binary(triangles: &[Triangle]) -> Vec<u8> {
        // A header that starts like ASCII, as some programs write it.
        let mut bytes = b"solid binary".to_vec();
        bytes.resize(80, 0);
        bytes.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
        for t in triangles {
            bytes.extend_from_slice(&[0; 12]);
            for v in t {
                for c in v {
                    bytes.extend_from_slice(&(*c as f32).to_le_bytes());
                }
            }
            bytes.extend_from_slice(&[0; 2]);
        }
        bytes
    }

    #[test]
    fn a_closed_box_is_measured_in_both_formats() {
        let triangles = cube([80.0, 60.0, 40.0]);
        for bytes in [to_ascii(&triangles), to_binary(&triangles)] {
            let check = check(&bytes).unwrap();
            assert_eq!(check.triangles, 12);
            assert_eq!(check.size(), [80.0, 60.0, 40.0]);
            assert_eq!(check.min, [0.0; 3]);
            assert!(check.closed());
        }
    }

    #[test]
    fn a_missing_face_leaves_open_edges() {
        let mut triangles = cube([10.0, 10.0, 10.0]);
        triangles.pop();
        let check = check(&to_ascii(&triangles)).unwrap();
        assert_eq!(check.triangles, 11);
        assert!(!check.closed());
        assert_eq!(check.open_edges, 3);
    }

    #[test]
    fn files_that_are_not_meshes_are_refused() {
        assert_eq!(
            check(b"solid empty\nendsolid empty\n"),
            Err(StlError::Empty)
        );
        assert_eq!(check(b"PK\x03\x04 a zip file"), Err(StlError::NotStl));
        assert_eq!(
            check(b"solid x\nfacet normal 0 0 0\nouter loop\nvertex 1 2\n"),
            Err(StlError::NotStl)
        );
        // Vertices that do not make whole triangles.
        assert_eq!(
            check(b"solid x\nvertex 0 0 0\nvertex 1 0 0\nendsolid x\n"),
            Err(StlError::NotStl)
        );
        assert_eq!(
            check(b"solid x\nvertex 0 0 0\nvertex 1 0 0\nvertex inf 0 0\nendsolid x\n"),
            Err(StlError::NotFinite)
        );
        // A binary header that claims more triangles than the file holds is
        // not binary, and not ASCII either.
        let mut bytes = vec![0; 80];
        bytes.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(check(&bytes), Err(StlError::NotStl));
    }
}
