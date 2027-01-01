//! Composer draft state and request builders for comments, questions, edits,
//! replies, proposal responses, pass messages, and delegation messages, which
//! can start an automated review in place of one delegated review.
//!
//! A draft records its full request context (file, version, byte range, or
//! comment number) when the composer opens, so a draft restored from the tab's
//! `sessionStorage` after a reload submits against the original target.

use jp_review_api::{
    AnchorRequest, AnswerRequest, AutomateDefaults, AutomationRequest, Comment, DelegationRequest,
    Draft as Drafted, EditRequest, NewCommentRequest, PassRequest, ReplyRequest, SettleRequest,
};
use serde::{Deserialize, Serialize};

use crate::{
    actions,
    client::{self, Call},
};

/// A composer's contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub kind: Kind,

    /// The comment, reply, or message, in Markdown.
    #[serde(default)]
    pub body: String,

    /// The text to replace a range with, which makes a comment a suggestion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,

    /// For a dismissal: send the proposal, with the note, to the assistant all
    /// the same, for its view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share: bool,

    /// Whether a comment or edit draft is a question for the assistant to
    /// answer without editing files.
    /// Cannot be combined with a suggestion.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,

    /// Conversation ID to bind the review to on its first pass, as entered by
    /// the user.
    ///
    /// Present (`Some`) only for pass drafts on unbound reviews.
    /// An empty or whitespace-only value is omitted from the request so the
    /// server starts a new conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,

    /// For a referral: let the assistant edit files for the proposal when it
    /// agrees with it, instead of only evaluating it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,

    /// Whether the draft starts an automated review, and what that runs with.
    ///
    /// Present (`Some`) only for a draft of [`Kind::Delegate`], on a server
    /// that runs automated reviews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<Settings>,
}

/// The settings of the automated review a delegated review's draft can start,
/// as the composer holds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Whether the draft starts an automated review, under the draft's profile,
    /// in place of one delegated review.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automated: bool,

    /// The number of rounds it runs at most; `0` while the field holds no
    /// number.
    pub max_rounds: u32,

    /// Whether the assistant may escalate a comment to the reviewer.
    pub escalate: bool,
}

/// What a draft is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A new comment on `on`.
    Comment { on: Target },

    /// Edits to draft comment `number`.
    ///
    /// `excerpt` holds the anchored range text, which a suggestion replaces,
    /// and is `None` for whole-file and review-level comments.
    Edit {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        excerpt: Option<String>,
    },

    /// The reviewer's draft reply on comment `number`.
    Reply { number: u32 },

    /// The reviewer's answer to the proposal `number`, with an optional note.
    Answer { number: u32, answer: Answer },

    /// The reviewer's answer to every proposal in `numbers`, the ones the page
    /// listed, with an optional note on each.
    Settle { numbers: Vec<u32>, answer: Answer },

    /// A message beside the comments the next pass sends.
    Pass,

    /// A message to the delegate of a delegated review run under the profile
    /// `profile`, which reads as `label`; or, when the draft says so
    /// ([`Draft::automated`]), to the delegate of the first round of an
    /// automated review under that profile.
    Delegate { profile: String, label: String },
}

/// Reviewer decision for a delegated proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Stand behind the finding and send it on the next pass.
    Endorse,

    /// Send the finding on the next pass for the assistant to evaluate without
    /// editing any files, or to act on when the draft allows edits.
    Refer,

    /// Keep the proposal out of passes unless explicitly shared.
    Dismiss,
}

impl Answer {
    /// Action label used in composer headings and buttons.
    fn verb(self) -> &'static str {
        match self {
            Self::Endorse => "Endorse",
            Self::Refer => "Refer",
            Self::Dismiss => "Dismiss",
        }
    }
}

/// What a new comment is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// The review as a whole.
    Review,

    /// The whole of `path`, as `version` holds it.
    File { path: String, version: u32 },

    /// The bytes `bytes` of `path`, as `version` holds it, which hold
    /// `excerpt`.
    Range {
        path: String,
        version: u32,
        bytes: [usize; 2],
        excerpt: String,
    },
}

