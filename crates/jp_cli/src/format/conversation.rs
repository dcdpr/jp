use std::fmt;

use chrono::{DateTime, Utc};
use crossterm::style::Stylize as _;
use jp_conversation::ConversationId;
use jp_storage::validate::{StorageLocation, ValidationError};
use jp_term::table::{DetailItem, DetailList, DetailRow, Details, details};
use serde_json::json;

use super::datetime::DateTimeFmt;
use crate::load_failure::failure_json;

/// Maximum line width (in columns) for multi-column lists, regardless of
/// terminal width.
const LIST_MAX_WIDTH: usize = 120;

pub struct DetailsFmt {
    /// The ID of the conversation.
    pub id: ConversationId,

    /// A line rendered above the rows, naming the action they belong to.
    ///
    /// `None` renders the rows on their own.
    pub heading: Option<String>,

    /// The name of the assistant, if any.
    pub assistant_name: Option<String>,

    /// The conversation title.
    pub title: Option<String>,

    /// The model the conversation is configured to use, as `provider/name`.
    pub model: Option<String>,

    /// The number of events in the conversation.
    pub message_count: usize,

    /// The number of turns in the conversation.
    pub turn_count: usize,

    /// Whether the conversation is pinned.
    /// If `None`, the details are not shown.
    pub pinned: Option<bool>,

    /// Whether the conversation is local.
    /// If `None`, the details are not shown.
    pub local: Option<bool>,

    /// Whether this is the session's active conversation.
    /// If `None`, the `Last Activated` row is not shown and the `active` JSON
    /// key is `null`.
    pub active: Option<bool>,

    /// Display the timestamp of the last message in the conversation.
    pub last_message_at: Option<DateTime<Utc>>,

    /// Display the last time the conversation was activated.
    pub last_activated_at: Option<DateTime<Utc>>,

    /// Display the timestamp of conversation expiration.
    pub expires_at: Option<DateTime<Utc>>,

    /// Labels attached to the conversation, one item per value.
    pub labels: Vec<DetailItem>,

    /// Attachments associated with the conversation.
    pub attachments: Vec<DetailItem>,

    /// Names of the tools enabled in the conversation.
    pub tools: Vec<String>,

    /// Compactions applied to the conversation.
    pub compactions: Vec<DetailItem>,

    /// Validation error when the conversation cannot be loaded.
    pub status: Option<ValidationError>,

    /// Storage locations holding the conversation.
    pub locations: Vec<StorageLocation>,

    /// Pretty-print the output.
    pub pretty: bool,

    /// Width of the terminal the details are rendered on, in columns.
    ///
    /// Bounds the lists laid out in columns.
    /// `None` leaves them at their maximum width.
    pub width: Option<usize>,
}

impl DetailsFmt {
    #[must_use]
    pub fn new(id: ConversationId) -> Self {
        Self {
            id,
            heading: None,
            assistant_name: None,
            title: None,
            model: None,
            message_count: 0,
            turn_count: 0,
            pinned: None,
            local: None,
            active: None,
            last_message_at: None,
            last_activated_at: None,
            expires_at: None,
            labels: vec![],
            attachments: vec![],
            tools: vec![],
            compactions: vec![],
            status: None,
            locations: vec![],
            pretty: true,
            width: None,
        }
    }

    #[must_use]
    pub fn with_event_count(mut self, message_count: usize) -> Self {
        self.message_count = message_count;
        self
    }

    #[must_use]
    pub fn with_turn_count(mut self, turn_count: usize) -> Self {
        self.turn_count = turn_count;
        self
    }

    #[must_use]
    pub fn with_last_message_at(mut self, last_message_at: Option<DateTime<Utc>>) -> Self {
        self.last_message_at = last_message_at;
        self
    }

    #[must_use]
    pub fn with_last_activated_at(mut self, last_activated_at: Option<DateTime<Utc>>) -> Self {
        self.last_activated_at = last_activated_at;
        self
    }

    #[must_use]
    pub fn with_expires_at(mut self, expires_at: Option<DateTime<Utc>>) -> Self {
        self.expires_at = expires_at;
        self
    }

