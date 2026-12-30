use miette::{Diagnostic, SourceSpan};
use thiserror::Error;

#[derive(Debug, Error, Diagnostic)]
pub enum AlacoError {
    #[error("internal compiler invariant failed: {message}")]
    #[diagnostic(
        code(ACOE00001),
        help("this indicates a compiler bug; please report it with the source that triggered it")
    )]
    InternalIrInvariant { message: String },
    // ─────────────────────────────────────────────────────────────
    // Lexer
    // ─────────────────────────────────────────────────────────────
    #[error("unexpected character `{character}`")]
    #[diagnostic(code(ACOE00002))]
    UnexpectedCharacter {
        character: char,

        #[label("unexpected character")]
        span: SourceSpan,
    },

    #[error("unterminated string")]
    #[diagnostic(code(ACOE00003))]
    UnterminatedString {
        #[label("string starts here")]
        span: SourceSpan,

        literal: String,
    },

    #[error("invalid float literal `{literal}`")]
    #[diagnostic(code(ACOE00004))]
    InvalidFloat {
        literal: String,

        #[label("invalid float")]
        span: SourceSpan,
    },

    #[error("invalid integer literal `{literal}`")]
    #[diagnostic(code(ACOE00005))]
    InvalidInteger {
        literal: String,

        #[label("invalid integer")]
        span: SourceSpan,
    },

    #[error("invalid escape sequence in string `{literal}`")]
    #[diagnostic(code(ACOE00006))]
    InvalidEscape {
        literal: String,

        #[label("invalid escape")]
        span: SourceSpan,
    },

    #[error("invalid number literal `{literal}`")]
    #[diagnostic(code(ACOE00007))]
    InvalidNumber {
        literal: String,

        #[label("invalid number")]
        span: SourceSpan,
    },

    // ─────────────────────────────────────────────────────────────
    // Parser
    // ─────────────────────────────────────────────────────────────
    #[error("unexpected token")]
    #[diagnostic(code(ACOE00008), help("expected {expected}"))]
    UnexpectedToken {
        expected: String,
        found: String,

        #[label("found `{found}`")]
        span: SourceSpan,
    },

    // ─────────────────────────────────────────────────────────────
    // Analyzer
    // ─────────────────────────────────────────────────────────────
    #[error("analysis error: {message}")]
    #[diagnostic(
        code(ACOE00009),
        help("check the highlighted expression and its expected type")
    )]
    Analysis {
        message: String,

        #[label("{message}")]
        span: Option<SourceSpan>,
    },

    #[error("undefined variable `{name}`")]
    #[diagnostic(code(ACOE00010), help("declare `{name}` before using it"))]
    UndefinedVariable {
        name: String,

        #[label("not defined")]
        span: SourceSpan,
    },

    #[error("variable `{name}` is already declared in this scope")]
    #[diagnostic(code(ACOE00011))]
    DuplicateVariable {
        name: String,

        #[label("already declared here")]
        span: SourceSpan,
    },

    #[error("cannot assign to immutable variable `{name}`")]
    #[diagnostic(
        code(ACOE00012),
        help("declare it using `var` if it needs to be changed")
    )]
    ImmutableAssignment {
        name: String,

        #[label("cannot assign to immutable variable")]
        span: SourceSpan,
    },

    #[error("cannot assign to undefined variable `{name}`")]
    #[diagnostic(code(ACOE00013))]
    UndefinedAssignment {
        name: String,

        #[label("not defined")]
        span: SourceSpan,
    },

    #[error("invalid assignment target")]
    #[diagnostic(
        code(ACOE00014),
        help("the left side of an assignment must be a variable or member")
    )]
    InvalidAssignmentTarget {
        #[label("not assignable")]
        span: SourceSpan,
    },

    #[error("`stop` can only be used inside a loop")]
    #[diagnostic(code(ACOE00015))]
    StopOutsideLoop {
        #[label("not inside a loop")]
        span: SourceSpan,
    },

    #[error("`skip` can only be used inside a loop")]
    #[diagnostic(code(ACOE00016))]
    SkipOutsideLoop {
        #[label("not inside a loop")]
        span: SourceSpan,
    },

    #[error("duplicate parameter `{name}` in function `{function}`")]
    #[diagnostic(code(ACOE00017))]
    DuplicateParameter {
        name: String,
        function: String,

        #[label("duplicate parameter")]
        span: SourceSpan,
    },

    #[error("duplicate struct `{name}`")]
    #[diagnostic(code(ACOE00018))]
    DuplicateStruct {
        name: String,

        #[label("duplicate struct")]
        span: SourceSpan,
    },

    #[error("duplicate field `{field}` in struct `{struct_name}`")]
    #[diagnostic(code(ACOE00019))]
    DuplicateField {
        field: String,
        struct_name: String,

        #[label("duplicate field")]
        span: SourceSpan,
    },

    #[error("unknown type `{name}`")]
    #[diagnostic(code(ACOE00020))]
    UnknownType {
        name: String,

        #[label("unknown type")]
        span: SourceSpan,
    },

    #[error("program must contain a `main` function")]
    #[diagnostic(code(ACOE00021), help("add `function main() {{ ... }}`"))]
    MissingMain,

    #[error("program can only contain one `main` function")]
    #[diagnostic(code(ACOE00022))]
    MultipleMain {
        #[label("second `main` defined here")]
        span: SourceSpan,
    },

    #[error("`main` function cannot have parameters")]
    #[diagnostic(code(ACOE00023))]
    MainHasParameters {
        #[label("remove these parameters")]
        span: SourceSpan,
    },

    #[error("`main` function cannot have an explicit return type")]
    #[diagnostic(code(ACOE00024))]
    MainHasReturnType {
        #[label("remove the return type")]
        span: SourceSpan,
    },

    #[error("top-level statements are not allowed")]
    #[diagnostic(code(ACOE00025))]
    TopLevelStatement {
        #[label("statement is not allowed here")]
        span: SourceSpan,
    },

    // ─────────────────────────────────────────────────────────────
    // Standard library
    // ─────────────────────────────────────────────────────────────
    #[error("failed to load standard library module `{module}`")]
    #[diagnostic(
        code(ACOE00026),
        help("make sure the Alaco standard library is installed correctly")
    )]
    StdlibLoadError {
        module: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Error)]