impl Draft {
    /// A new comment on `on`.
    #[must_use]
    pub fn comment(on: Target) -> Self {
        Self {
            kind: Kind::Comment { on },
            body: String::new(),
            replacement: None,
            share: false,
            question: false,
            conversation: None,
            edit: false,
            automation: None,
        }
    }

    /// Start a new question draft targeting `on`.
    #[must_use]
    pub fn question(on: Target) -> Self {
        Self {
            question: true,
            ..Self::comment(on)
        }
    }

    /// A new suggestion to change the range `on`, starting from the text it
    /// holds, Markdown syntax included.
    #[must_use]
    pub fn suggestion(on: Target) -> Self {
        let replacement = match &on {
            Target::Range { excerpt, .. } => Some(excerpt.clone()),
            Target::Review | Target::File { .. } => None,
        };

        Self {
            replacement,
            ..Self::comment(on)
        }
    }

    /// Changes to the draft `comment`, starting from what it says.
    #[must_use]
    pub fn edit(comment: &Comment) -> Option<Self> {
        let excerpt = comment
            .anchor
            .range
            .as_ref()
            .map(|_| comment.excerpt.clone().unwrap_or_default());

        Some(Self {
            kind: Kind::Edit {
                number: actions::number(comment)?,
                excerpt,
            },
            body: comment.body.clone(),
            replacement: comment.suggestion.clone(),
            share: false,
            question: comment.question,
            conversation: None,
            edit: false,
            automation: None,
        })
    }

    /// The reviewer's reply on `comment`, starting from its draft reply.
    #[must_use]
    pub fn reply(comment: &Comment) -> Option<Self> {
        Some(Self {
            kind: Kind::Reply {
                number: actions::number(comment)?,
            },
            body: comment
                .draft_reply
                .as_ref()
                .map_or_default(|reply| reply.body.clone()),
            replacement: None,
            share: false,
            question: false,
            conversation: None,
            edit: false,
            automation: None,
        })
    }

    /// The reviewer's `answer` to the proposal `comment`.
    #[must_use]
    pub fn answer(comment: &Comment, answer: Answer) -> Option<Self> {
        Some(Self {
            kind: Kind::Answer {
                number: actions::number(comment)?,
                answer,
            },
            body: String::new(),
            replacement: None,
            share: false,
            question: false,
            conversation: None,
            edit: false,
            automation: None,
        })
    }

    /// The reviewer's `answer` to every proposal in `numbers`.
    #[must_use]
    pub fn settle(numbers: Vec<u32>, answer: Answer) -> Self {
        Self {
            kind: Kind::Settle { numbers, answer },
            body: String::new(),
            replacement: None,
            share: false,
            question: false,
            conversation: None,
            edit: false,
            automation: None,
        }
    }

    /// Create a draft for the next pass.
    ///
    /// When `bound` is `false`, enables the conversation ID field so the pass
    /// can bind the review to an existing conversation.
    #[must_use]
    pub fn pass(bound: bool) -> Self {
        Self {
            kind: Kind::Pass,
            body: String::new(),
            replacement: None,
            share: false,
            question: false,
            conversation: (!bound).then(String::new),
            edit: false,
            automation: None,
        }
    }

    /// Return an updated copy of this draft for a bound review, or `None` if no
    /// change is needed.
    ///
    /// Removes a blank conversation ID field so the composer hides it once the
    /// review is bound.
    /// Keeps a non-empty conversation ID so the server can reject the pass if
    /// it does not match the review's bound conversation.
    #[must_use]
    pub fn once_bound(&self) -> Option<Self> {
        let blank = self.conversation.is_some() && conversation(self).is_none();

        blank.then(|| Self {
            conversation: None,
            ..self.clone()
        })
    }

    /// Return the composer heading for this draft, using `"Ask about ..."` for
    /// question drafts.
    #[must_use]
    pub fn title(&self) -> String {
        match &self.kind {
            Kind::Comment { on } if self.question => format!("Ask about {}", on.description()),
            kind => kind.title(),
        }
    }

    /// Return whether this draft can toggle the question flag (a comment or
    /// edit without a suggestion).
    #[must_use]
    pub fn can_ask(&self) -> bool {
        matches!(self.kind, Kind::Comment { .. } | Kind::Edit { .. }) && self.replacement.is_none()
    }

