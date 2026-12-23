//! Evaluation of the host's `config.unknown_fields` settings for plugins.
//!
//! Because plugin `options` are opaque to JP, plugins that parse structured
//! data from them (such as a label vocabulary) apply the host's
//! `config.unknown_fields` settings to unrecognized keys themselves:
//! [`UnknownFields::from_config`] reads the settings, [`UnknownFields::check`]
//! evaluates unknown option paths, and [`UnknownFields::warnings`] formats
//! notices for notified paths.

use serde_json::Value;

/// Parsed `[config.unknown_fields]` settings from the host configuration.
///
/// Defaults to notifying on every unknown option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnknownFields {
    /// Action for unknown options not matched by `overrides`.
    default: Action,

    /// Per-path actions for unknown options.
    ///
    /// Each path is split into dot-delimited segments, where `*` matches any
    /// single segment.
    overrides: Vec<(Vec<String>, Action)>,
}

/// Action to take for an unrecognized plugin option.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Action {
    /// Fail the command and list the option.
    Reject,

    /// Ignore the option and warn on stderr.
    #[default]
    Notify,

    /// Ignore the option silently.
    Ignore,
}

impl Action {
    /// Parse an action string (`error`, `notify`, or `ignore`).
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
    /// Parse `config.unknown_fields` from the full host configuration passed in
    /// `init`.
    ///
    /// Missing or malformed settings fall back to their defaults.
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

    /// Evaluate unknown option `paths` against these settings.
    ///
    /// Each path is a full dotted config path such as
    /// `plugins.command.ticket.options.labels.due.type`.
    /// Matching overrides cover the named path and all paths beneath it.
    /// When multiple overrides match, the longest path wins, then the one with
    /// more named segments, then the later entry.
    ///
    /// Returns the paths that should be reported as warnings.
    ///
    /// # Errors
    ///
    /// Returns an error message listing every option whose action is `error`.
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

    /// Evaluate `paths` and format each notified option as a warning line.
    ///
    /// # Errors
    ///
    /// Returns an error message listing every option whose action is `error`.
    pub fn warnings(&self, paths: Vec<String>) -> Result<Vec<String>, String> {
        let ignored = self.check(paths)?;

        Ok(ignored
            .into_iter()
            .map(|path| format!("Ignoring unknown configuration field `{path}`."))
            .collect())
    }

    /// Return the configured action for the option at `path`.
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

/// Return `true` if `pattern` matches `path` or an ancestor of `path`.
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
