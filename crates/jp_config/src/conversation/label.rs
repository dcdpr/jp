//! Label rules for conversations.
//!
//! Labels annotate a conversation with a set of values per key.
//! This section declares the *rules* that produce them; the map key is the
//! label key.
//!
//! ```toml
//! [conversation.labels]
//! team = "platform"
//! crate = ["jp_config", "jp_llm"]
//!
//! [conversation.labels.stage]
//! value = "review"
//! apply_on = { new = true, fork = true }
//! ```
//!
//! A command-shaped value runs at the workspace root and produces one value per
//! line of its stdout; empty lines are dropped, and a command that writes
//! nothing produces no label:
//!
//! ```toml
//! [conversation.labels.branch]
//! value.cmd = "git rev-parse --abbrev-ref HEAD"
//! apply_on = { new = true, fork = true }
//! ```
//!
//! A rule that fails to resolve is reported and skipped, and naming it as an
//! alias is an error.
//! `optional = true` silences both, for a label that only applies where it can
//! be produced.
//!
//! A label key starts with an ASCII letter, followed by any number of letters,
//! digits, underscores, and hyphens.
//!
//! A value may hold any character but a line break; each one is stored as a
//! space, so one label is always one line of output.
//!
//! Assigned from the command line, a comma separates values, and the JSON form
//! names a value that contains one:
//!
//! ```sh
//! jp --cfg 'conversation.labels.crate=jp_config,jp_llm'   # two values
//! jp --cfg 'conversation.labels.branch:="feat,exp"'       # one value
//! ```

use std::slice;

use schematic::{Config, ConfigEnum};
use serde::{Deserialize, Serialize};

use crate::{
    assignment::{
        AssignKeyValue, AssignResult, KvAssignment, KvAssignmentError as AssignError, UnknownKeys,
        assign_switching_form, missing_key,
    },
    delta::{PartialConfigDelta, delta_opt},
    fill::FillDefaults,
    partial::{ToPartial, partial_opt},
    types::command::{CommandConfigOrString, PartialCommandConfigOrString},
};

/// Validate a label key against the `[A-Za-z][A-Za-z0-9_-]*` grammar.
///
/// The grammar lives in `jp_label`, shared with every other consumer of labels,
/// so a key accepted here is a key accepted everywhere.
///
/// # Errors
///
/// Returns a human-readable message if the key is empty, starts with something
/// other than an ASCII letter, or contains a character outside the grammar.
pub fn validate_key(key: &str) -> Result<(), String> {
    jp_label::validate_key(key).map_err(|error| error.to_string())
}

/// A label declaration.
///
/// Either a bare value (`team = "platform"`), a list of values (`crate =
/// ["jp_config", "jp_llm"]`), or a table with the full set of options (`team =
/// { value = "platform", apply_on = { fork = true } }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case", serde(untagged))]
#[serde(untagged)]
pub enum LabelConfig {
    /// Shorthand for a single static value, using the defaults for every other
    /// option.
    Static(String),

    /// Shorthand for several static values, using the defaults for every other
    /// option.
    ///
    /// An empty list produces no label.
    List(Vec<String>),

    /// The full form, with `value`, `apply_on`, and `run`.
    #[setting(nested)]
    Object(LabelObject),
}

impl LabelConfig {
    /// The value rule for this label.
    #[must_use]
    pub fn value(&self) -> LabelValueRef<'_> {
        match self {
            Self::Static(value) => LabelValueRef::Values(slice::from_ref(value)),
            Self::List(values) => LabelValueRef::Values(values),
            Self::Object(object) => match &object.value {
                LabelValue::Static(value) => LabelValueRef::Values(slice::from_ref(value)),
                LabelValue::List(values) => LabelValueRef::Values(values),
                LabelValue::Command(command) => LabelValueRef::Command(&command.cmd),
            },
        }
    }

    /// When this label is automatically applied.
    #[must_use]
    pub fn apply_on(&self) -> ApplyOn {
        match self {
            Self::Static(_) | Self::List(_) => ApplyOn::default(),
            Self::Object(object) => object.apply_on,
        }
    }

    /// The confirmation policy for a command-shaped value.
    #[must_use]
    pub fn run(&self) -> LabelRunMode {
        match self {
            Self::Static(_) | Self::List(_) => LabelRunMode::default(),
            Self::Object(object) => object.run,
        }
    }

    /// Whether a failure to produce this label is silently ignored.
    #[must_use]
    pub const fn optional(&self) -> bool {
        match self {
            Self::Static(_) | Self::List(_) => false,
            Self::Object(object) => object.optional,
        }
    }
}