    /// A message for a delegated review under the profile `profile`, which
    /// reads as `label`.
    ///
    /// With `automate`, what an automated review runs with unless the draft
    /// says otherwise, the draft can start an automated review in its place; a
    /// server that runs none names none.
    #[must_use]
    pub fn delegate(profile: String, label: String, automate: Option<AutomateDefaults>) -> Self {
        Self {
            kind: Kind::Delegate { profile, label },
            body: String::new(),
            replacement: None,
            share: false,
            question: false,
            conversation: None,
            edit: false,
            automation: automate.map(|defaults| Settings {
                automated: false,
                max_rounds: defaults.max_rounds,
                escalate: defaults.escalate,
            }),
        }
    }

    /// Whether the draft starts an automated review, in place of one delegated
    /// review.
    #[must_use]
    pub fn automated(&self) -> bool {
        self.automation
            .as_ref()
            .is_some_and(|settings| settings.automated)
    }

    /// The label of the button that saves the draft.
    #[must_use]
    pub fn save(&self) -> &'static str {
        if self.automated() {
            return "Start automated review";
        }

        self.kind.save()
    }
}

impl Kind {
    /// Return the anchored range text that a suggestion can replace, or `None`
    /// if the draft does not target a range.
    #[must_use]
    pub fn excerpt(&self) -> Option<&str> {
        match self {
            Self::Comment {
                on: Target::Range { excerpt, .. },
            } => Some(excerpt),
            Self::Edit { excerpt, .. } => excerpt.as_deref(),
            Self::Comment { .. }
            | Self::Reply { .. }
            | Self::Answer { .. }
            | Self::Settle { .. }
            | Self::Pass
            | Self::Delegate { .. } => None,
        }
    }

    /// Whether a suggestion can be taken back: the API can't remove one from a
    /// draft comment, only replace it.
    #[must_use]
    pub fn can_unsuggest(&self) -> bool {
        matches!(self, Self::Comment { .. })
    }

    /// Return whether this draft can be shared with the assistant.
    ///
    /// Only dismissals have a share toggle because endorsed and referred
    /// proposals are already sent on the next pass.
    #[must_use]
    pub fn can_share(&self) -> bool {
        matches!(
            self,
            Self::Answer {
                answer: Answer::Dismiss,
                ..
            } | Self::Settle {
                answer: Answer::Dismiss,
                ..
            }
        )
    }

    /// Return whether this draft can let the assistant edit files.
    ///
    /// Only referrals have the toggle: the assistant edits for an endorsed
    /// proposal as it does for any comment, and never for a dismissed one.
    #[must_use]
    pub fn can_edit(&self) -> bool {
        matches!(
            self,
            Self::Answer {
                answer: Answer::Refer,
                ..
            } | Self::Settle {
                answer: Answer::Refer,
                ..
            }
        )
    }

