//! Typed parameters: their declaration, their validation before anything
//! runs, and their JSON Schema for models.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use text2create_ir::scalar::{MAX_PATH_LEN, ProjectPath};

/// The most bytes of one text parameter or list item.
pub const MAX_TEXT_BYTES: usize = 16 * 1024;

/// The most items of one list parameter.
pub const MAX_LIST_ITEMS: usize = 256;

/// The declaration of one parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamSpec {
    /// An identifier, unique among the tool's parameters, such as `board`.
    pub name: &'static str,
    /// What the parameter means, shown to the user and to models.
    pub description: &'static str,
    /// Whether the parameter must be given. An optional parameter that is
    /// not given has no value; tools choose their own default.
    pub required: bool,
    pub kind: ParamKind,
}

/// The form of a parameter's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// Text of 1 to `max_chars` characters, without control characters
    /// other than tab and line feed.
    Text { max_chars: usize },
    /// One of these texts.
    Choice(&'static [&'static str]),
    /// A whole number from `min` to `max`.
    Integer { min: i64, max: i64 },
    /// `true` or `false`.
    Boolean,
    /// A path of a project file, relative to the project directory, as in
    /// the Project IR. Whether the tool may read or write it is checked
    /// against its permissions when it is used.
    Path,
    /// A list of 0 to `max_items` values of one form, which is not a list.
    List {
        item: Box<ParamKind>,
        max_items: usize,
    },
}

impl ParamKind {
    /// The first problem of the declaration, or `None` if it is consistent.
    pub(crate) fn problem(&self) -> Option<&'static str> {
        match self {
            Self::Text { max_chars } if *max_chars == 0 || *max_chars > MAX_TEXT_BYTES => {
                Some("must allow 1 to 16,384 characters")
            }
            Self::Choice([]) => Some("must have choices"),
            Self::Choice(choices)
                if choices
                    .iter()
                    .enumerate()
                    .any(|(i, c)| c.is_empty() || choices[..i].contains(c)) =>
            {
                Some("must have distinct, non-empty choices")
            }
            Self::Integer { min, max } if min > max => {
                Some("must have a minimum below its maximum")
            }
            Self::List { max_items, .. } if *max_items == 0 || *max_items > MAX_LIST_ITEMS => {
                Some("must allow 1 to 256 items")
            }
            Self::List { item, .. } if matches!(**item, Self::List { .. }) => {
                Some("must not be a list of lists")
            }
            Self::List { item, .. } => item.problem(),
            _ => None,
        }
    }

    /// The JSON Schema of the value, for models that propose parameters.
    pub fn json_schema(&self) -> Value {
        match self {
            Self::Text { max_chars } => {
                json!({ "type": "string", "minLength": 1, "maxLength": max_chars })
            }
            Self::Choice(choices) => json!({ "type": "string", "enum": choices }),
            Self::Integer { min, max } => {
                json!({ "type": "integer", "minimum": min, "maximum": max })
            }
            Self::Boolean => json!({ "type": "boolean" }),
            Self::Path => json!({
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_PATH_LEN,
                "description": "A path relative to the project directory, with `/` separators",
            }),
            Self::List { item, max_items } => {
                json!({ "type": "array", "items": item.json_schema(), "maxItems": max_items })
            }
        }
    }

    /// Checks a value, adding a problem for each part that does not fit.
    fn check(&self, value: &Value, at: &str, problems: &mut Vec<ParamError>) {
        let mut problem = |problem| {
            problems.push(ParamError {
                at: at.to_owned(),
                problem,
            });
        };
        match self {
            Self::Text { max_chars } => match value.as_str() {
                None => problem(ParamProblem::WrongType { expected: "text" }),
                Some(text) => {
                    if let Some(p) = text_problem(text, *max_chars) {
                        problem(p);
                    }
                }
            },
            Self::Choice(choices) => match value.as_str() {
                None => problem(ParamProblem::WrongType { expected: "text" }),
                Some(text) if !choices.contains(&text) => {
                    problem(ParamProblem::NotAChoice { choices });
                }
                Some(_) => {}
            },
            Self::Integer { min, max } => match value.as_i64() {
                // Numbers with a fraction or an exponent, and integers out
                // of range for `i64`, are not whole numbers here.
                None if value.is_number() => problem(ParamProblem::OutOfRange {
                    min: *min,
                    max: *max,
                }),
                None => problem(ParamProblem::WrongType {
                    expected: "a whole number",
                }),
                Some(n) if n < *min || n > *max => problem(ParamProblem::OutOfRange {
                    min: *min,
                    max: *max,
                }),
                Some(_) => {}
            },
            Self::Boolean => {
                if !value.is_boolean() {
                    problem(ParamProblem::WrongType {
                        expected: "true or false",
                    });
                }
            }
            Self::Path => match value.as_str() {
                None => problem(ParamProblem::WrongType { expected: "a path" }),
                Some(path) => {
                    if let Err(error) = ProjectPath::try_from(path.to_owned()) {
                        problem(ParamProblem::InvalidPath {
                            reason: error.reason,
                        });
                    }
                }
            },
            Self::List { item, max_items } => match value.as_array() {
                None => problem(ParamProblem::WrongType { expected: "a list" }),
                Some(items) if items.len() > *max_items => {
                    problem(ParamProblem::TooManyItems { max: *max_items });
                }
                Some(items) => {
                    for (i, value) in items.iter().enumerate() {
                        item.check(value, &format!("{at}/{i}"), problems);
                    }
                }
            },
        }
    }
}