/// A borrowed view of a label's value rule, flattening the shorthand and full
/// forms into one shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LabelValueRef<'a> {
    /// Literal values, used as they are written.
    Values(&'a [String]),

    /// A command producing one value per line of stdout.
    Command(&'a CommandConfigOrString),
}

/// A label declaration in its full form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case")]
pub struct LabelObject {
    /// The label's value.
    ///
    /// A string is used literally, and a list of strings produces one value per
    /// entry.
    /// An empty list produces no label.
    /// Defaults to an empty value, which renders as a bare label.
    ///
    /// A line break in a value is stored as a space, so one label is always one
    /// line of output.
    ///
    /// On the command line a comma separates values, as it does for every other
    /// list setting: `--cfg 'conversation.labels.crate=jp_config,jp_llm'` names
    /// two.
    /// Use the JSON form for a value that contains a comma: `--cfg
    /// 'conversation.labels.branch:="feat,exp"'`.
    #[setting(nested)]
    #[serde(default)]
    pub value: LabelValue,

    /// When the label is automatically applied.
    ///
    /// Independent of naming the label on the CLI, which always applies it.
    #[setting(nested)]
    #[serde(default)]
    pub apply_on: ApplyOn,

    /// Whether to confirm before running a command-shaped `value`.
    ///
    /// - `ask`: Prompt before each run (the default).
    /// - `allow`: Run without prompting.
    /// - `deny`: Never run; the label is skipped.
    ///
    /// Ignored for literal values.
    /// `unattended` is accepted as a deprecated spelling of `allow`.
    #[setting(default)]
    #[serde(default)]
    pub run: LabelRunMode,

    /// Whether to skip the label without a message when it can't be produced.
    ///
    /// Defaults to `false`, where a failing rule prints a warning, and naming
    /// it with `--label=:key` fails the command.
    /// Set to `true` for a label that only applies in some checkouts: a command
    /// that exits non-zero, or one that can't be confirmed because there is no
    /// terminal, then drops the label and nothing is printed.
    ///
    /// Naming a `run = "deny"` rule with `--label=:key` still fails, because
    /// that rule can never produce a value.
    #[setting(default)]
    #[serde(default)]
    pub optional: bool,
}

/// How a label's value is produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case", serde(untagged))]
#[serde(untagged)]
pub enum LabelValue {
    /// A literal value: `value = "review"`.
    Static(String),

    /// Several literal values: `value = ["jp_config", "jp_llm"]`.
    ///
    /// An empty list produces no label.
    List(Vec<String>),

    /// A command producing one value per line of stdout.
    #[setting(nested)]
    Command(LabelCommand),
}

impl Default for LabelValue {
    fn default() -> Self {
        Self::Static(String::new())
    }
}

/// A command-backed label value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case")]
pub struct LabelCommand {
    /// The command to run.
    ///
    /// Either a string that is split into program and arguments (`cmd = "git
    /// rev-parse --abbrev-ref HEAD"`) or a table with `program`, `args`, and
    /// `shell`.
    ///
    /// Each line of stdout becomes one value; empty lines are dropped, so a
    /// command that writes nothing produces no label.
    #[setting(nested)]
    pub cmd: CommandConfigOrString,
}

/// When a label is automatically applied.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Config)]
#[config(rename_all = "snake_case")]
pub struct ApplyOn {
    /// Apply the label when a new conversation is created (`jp query --new`).
    ///
    /// Defaults to `true`.
    #[setting(default = true)]
    #[serde(default = "default_true")]
    pub new: bool,

    /// Re-apply the label when a conversation is forked (`jp conversation
    /// fork`).
    ///
    /// Defaults to `false`, where the source conversation's value is inherited
    /// verbatim.
    #[setting(default)]
    #[serde(default)]
    pub fork: bool,
}

/// Serde default for [`ApplyOn::new`], which is on unless the user turns it
/// off.
const fn default_true() -> bool {
    true
}

impl Default for ApplyOn {
    fn default() -> Self {
        Self {
            new: true,
            fork: false,
        }
    }
}

/// Whether to confirm before running a command-shaped label value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ConfigEnum)]
#[config(rename_all = "lowercase", serde_as_string)]
pub enum LabelRunMode {
    /// Prompt before each run.
    #[default]
    Ask,

    /// Run without prompting.
    #[variant(deprecated_aliases("unattended"))]
    Allow,

    /// Never run; the label is skipped.
    Deny,
}

impl AssignKeyValue for PartialLabelConfig {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            // An object is the full form; anything else names values, read the
            // way every list-shaped setting reads an assignment: a comma
            // separates, a JSON array is taken element-wise, and `:+=` adds to
            // what the key already names.
            "" if kv.is_json_object() => *self = kv.try_object_or_from_str(unknown)?,
            // Naming values on a rule that already has a full form lands on its
            // `value`, so `apply_on` and `run` survive the assignment.
            "" if matches!(self, Self::Object(_)) => {
                let Self::Object(object) = self else {
                    unreachable!("matched above")
                };
                object.value.assign(kv, unknown)?;
            }
            "" => *self = Self::List(assign_values(self.values(), kv)?),
            _ => {
                if let Self::Object(object) = self {
                    return object.assign(kv, unknown);
                }

                // Assigning a full-form field replaces the shorthand with the
                // full form, matching config-file layering.
                let promoted = PartialLabelObject::default();
                if let Some(object) = assign_switching_form(&promoted, kv, unknown)? {
                    *self = Self::Object(object);
                }
            }
        }

        Ok(())
    }
}

