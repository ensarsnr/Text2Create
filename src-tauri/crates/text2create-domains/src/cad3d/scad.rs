//! Checks of OpenSCAD source written by the AI model (#102, ADR-0036).
//!
//! Model output is untrusted (ADR-0011). OpenSCAD can read other files:
//! `include <…>` and `use <…>` load source, `import()` and `surface()` load
//! meshes, images, and drawings, and the old `dxf_*` functions and the
//! `file` parameter of `linear_extrude` and `rotate_extrude` read drawings.
//! A generated model must be self-contained, so [`check_source`] refuses
//! source that uses any of these words outside comments and strings. It
//! does not judge the geometry.

/// The largest source accepted, in bytes.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;

/// Words of OpenSCAD that read other files.
const READS_FILES: &[&str] = &[
    "include",
    "use",
    "import",
    "surface",
    "file",
    "dxf_dim",
    "dxf_cross",
    "dxf_linear_extrude",
    "dxf_rotate_extrude",
];

/// Why source was refused. Messages name the rule and the line, never the
/// source itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScadError {
    #[error("the model source is empty")]
    Empty,
    #[error("the model source is larger than 64 KiB")]
    TooLarge,
    #[error("the model source contains a control character on line {line}")]
    ControlCharacter { line: usize },
    #[error("the model source has a comment or a string that does not end")]
    Unterminated,
    #[error(
        "the model source uses `{word}` on line {line}, which reads other files; \
         a generated model must be self-contained"
    )]
    ReadsFiles { word: &'static str, line: usize },
}

/// Checks that `source` is OpenSCAD source of a reasonable size that reads
/// no other file.
pub fn check_source(source: &str) -> Result<(), ScadError> {
    if source.trim().is_empty() {
        return Err(ScadError::Empty);
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ScadError::TooLarge);
    }
    let bytes = source.as_bytes();
    let mut line = 1;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'\t' | b'\r' => i += 1,
            _ if b.is_ascii_control() => return Err(ScadError::ControlCharacter { line }),
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    if bytes[i].is_ascii_control() && bytes[i] != b'\t' && bytes[i] != b'\r' {
                        return Err(ScadError::ControlCharacter { line });
                    }
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                loop {
                    match bytes.get(i) {
                        None => return Err(ScadError::Unterminated),
                        Some(b'*') if bytes.get(i + 1) == Some(&b'/') => {
                            i += 2;
                            break;
                        }
                        Some(b'\n') => line += 1,
                        Some(b'\t' | b'\r') => {}
                        Some(c) if c.is_ascii_control() => {
                            return Err(ScadError::ControlCharacter { line });
                        }
                        Some(_) => {}
                    }
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                loop {
                    match bytes.get(i) {
                        None | Some(b'\n') => return Err(ScadError::Unterminated),
                        Some(b'\\') => i += 2,
                        Some(b'"') => {
                            i += 1;
                            break;
                        }
                        Some(b'\t') => i += 1,
                        Some(c) if c.is_ascii_control() => {
                            return Err(ScadError::ControlCharacter { line });
                        }
                        Some(_) => i += 1,
                    }
                }
            }
            _ if b.is_ascii_alphabetic() || b == b'_' || b == b'$' => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
                {
                    i += 1;
                }
                let word = &source[start..i];
                if let Some(word) = READS_FILES.iter().find(|w| **w == word) {
                    return Err(ScadError::ReadsFiles { word, line });
                }
            }
            _ if b.is_ascii_digit() => {
                // A number such as `2e3`: its letters are not a word.
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: &str = "// A box with a lid.\n\
        width = 80; // mm\n\
        depth = 60;\n\
        height = 40;\n\
        wall = 2;\n\
        difference() {\n\
          cube([width, depth, height]);\n\
          translate([wall, wall, wall]) cube([width - 2 * wall, depth - 2 * wall, height]);\n\
        }\n\
        /* The label is a string: \"import\" here is text. */\n\
        echo(\"use include import\");\n\
        $fn = 64; size = 1e3;\n";

    #[test]
    fn self_contained_source_is_accepted() {
        assert_eq!(check_source(BOX), Ok(()));
        // Words that only contain a refused word are other words.
        assert_eq!(
            check_source("used = 1; imported = 2; file_count = 3; cube(used);"),
            Ok(())
        );
    }

    #[test]
    fn source_that_reads_other_files_is_refused() {
        for (source, word, line) in [
            ("include <parts.scad>\ncube(1);", "include", 1),
            ("cube(1);\nuse <MCAD/boxes.scad>", "use", 2),
            ("cube(1);\n\nimport(\"/etc/passwd\");", "import", 3),
            ("surface(\"height.png\");", "surface", 1),
            ("linear_extrude(height = 2, file = \"a.dxf\");", "file", 1),
            ("x = dxf_dim(\"a.dxf\");", "dxf_dim", 1),
        ] {
            assert_eq!(
                check_source(source),
                Err(ScadError::ReadsFiles { word, line }),
                "{source}"
            );
        }
        let message = check_source("import(\"secret.stl\");")
            .unwrap_err()
            .to_string();
        assert!(!message.contains("secret"), "{message}");
    }

    #[test]
    fn empty_large_and_malformed_source_is_refused() {
        assert_eq!(check_source(" \n"), Err(ScadError::Empty));
        assert_eq!(
            check_source(&"cube(1);\n".repeat(8000)),
            Err(ScadError::TooLarge)
        );
        assert_eq!(
            check_source("cube(1);\n\u{0}"),
            Err(ScadError::ControlCharacter { line: 2 })
        );
        assert_eq!(check_source("/* open"), Err(ScadError::Unterminated));
        assert_eq!(check_source("echo(\"open);"), Err(ScadError::Unterminated));
    }
}