#[error("{message}")]
pub struct MessageError {
    message: String,
    code: String,
}

impl Diagnostic for MessageError {
    fn code<'a>(&'a self) -> Option<Box<dyn std::fmt::Display + 'a>> {
        Some(Box::new(self.code.as_str()))
    }
}

pub fn message_report(code: u32, message: String) -> miette::Report {
    miette::Report::new(MessageError {
        message,
        code: format!("ACOE{code:05}"),
    })
}

#[macro_export]
macro_rules! aco_error {
    ($code:literal, $($argument:tt)*) => {
        $crate::error::message_report($code, format!($($argument)*))
    };
}

impl AlacoError {
    pub fn explanation(&self) -> Option<(String, String)> {
        match self {
            Self::InternalIrInvariant { message } => Some((
                format!("The compiler detected an inconsistent intermediate representation: {message}."),
                "This is an Alaco compiler bug rather than a source-code error. Please report the source file and compiler version.".into(),
            )),
            Self::UnexpectedCharacter { character, .. } => Some((
                "An unexpected character was found while tokenizing the source.".into(),
                format!(
                    "Remove `{character}` or use it as part of a valid Alaco expression."
                ),
            )),

            Self::UnterminatedString { .. } => Some((
                "A string was started but never closed.".into(),
                "Add the missing `\"` at the end of the string.".into(),
            )),

            Self::InvalidFloat { literal, .. } => Some((
                format!("`{literal}` is not a valid floating-point literal."),
                "Check the number's format. A floating-point literal should contain a valid decimal representation.".into(),
            )),

            Self::InvalidInteger { literal, .. } => Some((
                format!("`{literal}` is not a valid integer literal."),
                "Check the number and make sure it contains only a valid integer representation.".into(),
            )),

            Self::InvalidEscape { literal, .. } => Some((
                format!("The string contains an invalid escape sequence: `{literal}`."),
                "Use a valid Alaco escape sequence or remove the backslash.".into(),
            )),

            Self::InvalidNumber { literal, .. } => Some((
                format!("`{literal}` is not a valid number literal."),
                "Check the number's syntax and remove any invalid characters.".into(),
            )),

            Self::UnexpectedToken {
                expected,
                found,
                ..
            } => Some((
                format!(
                    "The parser expected {expected}, but found `{found}` instead."
                ),
                "Check the surrounding syntax and add, remove, or replace the unexpected token.".into(),
            )),

            Self::Analysis { message, .. } => Some((
                message.clone(),
                "Review the highlighted code and make the expression satisfy the compiler's requirements.".into(),
            )),

            Self::UndefinedVariable { name, .. } => Some((
                format!(
                    "`{name}` is being used before it was declared in the current scope."
                ),
                format!("Declare `{name}` before using it."),
            )),

            Self::DuplicateVariable { name, .. } => Some((
                format!(
                    "`{name}` has already been declared in this scope."
                ),
                "Remove the duplicate declaration or use a different variable name.".into(),
            )),

            Self::DuplicateStruct { name, .. } => Some((
                format!("Duplicate struct '{}' found.", name),
                "Ensure that struct names are unique within the program.".into(),
            )),

            Self::DuplicateField { field, struct_name, .. } => Some((
                format!("Field '{}' is already defined in struct '{}'.", field, struct_name),
                "Ensure that each field in a struct has a unique name.".into(),
            )),

            Self::UnknownType { name, .. } => Some((
                format!("Unknown type '{}' used.", name),
                format!("Make sure '{}' is defined as a struct or is a built-in type.", name),
            )),

            Self::ImmutableAssignment { name, .. } => Some((
                format!(
                    "`{name}` was declared as immutable, so it cannot be assigned a new value."
                ),
                format!(
                    "If `{name}` needs to change, declare it with `var`."
                ),
            )),

            Self::UndefinedAssignment { name, .. } => Some((
                format!(
                    "`{name}` is being assigned before it has been declared."
                ),
                format!("Declare `{name}` before assigning to it."),
            )),

            Self::InvalidAssignmentTarget { .. } => Some((
                "The left side of an assignment is not something Alaco can assign to."
                    .into(),
                "Assign to a variable or another supported assignable target.".into(),
            )),

            Self::StopOutsideLoop { .. } => Some((
                "`stop` is only valid inside a loop.".into(),
                "Move `stop` into a `for` or other supported loop.".into(),
            )),

            Self::SkipOutsideLoop { .. } => Some((
                "`skip` is only valid inside a loop.".into(),
                "Move `skip` into a `for` or other supported loop.".into(),
            )),

            Self::DuplicateParameter {
                name,
                function,
                ..
            } => Some((
                format!(
                    "The function `{function}` declares the parameter `{name}` more than once."
                ),
                "Give each parameter a unique name.".into(),
            )),

            Self::MissingMain => Some((
                "Every Alaco program needs an entry point named `main`.".into(),
                "Add `function main() { ... }` to the program.".into(),
            )),

            Self::MultipleMain { .. } => Some((
                "An Alaco program can only have one `main` function.".into(),
                "Remove or rename the additional `main` function.".into(),
            )),

            Self::MainHasParameters { .. } => Some((
                "`main` is the program entry point and cannot have parameters.".into(),
                "Remove the parameters from `main`.".into(),
            )),

            Self::MainHasReturnType { .. } => Some((
                "`main` cannot have an explicit return type.".into(),
                "Remove the return type from `main`.".into(),
            )),

            Self::TopLevelStatement { .. } => Some((
                "This statement appears outside a function.".into(),
                "Move the statement into `main` or another function.".into(),
            )),
            Self::StdlibLoadError { module, .. } => Some((
                format!("The standard library module `{module}` could not be loaded."),
                "Check that the module is installed and that ALACO_STDLIB_DIR points to the correct standard library directory.".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AlacoError, Diagnostic};
    use std::collections::HashSet;

    #[test]
    fn every_error_callsite_has_a_unique_acoe_code() {
        let sources = [
            include_str!("pkg/workspace.rs"),
            include_str!("pkg/registry.rs"),
            include_str!("pkg.rs"),
            include_str!("compiler.rs"),
            include_str!("main.rs"),
            include_str!("lockfile.rs"),
            include_str!("manifest.rs"),
            include_str!("error.rs"),
        ];
        let mut codes = HashSet::new();
        for source in sources {
            let mut remaining = source;
            while let Some((_, arguments)) = remaining.split_once("crate::aco_error!(") {
                let arguments = arguments.trim_start();
                if let Some((literal, _)) = arguments.split_once(',')
                    && let Ok(code) = literal.trim().parse::<u32>()
                {
                    assert!(codes.insert(code), "duplicate ACOE code {code:05}");
                    assert!(code >= 10_000);
                    assert!(code <= 99_999);
                }
                remaining = arguments;
            }
        }
        assert_eq!(codes.len(), 415, "every error callsite must be catalogued");
    }

    #[test]
    fn typed_compiler_errors_use_distinct_acoe_codes() {
        let span = miette::SourceSpan::new(0.into(), 1);
        let errors = vec![
            AlacoError::InternalIrInvariant {
                message: "test".into(),
            },
            AlacoError::UnexpectedCharacter {
                character: '?',
                span,
            },
            AlacoError::UnterminatedString {
                span,
                literal: "test".into(),
            },
            AlacoError::InvalidFloat {
                literal: "1.2.3".into(),
                span,
            },
            AlacoError::InvalidInteger {
                literal: "12x".into(),
                span,
            },
            AlacoError::InvalidEscape {
                literal: "\\q".into(),
                span,
            },
            AlacoError::InvalidNumber {
                literal: "1x".into(),
                span,
            },
            AlacoError::UnexpectedToken {
                expected: "identifier".into(),
                found: "}".into(),
                span,
            },
            AlacoError::Analysis {
                message: "test".into(),
                span: Some(span),
            },
            AlacoError::UndefinedVariable {
                name: "missing".into(),
                span,
            },
            AlacoError::DuplicateVariable {
                name: "value".into(),
                span,
            },
            AlacoError::ImmutableAssignment {
                name: "value".into(),
                span,
            },
            AlacoError::UndefinedAssignment {
                name: "missing".into(),
                span,
            },
            AlacoError::InvalidAssignmentTarget { span },
            AlacoError::StopOutsideLoop { span },
            AlacoError::SkipOutsideLoop { span },
            AlacoError::DuplicateParameter {
                name: "value".into(),
                function: "run".into(),
                span,
            },
            AlacoError::DuplicateStruct {
                name: "Item".into(),
                span,
            },
            AlacoError::DuplicateField {
                field: "value".into(),
                struct_name: "Item".into(),
                span,
            },
            AlacoError::UnknownType {
                name: "Mystery".into(),
                span,
            },
            AlacoError::MissingMain,
            AlacoError::MultipleMain { span },
            AlacoError::MainHasParameters { span },
            AlacoError::MainHasReturnType { span },
            AlacoError::TopLevelStatement { span },
            AlacoError::StdlibLoadError {
                module: "std.test".into(),
                source: std::io::Error::other("test"),
            },
        ];
        let codes = errors
            .iter()
            .map(|error| error.code().expect("diagnostic code").to_string())
            .collect::<HashSet<_>>();
        assert_eq!(codes.len(), errors.len());
        assert!(codes.iter().all(|code| {
            code.starts_with("ACOE")
                && code.len() == 9
                && code[4..].bytes().all(|byte| byte.is_ascii_digit())
        }));
    }

    #[test]
    fn error_macro_preserves_its_assigned_code() {
        let report = crate::aco_error!(80440, "example error");
        let error = report
            .downcast_ref::<super::MessageError>()
            .expect("error macro should create a coded message diagnostic");
        assert_eq!(error.code, "ACOE80440");
    }
}