    /// Return the placeholder text for the composer's body field.
    #[must_use]
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Comment { .. } | Self::Edit { .. } => "Comment, in Markdown",
            Self::Reply { .. } => "Reply, in Markdown",
            Self::Answer { answer, .. } => match answer {
                Answer::Endorse => "Optional note for the assistant (shown under the proposal)",
                Answer::Refer => {
                    "Optional note for the assistant, such as what to check (shown under the \
                     proposal)"
                }
                Answer::Dismiss => "Optional reason for dismissing (read by the delegate)",
            },
            Self::Settle { answer, .. } => match answer {
                Answer::Endorse => "Optional note for the assistant (shown under each proposal)",
                Answer::Refer => {
                    "Optional note for the assistant, such as what to check (shown under each \
                     proposal)"
                }
                Answer::Dismiss => "Optional reason for dismissing each (read by the delegate)",
            },
            Self::Pass => "A message to the assistant beside the comments (optional)",
            Self::Delegate { .. } => {
                "Optional instructions for the delegate (e.g. a section or concern to focus on)"
            }
        }
    }

    /// Return the composer heading for non-question drafts (see
    /// [`Draft::title`]).
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::Comment { on } => format!("Comment on {}", on.description()),
            Self::Edit { number, .. } => format!("Edit #{number}"),
            Self::Reply { number } => format!("Reply to #{number}"),
            Self::Answer { number, answer } => format!("{} #{number}", answer.verb()),
            Self::Settle { numbers, answer } => {
                let verb = answer.verb();
                match numbers.len() {
                    1 => format!("{verb} 1 proposal"),
                    count => format!("{verb} {count} proposals"),
                }
            }
            Self::Pass => "Send to the assistant".to_owned(),
            Self::Delegate { label, .. } => format!("Review with {label}"),
        }
    }

    /// The label of the button that saves a draft of this kind, unless the
    /// draft says otherwise ([`Draft::save`]).
    #[must_use]
    pub fn save(&self) -> &'static str {
        match self {
            Self::Comment { .. } | Self::Reply { .. } => "Save draft",
            Self::Edit { .. } => "Save",
            Self::Answer { answer, .. } => answer.verb(),
            Self::Settle {
                answer: Answer::Endorse,
                ..
            } => "Endorse all",
            Self::Settle {
                answer: Answer::Refer,
                ..
            } => "Refer all",
            Self::Settle {
                answer: Answer::Dismiss,
                ..
            } => "Dismiss all",
            Self::Pass => "Send",
            Self::Delegate { .. } => "Start",
        }
    }
}

impl Target {
    /// Format the target for a composer heading (for example, `the review`,
    /// `docs/a.md, version 2`, or `a passage of docs/a.md, version 2`).
    fn description(&self) -> String {
        match self {
            Self::Review => "the review".to_owned(),
            Self::File { path, version } => format!("{path}, version {version}"),
            Self::Range { path, version, .. } => {
                format!("a passage of {path}, version {version}")
            }
        }
    }
}

/// Return a validation error if `draft` cannot be saved yet.
///
/// Comments require a body or suggestion, questions and replies require a body,
/// an automated review at least one round, and pass messages or proposal notes
/// may be empty.
#[must_use]
pub fn problem(draft: &Draft) -> Option<&'static str> {
    let empty = draft.body.trim().is_empty();
    let no_rounds = draft
        .automation
        .as_ref()
        .is_some_and(|settings| settings.automated && settings.max_rounds == 0);
    match draft.kind {
        Kind::Delegate { .. } if no_rounds => Some("Run at least one round."),
        Kind::Comment { .. } | Kind::Edit { .. } if draft.question && empty => {
            Some("Write a question.")
        }
        Kind::Comment { .. } | Kind::Edit { .. } if empty && draft.replacement.is_none() => {
            Some("Write a comment, or suggest a change.")
        }
        Kind::Reply { .. } if empty => Some("Write a reply."),
        _ => None,
    }
}

/// The request that saves `draft` to the review `id`.
#[must_use]
pub fn call(id: &str, draft: &Draft) -> Call {
    let body = draft.body.clone();
    match &draft.kind {
        Kind::Comment { on } => {
            let suggestion = match on {
                Target::Range { .. } => suggestion(draft),
                Target::Review | Target::File { .. } => None,
            };
            Call::post(client::comments_url(id), &NewCommentRequest {
                anchor: anchor(on),
                body,
                suggestion,
                question: draft.question,
            })
        }
        // Constrain the edit to a draft comment so a draft restored after the
        // comment was submitted is rejected rather than overwriting a draft
        // reply.
        Kind::Edit { number, .. } => Call::patch(client::comment_url(id, *number), &EditRequest {
            anchor: None,
            body: Some(body),
            suggestion: suggestion(draft),
            question: Some(draft.question),
            draft: Some(Drafted::Comment),
        }),
        Kind::Reply { number } => {
            Call::post(client::replies_url(id, *number), &ReplyRequest { body })
        }
        Kind::Answer { number, answer } => {
            Call::post(client::answer_url(id, *number, *answer), &AnswerRequest {
                note: Some(body).filter(|body| !body.trim().is_empty()),
                share: draft.share && draft.kind.can_share(),
                edit: draft.edit && draft.kind.can_edit(),
            })
        }
        Kind::Settle { numbers, answer } => {
            Call::post(client::proposals_url(id, *answer), &SettleRequest {
                comments: numbers.clone(),
                note: Some(body).filter(|body| !body.trim().is_empty()),
                share: draft.share && draft.kind.can_share(),
                edit: draft.edit && draft.kind.can_edit(),
            })
        }
        Kind::Pass => Call::post(client::passes_url(id), &PassRequest {
            only: vec![],
            message: Some(body).filter(|body| !body.trim().is_empty()),
            conversation: conversation(draft).map(ToOwned::to_owned),
        }),
        Kind::Delegate { profile, .. } if draft.automated() => {
            Call::post(client::automations_url(id), &automation(draft, profile))
        }
        Kind::Delegate { profile, .. } => {
            Call::post(client::delegations_url(id), &DelegationRequest {
                profile: Some(profile.clone()),
                message: Some(body).filter(|body| !body.trim().is_empty()),
            })
        }
    }
}