impl PartialLabelConfig {
    /// Take the values named so far, leaving none behind.
    ///
    /// A scalar counts as one value, so `:+=` adds to it rather than replacing
    /// it; the empty scalar is the unset default rather than a value to keep.
    fn values(&mut self) -> Vec<String> {
        match self {
            Self::List(values) => std::mem::take(values),
            Self::Static(value) if !value.is_empty() => vec![std::mem::take(value)],
            _ => vec![],
        }
    }
}

impl PartialLabelValue {
    /// Take the values named so far, leaving none behind.
    ///
    /// A scalar counts as one value, so `:+=` adds to it rather than replacing
    /// it; the empty scalar is the unset default rather than a value to keep.
    fn values(&mut self) -> Vec<String> {
        match self {
            Self::List(values) => std::mem::take(values),
            Self::Static(value) if !value.is_empty() => vec![std::mem::take(value)],
            _ => vec![],
        }
    }
}

/// Apply an assignment on top of the values a rule already names.
fn assign_values(mut values: Vec<String>, kv: KvAssignment) -> Result<Vec<String>, AssignError> {
    kv.try_vec_of_strings(&mut values)?;

    Ok(values)
}

impl PartialConfigDelta for PartialLabelConfig {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Object(prev), Self::Object(next)) => Self::Object(prev.delta(next)),
            (_, next) => next,
        }
    }
}

impl ToPartial for LabelConfig {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Static(value) => Self::Partial::Static(value.clone()),
            Self::List(values) => Self::Partial::List(values.clone()),
            Self::Object(object) => Self::Partial::Object(object.to_partial()),
        }
    }
}

impl std::str::FromStr for PartialLabelConfig {
    type Err = crate::BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self::Static(s.to_owned()))
    }
}

