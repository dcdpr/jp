use std::{fmt::Display, path::PathBuf};

use thiserror::Error;

use super::{merger::MergeError, parser::ParserError};

/// All configuration based errors.
#[derive(Error, Debug)]
pub enum ConfigError {
    #[error(transparent)]
    Handler(#[from] Box<HandlerError>),

    #[error(transparent)]
    Merge(#[from] Box<MergeError>),

    #[error("Invalid fallback variant {}, unable to parse type.", .0)]
    EnumInvalidFallback(String),

    #[error("Unknown enum variant {}.", .0)]
    EnumUnknownVariant(String),

    #[error("Invalid code block used as a source.")]
    InvalidCode,

    #[error("Invalid default value. {0}")]
    InvalidDefaultValue(String),

    #[error("Missing required value for field {}.", .fields.join("."))]
    MissingRequired { fields: Vec<String> },

    /// A required field is unset while a required field beside it is set.
    ///
    /// The required fields of one struct are written together, so the message
    /// names the one that was set, and the full set to write.
    #[error("{message}")]
    MissingSibling {
        /// The path of the unset field.
        fields: Vec<String>,

        /// The message naming the set field and the full set to write.
        message: String,
    },

    #[error("Invalid file path used as a source.")]
    InvalidFile,

    #[error("File path {} does not exist.", .0.display())]
    MissingFile(PathBuf),

    #[error(
        "Unable to parse {} as there's no matching source format for extension {}.", .src, .ext
    )]
    NoMatchingFormat { src: String, ext: String },

    #[error("Failed to read file {}.", .path.display())]
    ReadFileFailed {
        path: PathBuf,
        #[source]
        error: Box<std::io::Error>,
    },

    #[cfg(feature = "json")]
    #[error("Failed to strip comments from {}.", .file)]
    JsonStripCommentsFailed {
        file: String,
        #[source]
        error: Box<std::io::Error>,
    },

    #[error("Failed to parse {}.", .location)]
    Parser {
        location: String,

        #[source]
        error: Box<ParserError>,
    },
}

impl ConfigError {
    /// The error for the required field `field`, below `parent`, being unset.
    ///
    /// `set` holds the required fields beside it that are set, and `together`
    /// every required field of its struct.
    /// With none set, the field is reported as missing; with some set, as
    /// missing beside them.
    #[must_use]
    pub fn missing_required(
        parent: &[String],
        field: &str,
        set: &[&str],
        together: &[&str],
    ) -> Self {
        let mut fields = parent.to_vec();
        fields.push(field.to_owned());

        if set.is_empty() {
            return Self::MissingRequired { fields };
        }

        let message = missing_sibling_message(&fields, set, together);
        Self::MissingSibling { fields, message }
    }

    /// Return a full error string, including the source-chain inner messages
    /// concatenated onto the top-level error.
    #[must_use]
    pub fn to_full_string(&self) -> String {
        let mut message = self.to_string();
        let mut push_end = || {
            if !message.ends_with('\n') {
                if !message.ends_with('.') && !message.ends_with(':') {
                    message.push('.');
                }
                message.push(' ');
            }
        };

        match self {
            ConfigError::ReadFileFailed { error: inner, .. } => {
                push_end();
                message.push_str(&inner.to_string());
            }
            ConfigError::Parser { error: inner, .. } => {
                push_end();
                message.push_str(&inner.to_string());
            }
            _ => {}
        }

        message.trim().to_string()
    }
}

/// The message for [`ConfigError::MissingSibling`].
///
/// Names the first set field by its full path, as a user wrote it.
fn missing_sibling_message(fields: &[String], set: &[&str], together: &[&str]) -> String {
    let (missing, parent) = fields
        .split_last()
        .map_or(("", &[][..]), |(last, parent)| (last.as_str(), parent));

    let first = set.first().copied().unwrap_or_default();
    let mut path = parent.to_vec();
    path.push(first.to_owned());

    let quoted: Vec<_> = set.iter().map(|name| format!("`{name}`")).collect();

    format!(
        "{}: cannot set {} without `{missing}`, use `{{ {} }}`",
        path.join("."),
        quoted.join(", "),
        together.join(", "),
    )
}

impl From<HandlerError> for ConfigError {
    fn from(error: HandlerError) -> ConfigError {
        ConfigError::Handler(Box::new(error))
    }
}

impl From<MergeError> for ConfigError {
    fn from(error: MergeError) -> ConfigError {
        ConfigError::Merge(Box::new(error))
    }
}

impl From<ParserError> for ConfigError {
    fn from(error: ParserError) -> ConfigError {
        ConfigError::Parser {
            location: String::new(),
            error: Box::new(error),
        }
    }
}

/// Error for handler functions.
#[derive(Error, Debug)]
#[error("{0}")]
pub struct HandlerError(pub String);

impl HandlerError {
    pub fn new<T: Display>(message: T) -> Self {
        Self(message.to_string())
    }
}