/// The request that starts the automated review `draft` sets up under
/// `profile`: its settings, and the message to the delegate when one was
/// written.
fn automation(draft: &Draft, profile: &str) -> AutomationRequest {
    let settings = draft.automation.as_ref();

    AutomationRequest {
        profile: Some(profile.to_owned()),
        max_rounds: settings.map(|settings| settings.max_rounds),
        escalate: settings.map(|settings| settings.escalate),
        message: Some(draft.body.clone()).filter(|body| !body.trim().is_empty()),
    }
}

/// Return `draft.replacement`, or `None` when `draft.question` is `true`.
fn suggestion(draft: &Draft) -> Option<String> {
    draft.replacement.clone().filter(|_| !draft.question)
}

/// Return the trimmed conversation ID from `draft`, or `None` if absent or
/// blank.
fn conversation(draft: &Draft) -> Option<&str> {
    draft
        .conversation
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

/// What a request says a new comment on `on` is on.
fn anchor(on: &Target) -> Option<AnchorRequest> {
    match on {
        Target::Review => None,
        Target::File { path, version } => Some(AnchorRequest {
            version: Some(*version),
            path: Some(path.clone()),
            range: None,
            bytes: None,
        }),
        Target::Range {
            path,
            version,
            bytes,
            ..
        } => Some(AnchorRequest {
            version: Some(*version),
            path: Some(path.clone()),
            range: None,
            bytes: Some(*bytes),
        }),
    }
}

/// Return the `sessionStorage` key for review `id`'s composer draft.
#[must_use]
pub fn key(id: &str) -> String {
    format!("jp-review:composer:{id}")
}

/// Serialize `draft` as JSON for `sessionStorage`.
#[must_use]
pub fn encode(draft: &Draft) -> String {
    serde_json::to_string(draft).unwrap_or_default()
}

/// Deserialize a [`Draft`] from `sessionStorage`, returning `None` if `text` is
/// invalid or comes from an incompatible schema.
#[must_use]
pub fn decode(text: &str) -> Option<Draft> {
    serde_json::from_str(text).ok()
}

/// Serialize `draft` for `sessionStorage` when it contains user edits, or
/// return `None` when empty or unedited.
///
/// An unedited composer is not restored after a page reload.
#[must_use]
pub fn encode_edited(draft: Option<&Draft>) -> Option<String> {
    draft.filter(|draft| has_user_edits(draft)).map(encode)
}

/// Deserialize a [`Draft`] from `sessionStorage`, returning `None` if `text` is
/// invalid or the draft has no user edits.
#[must_use]
pub fn decode_edited(text: &str) -> Option<Draft> {
    decode(text).filter(has_user_edits)
}

/// Return `true` if `draft` has user edits: a non-empty body, a suggestion
/// replacement that differs from the original excerpt, or a conversation ID.
#[must_use]
pub fn has_user_edits(draft: &Draft) -> bool {
    let suggested = draft
        .replacement
        .as_deref()
        .is_some_and(|replacement| Some(replacement) != draft.kind.excerpt());

    !draft.body.trim().is_empty() || suggested || conversation(draft).is_some()
}

#[cfg(test)]
#[path = "composer_tests.rs"]
mod tests;
