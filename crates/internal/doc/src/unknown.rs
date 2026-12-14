//! The host's `config.unknown_fields` settings, for a plugin to hold its own
//! options to.
//!
//! JP names a configuration key it does not know on stderr and ignores it, and
//! `config.unknown_fields` can make such a key an error, or ignore it silently,
//! for every key or for the keys below a path.
//! A plugin's options are opaque to JP, so a plugin that reads structure out of
//! them, such as a label vocabulary, applies the same settings to the keys it
//! does not read: [`UnknownFields::from_config`] reads the settings, and
//! [`UnknownFields::check`] applies them.
//! [`UnknownFields::warnings`] words what the settings say to notify about.

use serde_json::Value;

/// What the host's `[config.unknown_fields]` section says to do with an option
/// nothing reads.
///
/// The default notifies about every such option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnknownFields {
    /// What to do with an option no entry of `overrides` covers.
    default: Action,

    /// What to do with the options at or below a path.
    ///
    /// Each path is the segments of a dot-delimited path, in which `*` stands
    /// for any one segment.
    overrides: Vec<(Vec<String>, Action)>,
}

/// What to do with an option nothing reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Action {
    /// Refuse to run, naming the option.
    Reject,

    /// Ignore the option, and tell the user about it.
    #[default]
    Notify,

    /// Ignore the option without saying so.
    Ignore,
}

impl Action {
    /// Read an action as the host writes it.
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "error" => Some(Self::Reject),
            "notify" => Some(Self::Notify),
            "ignore" => Some(Self::Ignore),
            _ => None,
        }
    }
}

impl UnknownFields {
    /// Read the settings from `config`, the whole configuration the host passed
    /// in `init`.
    ///
    /// A setting that is absent, or not in the shape JP writes it in, reads as
    /// its default.
    #[must_use]
    pub fn from_config(config: &Value) -> Self {
        let default = config
            .pointer("/config/unknown_fields/default")
            .and_then(Action::parse)
            .unwrap_or_default();

        let overrides = config
            .pointer("/config/unknown_fields/overrides")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(path, action)| {
                let path = path.split('.').map(str::to_owned).collect();

                Some((path, Action::parse(action)?))
            })
            .collect();

        Self { default, overrides }
    }

    /// Hold the options at `paths` to the settings.
    ///
    /// Each path is an option as a user writes it, such as
    /// `plugins.command.ticket.options.labels.due.type`.
    /// An option takes the action of the override covering it: one whose path
    /// names the option or a path above it.
    /// Of several, the longest path decides, then the one with more named
    /// segments, then the one written last.
    ///
    /// Returns the paths to notify the user about.
    ///
    /// # Errors
    ///
    /// Returns a message naming every option whose action is `error`.
    pub fn check(&self, paths: Vec<String>) -> Result<Vec<String>, String> {
        let mut rejected = vec![];
        let mut notify = vec![];

        for path in paths {
            match self.action_for(&path) {
                Action::Reject => rejected.push(format!("`{path}`")),
                Action::Notify => notify.push(path),
                Action::Ignore => {}
            }
        }

        if rejected.is_empty() {
            return Ok(notify);
        }

        Err(format!(
            "Unknown configuration fields: {}. Fix or remove them. To load a configuration that \
             needs them, give each one an entry in `config.unknown_fields.overrides` set to \
             `notify` or `ignore`.",
            rejected.join(", ")
        ))
    }

    /// [`Self::check`], with each option to notify the user about worded as the
    /// warning a command prints.
    ///
    /// # Errors
    ///
    /// Returns a message naming every option whose action is `error`.
    pub fn warnings(&self, paths: Vec<String>) -> Result<Vec<String>, String> {
        let ignored = self.check(paths)?;

        Ok(ignored
            .into_iter()
            .map(|path| format!("Ignoring unknown configuration field `{path}`."))
            .collect())
    }

    /// The action for the option at `path`.
    fn action_for(&self, path: &str) -> Action {
        let path: Vec<_> = path.split('.').collect();

        self.overrides
            .iter()
            .filter(|(pattern, _)| covers(pattern, &path))
            .max_by_key(|(pattern, _)| {
                let named = pattern.iter().filter(|segment| *segment != "*").count();

                (pattern.len(), named)
            })
            .map_or(self.default, |(_, action)| *action)
    }
}

/// Whether `pattern` names `path` or a path above it.
fn covers(pattern: &[String], path: &[&str]) -> bool {
    pattern.len() <= path.len()
        && pattern
            .iter()
            .zip(path)
            .all(|(expected, segment)| expected == "*" || expected == segment)
}

#[cfg(test)]
#[path = "unknown_tests.rs"]
mod tests;