    #[must_use]
    pub fn with_labels(mut self, labels: Vec<DetailItem>) -> Self {
        self.labels = labels;
        self
    }

    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<DetailItem>) -> Self {
        self.attachments = attachments;
        self
    }

    #[must_use]
    pub fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = tools;
        self
    }

    #[must_use]
    pub fn with_compactions(mut self, compactions: Vec<DetailItem>) -> Self {
        self.compactions = compactions;
        self
    }

    #[must_use]
    pub fn with_status(mut self, status: Option<ValidationError>) -> Self {
        self.status = status;
        self
    }

    #[must_use]
    pub fn with_locations(mut self, locations: Vec<StorageLocation>) -> Self {
        self.locations = locations;
        self
    }

    #[must_use]
    pub fn with_title(mut self, title: Option<impl Into<String>>) -> Self {
        self.title = title.map(Into::into);
        self
    }

    #[must_use]
    pub fn with_model(mut self, model: Option<impl Into<String>>) -> Self {
        self.model = model.map(Into::into);
        self
    }

    /// Set the line rendered above the rows.
    #[must_use]
    pub fn with_heading(mut self, heading: impl Into<String>) -> Self {
        self.heading = Some(heading.into());
        self
    }

    #[must_use]
    pub fn with_pinned_flag(self, pinned: bool) -> Self {
        Self {
            pinned: Some(pinned),
            ..self
        }
    }

    #[must_use]
    pub fn with_local_flag(self, local: bool) -> Self {
        Self {
            local: Some(local),
            ..self
        }
    }

    /// Record whether this conversation is the session's active one.
    ///
    /// `active_conversation` is the conversation the session has activated, or
    /// `None` when there is no session or it has activated nothing.
    /// The comparison against this conversation's ID happens here, so a caller
    /// passes the session's answer through unchanged.
    #[must_use]
    pub fn with_active_conversation(self, active_conversation: Option<ConversationId>) -> Self {
        Self {
            active: Some(active_conversation == Some(self.id)),
            ..self
        }
    }

    /// Use color in the output.
    #[must_use]
    pub fn with_pretty_printing(self, pretty: bool) -> Self {
        Self { pretty, ..self }
    }

    /// Set the width of the terminal the [`Display`] form is written to, in
    /// columns, or `None` when it is unknown.
    ///
    /// [`Display`]: fmt::Display
    #[must_use]
    pub fn with_width(self, width: Option<usize>) -> Self {
        Self { width, ..self }
    }

    /// The line rendered above the rows, if any.
    #[must_use]
    pub fn heading(&self) -> Option<&str> {
        self.heading.as_deref()
    }

    /// The stable machine-readable payload for `jp c show`.
    ///
    /// Keys are a fixed contract, deliberately decoupled from the display
    /// labels in [`Self::rows`]: labels can be reworded freely, these keys
    /// cannot change without breaking consumers.
    /// Fields the display hides stay present here — counts as `0`, unqueried
    /// flags as `null` — so consumers can rely on key presence.
    /// Timestamps are RFC 3339 in UTC; the display's derived forms ("Currently
    /// Active", "On Deactivation") are projections of `active`,
    /// `last_activated_at`, and `expires_at`.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        json!({
            "id": self.id.to_string(),
            "title": self.title,
            "assistant": self.assistant_name,
            "model": self.model,
            "active": self.active,
            "pinned": self.pinned,
            "local": self.local,
            "events": self.message_count,
            "turns": self.turn_count,
            "last_message_at": self.last_message_at,
            "last_activated_at": self.last_activated_at,
            "expires_at": self.expires_at,
            "attachments": self
                .attachments
                .iter()
                .map(|item| item.json.clone())
                .collect::<Vec<_>>(),
            "tools": self.tools,
            "compactions": self
                .compactions
                .iter()
                .map(|item| item.json.clone())
                .collect::<Vec<_>>(),
            "status": match &self.status {
                Some(error) => failure_json(error),
                None => serde_json::Value::Null,
            },
            "locations": self.locations,
        })
    }

    /// Return the named fields of the conversation details view.
    ///
    /// Always [`Details::Fields`]: every row is a named property, so the JSON
    /// form is an object whether or not the optional rows are present.
    #[must_use]
    pub fn rows(&self) -> Details {
        Details::Fields(self.fields())
    }

    fn fields(&self) -> Vec<DetailRow> {
        let mut rows = vec![];

        rows.push(self.scalar("ID", self.id.to_string()));

        if let Some(title) = self.title.clone() {
            rows.push(self.scalar("Title", title));
        }

        if let Some(error) = &self.status {
            rows.push(self.scalar("Status", format!("unable to load: {error}")));
        }

        if let Some(name) = self.assistant_name.clone() {
            rows.push(self.scalar("Assistant", name));
        }

        if let Some(model) = self.model.clone() {
            rows.push(self.scalar("Model", model));
        }

        if self.message_count > 0 {
            rows.push(self.scalar("Events", self.message_count.to_string()));
        }

        if self.turn_count > 0 {
            rows.push(self.scalar("Turns", self.turn_count.to_string()));
        }

        if let Some(last_message_at) = self.last_message_at {
            rows.push(self.scalar(
                "Latest Message",
                DateTimeFmt::new(last_message_at).to_string(),
            ));
        }

        if let Some(active) = self.active {
            let value = if active && self.pretty {
                "Currently Active".green().bold().to_string()
            } else if active {
                "Currently Active".to_owned()
            } else if let Some(last_activated_at) = self.last_activated_at {
                DateTimeFmt::new(last_activated_at).to_string()
            } else {
                "Unknown".to_owned()
            };
            rows.push(self.scalar("Last Activated", value));
        }

        if let Some(expires_at) = self.expires_at {
            let value = if expires_at < Utc::now() {
                "On Deactivation".to_string()
            } else {
                DateTimeFmt::new(expires_at).to_string()
            };
            rows.push(self.scalar("Expires In", value));
        }

        if let Some(pinned) = self.pinned {
            let value = if pinned && self.pretty {
                "Yes".bold().blue().to_string()
            } else if pinned {
                "Yes".to_owned()
            } else {
                "No".to_owned()
            };
            rows.push(self.scalar("Pinned", value));
        }

        if let Some(local) = self.local {
            let value = if local && self.pretty {
                "Yes".bold().yellow().to_string()
            } else if local {
                "Yes".to_owned()
            } else {
                "No".to_owned()
            };
            rows.push(self.scalar("Local", value));
        }

        if !self.labels.is_empty() {
            rows.push(DetailRow::list(
                self.styled_label("Labels"),
                DetailList::new(self.labels.clone()).in_columns(LIST_MAX_WIDTH),
            ));
        }

        if !self.attachments.is_empty() {
            rows.push(DetailRow::list(
                self.styled_label("Attachments"),
                self.attachments.clone(),
            ));
        }

        if !self.tools.is_empty() {
            let items = self.tools.iter().map(DetailItem::plain).collect();
            rows.push(DetailRow::list(
                self.styled_label("Tools"),
                DetailList::new(items).in_columns(LIST_MAX_WIDTH),
            ));
        }

        // Numbered: `jp conversation compact --reset` selects compactions by
        // these numbers.
        if !self.compactions.is_empty() {
            rows.push(DetailRow::list(
                self.styled_label("Compactions"),
                DetailList::new(self.compactions.clone()).numbered(),
            ));
        }

        if !self.locations.is_empty() {
            let items: Vec<_> = self
                .locations
                .iter()
                .map(|location| DetailItem::new(location.as_str(), location.as_str().into()))
                .collect();
            rows.push(DetailRow::list(self.styled_label("Locations"), items));
        }

        rows
    }

    /// Bold the label when pretty-printing is enabled.
    fn styled_label(&self, label: &str) -> String {
        if self.pretty {
            label.bold().to_string()
        } else {
            label.to_owned()
        }
    }

    fn scalar(&self, label: &str, value: String) -> DetailRow {
        DetailRow::scalar(self.styled_label(label), value)
    }
}

impl fmt::Display for DetailsFmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", details(self.heading(), self.rows(), self.width))
    }
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;