impl AssignKeyValue for PartialLabelObject {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("value") => self.value.assign(kv, unknown)?,
            _ if kv.p("apply_on") => self.apply_on.assign(kv, unknown)?,
            "run" => self.run = kv.try_some_from_str()?,
            "optional" => self.optional = kv.try_some_bool()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialLabelObject {
    fn delta(&self, next: Self) -> Self {
        Self {
            value: self.value.delta(next.value),
            apply_on: self.apply_on.delta(next.apply_on),
            run: delta_opt(self.run.as_ref(), next.run),
            optional: delta_opt(self.optional.as_ref(), next.optional),
        }
    }
}

impl FillDefaults for PartialLabelObject {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            value: self.value,
            apply_on: self.apply_on.fill_from(defaults.apply_on),
            run: self.run.or(defaults.run),
            optional: self.optional.or(defaults.optional),
        }
    }
}

impl ToPartial for LabelObject {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            value: self.value.to_partial(),
            apply_on: self.apply_on.to_partial(),
            run: partial_opt(&self.run, defaults.run),
            optional: partial_opt(&self.optional, defaults.optional),
        }
    }
}

impl AssignKeyValue for PartialLabelValue {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" if kv.is_json_object() => *self = kv.try_object_or_from_str(unknown)?,
            "" => *self = Self::List(assign_values(self.values(), kv)?),
            _ => match self {
                Self::Command(command) => command.assign(kv, unknown)?,
                // Assigning a command field replaces literal values with the
                // command form, matching config-file layering.
                Self::Static(_) | Self::List(_) => {
                    let promoted = PartialLabelCommand::default();
                    if let Some(command) = assign_switching_form(&promoted, kv, unknown)? {
                        *self = Self::Command(command);
                    }
                }
            },
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialLabelValue {
    fn delta(&self, next: Self) -> Self {
        match (self, next) {
            (Self::Command(prev), Self::Command(next)) => Self::Command(prev.delta(next)),
            (_, next) => next,
        }
    }
}

impl ToPartial for LabelValue {
    fn to_partial(&self) -> Self::Partial {
        match self {
            Self::Static(value) => Self::Partial::Static(value.clone()),
            Self::List(values) => Self::Partial::List(values.clone()),
            Self::Command(command) => Self::Partial::Command(command.to_partial()),
        }
    }
}

impl std::str::FromStr for PartialLabelValue {
    type Err = crate::BoxedError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self::Static(s.to_owned()))
    }
}

impl AssignKeyValue for PartialLabelCommand {
    fn assign(&mut self, mut kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            _ if kv.p("cmd") => self.cmd.assign(kv, unknown)?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialLabelCommand {
    fn delta(&self, next: Self) -> Self {
        Self {
            cmd: self.cmd.delta(next.cmd),
        }
    }
}

impl ToPartial for LabelCommand {
    fn to_partial(&self) -> Self::Partial {
        Self::Partial {
            cmd: self.cmd.to_partial(),
        }
    }
}

impl AssignKeyValue for PartialApplyOn {
    fn assign(&mut self, kv: KvAssignment, unknown: &mut UnknownKeys) -> AssignResult {
        match kv.key_string().as_str() {
            "" => kv.try_merge_object(self, unknown)?,
            "new" => self.new = kv.try_some_bool()?,
            "fork" => self.fork = kv.try_some_bool()?,
            _ => return missing_key(&kv, unknown),
        }

        Ok(())
    }
}

impl PartialConfigDelta for PartialApplyOn {
    fn delta(&self, next: Self) -> Self {
        Self {
            new: delta_opt(self.new.as_ref(), next.new),
            fork: delta_opt(self.fork.as_ref(), next.fork),
        }
    }
}

impl FillDefaults for PartialApplyOn {
    fn fill_from(self, defaults: Self) -> Self {
        Self {
            new: self.new.or(defaults.new),
            fork: self.fork.or(defaults.fork),
        }
    }
}

impl ToPartial for ApplyOn {
    fn to_partial(&self) -> Self::Partial {
        let defaults = Self::Partial::default();

        Self::Partial {
            new: partial_opt(&self.new, defaults.new),
            fork: partial_opt(&self.fork, defaults.fork),
        }
    }
}

#[cfg(test)]
#[path = "label_tests.rs"]
mod tests;