fn text_problem(text: &str, max_chars: usize) -> Option<ParamProblem> {
    if text.is_empty() {
        Some(ParamProblem::Empty)
    } else if text.len() > MAX_TEXT_BYTES || text.chars().count() > max_chars {
        Some(ParamProblem::TooLong { max_chars })
    } else if text
        .chars()
        .any(|c| c.is_control() && c != '\t' && c != '\n')
    {
        Some(ParamProblem::ControlCharacter)
    } else {
        None
    }
}

/// The JSON Schema of a tool's parameters: an object with exactly the
/// declared properties, for models that propose parameters (#24).
pub fn json_schema(params: &[ParamSpec]) -> Value {
    let properties: Map<String, Value> = params
        .iter()
        .map(|p| {
            let mut schema = p.kind.json_schema();
            schema["description"] = Value::String(p.description.to_owned());
            (p.name.to_owned(), schema)
        })
        .collect();
    let required: Vec<&str> = params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// Checks parameters against their declarations and returns every problem,
/// or the validated parameters.
///
/// `value` must be a JSON object. Parameters from outside the application,
/// such as model output, must be parsed with the strict parser of the
/// Project IR (`text2create_ir::strict`) first, which refuses repeated keys.
pub fn validate(params: &[ParamSpec], value: &Value) -> Result<ValidParams, Vec<ParamError>> {
    let Some(object) = value.as_object() else {
        return Err(vec![ParamError {
            at: String::new(),
            problem: ParamProblem::NotAnObject,
        }]);
    };
    let mut problems = Vec::new();
    for name in object.keys() {
        if !params.iter().any(|p| p.name == name) {
            problems.push(ParamError {
                at: pointer(name),
                problem: ParamProblem::Unknown,
            });
        }
    }
    for param in params {
        match object.get(param.name) {
            None if param.required => problems.push(ParamError {
                at: pointer(param.name),
                problem: ParamProblem::Missing,
            }),
            None => {}
            Some(value) => param.kind.check(value, &pointer(param.name), &mut problems),
        }
    }
    if problems.is_empty() {
        Ok(ValidParams {
            values: object.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    } else {
        Err(problems)
    }
}

/// A JSON Pointer to a parameter. Unknown names are shown escaped and cut
/// to a readable length.
fn pointer(name: &str) -> String {
    let escaped: String = name
        .chars()
        .take(64)
        .flat_map(|c| match c {
            '~' => vec!['~', '0'],
            '/' => vec!['~', '1'],
            c if c.is_control() => vec!['?'],
            c => vec![c],
        })
        .collect();
    format!("/{escaped}")
}

/// Parameters that match their declarations. Tools read them with the
/// typed accessors, which return `None` for a parameter that was not given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidParams {
    values: BTreeMap<String, Value>,
}

impl ValidParams {
    /// The value of a parameter as it was given.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values.get(name)
    }

    /// A text or choice parameter.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }

    /// An integer parameter.
    pub fn integer(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(Value::as_i64)
    }

    /// A boolean parameter.
    pub fn boolean(&self, name: &str) -> Option<bool> {
        self.get(name).and_then(Value::as_bool)
    }

    /// A path parameter.
    pub fn path(&self, name: &str) -> Option<ProjectPath> {
        self.text(name)
            .and_then(|p| ProjectPath::try_from(p.to_owned()).ok())
    }

    /// The items of a list parameter.
    pub fn list(&self, name: &str) -> Option<&[Value]> {
        self.get(name).and_then(Value::as_array).map(Vec::as_slice)
    }

    /// All parameters as a typed value, for tools with many parameters.
    pub fn deserialize<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(Value::Object(
            self.values
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ))
    }
}

/// A parameter that does not match its declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamError {
    /// A JSON Pointer to the value, such as `/board` or `/flags/2`; empty
    /// for the parameters as a whole.
    pub at: String,
    pub problem: ParamProblem,
}

impl fmt::Display for ParamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            write!(f, "{}", self.problem)
        } else {
            write!(f, "{}: {}", self.at, self.problem)
        }
    }
}

/// Why a parameter does not match its declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamProblem {
    /// The parameters are not a JSON object.
    NotAnObject,
    /// The tool has no parameter of this name.
    Unknown,
    /// A required parameter was not given.
    Missing,
    WrongType {
        expected: &'static str,
    },
    Empty,
    TooLong {
        max_chars: usize,
    },
    ControlCharacter,
    NotAChoice {
        choices: &'static [&'static str],
    },
    OutOfRange {
        min: i64,
        max: i64,
    },
    InvalidPath {
        reason: &'static str,
    },
    TooManyItems {
        max: usize,
    },
}

impl fmt::Display for ParamProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => write!(f, "the parameters must be a JSON object"),
            Self::Unknown => write!(f, "the tool has no such parameter"),
            Self::Missing => write!(f, "this parameter is required"),
            Self::WrongType { expected } => write!(f, "expected {expected}"),
            Self::Empty => write!(f, "must not be empty"),
            Self::TooLong { max_chars } => write!(f, "longer than {max_chars} characters"),
            Self::ControlCharacter => write!(f, "contains a control character"),
            Self::NotAChoice { choices } => write!(f, "expected one of: {}", choices.join(", ")),
            Self::OutOfRange { min, max } => {
                write!(f, "expected a whole number from {min} to {max}")
            }
            Self::InvalidPath { reason } => write!(f, "not a project path ({reason})"),
            Self::TooManyItems { max } => write!(f, "more than {max} items"),
        }
    }
}
