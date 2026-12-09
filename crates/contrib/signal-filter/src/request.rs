//! Validates outbound JSON-RPC requests before forwarding them to `signal-cli`.
//!
//! [`check`] allows a request only when its method is in [`ALLOWED_METHODS`],
//! every parameter is allowed for that method, every target (`recipient` or
//! `groupId`) belongs to a served chat, and every attachment is inline data.
//! Parameters are allowlisted rather than denylisted because `signal-cli`
//! accepts targets under multiple aliases (`groupId`, `group-id`, `groupIds`,
//! `group-ids`, `username`, and `noteToSelf`).
//! Attachments are accepted only as base64 `data:` URIs, never as file paths,
//! so a forwarded request cannot make `signal-cli` read a file.
//! Refused requests never reach `signal-cli`; [`Refusal::error_response`]
//! builds the JSON-RPC error response to return to the caller.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};

use crate::served::ServedChats;

/// Allowed JSON-RPC methods and the parameters permitted for each method.
pub const ALLOWED_METHODS: &[(&str, &[&str])] = &[
    ("send", &[
        RECIPIENT_PARAM,
        GROUP_PARAM,
        ATTACHMENTS_PARAM,
        "message",
        "textStyle",
        "mention",
        "quoteTimestamp",
        "quoteAuthor",
        "quoteMessage",
    ]),
    ("sendTyping", &[RECIPIENT_PARAM, GROUP_PARAM, "stop"]),
    ("sendPollCreate", &[
        RECIPIENT_PARAM,
        GROUP_PARAM,
        "question",
        "options",
        "noMulti",
    ]),
    ("sendPollVote", &[
        RECIPIENT_PARAM,
        GROUP_PARAM,
        "pollAuthor",
        "pollTimestamp",
        "options",
        "voteCount",
    ]),
    ("sendPollTerminate", &[
        RECIPIENT_PARAM,
        GROUP_PARAM,
        "pollTimestamp",
    ]),
];

/// Parameter name for direct chat recipients.
const RECIPIENT_PARAM: &str = "recipient";

/// Parameter name for group chat targets.
const GROUP_PARAM: &str = "groupId";

/// Parameter name for attachments sent with a message.
const ATTACHMENTS_PARAM: &str = "attachments";

/// Top-level fields allowed on a JSON-RPC request object.
const ALLOWED_MEMBERS: [&str; 4] = ["jsonrpc", "id", "method", "params"];

/// Standard JSON-RPC 2.0 error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// A rejected JSON-RPC request and the reason it was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The request's `id`, or `null` when absent.
    pub id: Value,

    /// The request's method, if it is in [`ALLOWED_METHODS`].
    pub method: Option<&'static str>,

    pub reason: Reason,
}

/// Why a JSON-RPC request was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The line is not valid JSON.
    NotJson,

    /// The JSON value is not a request object with only [`ALLOWED_MEMBERS`].
    NotRequest,

    /// The method is not in [`ALLOWED_METHODS`].
    UnknownMethod,

    /// `params` is not a JSON object.
    ParamsNotObject,

    /// A parameter is not in the method's allowlist.
    UnknownParameter(String),

    /// A target parameter is not a string or an array of strings.
    InvalidTarget(&'static str),

    /// The request specifies no target.
    NoTarget,

    /// At least one target is not a served chat.
    UnservedTarget(&'static str),

    /// `attachments` is not an array of base64 `data:` URIs.
    InvalidAttachment,
}

impl Reason {
    fn code(&self) -> i64 {
        match self {
            Self::NotJson => PARSE_ERROR,
            Self::NotRequest => INVALID_REQUEST,
            Self::UnknownMethod => METHOD_NOT_FOUND,
            Self::ParamsNotObject
            | Self::UnknownParameter(_)
            | Self::InvalidTarget(_)
            | Self::NoTarget
            | Self::UnservedTarget(_)
            | Self::InvalidAttachment => INVALID_PARAMS,
        }
    }

    /// Short description safe for stderr logs (omits request-supplied values).
    fn summary(&self) -> &'static str {
        match self {
            Self::NotJson => "invalid JSON",
            Self::NotRequest => "not a JSON-RPC request object",
            Self::UnknownMethod => "unsupported method",
            Self::ParamsNotObject => "`params` is not a JSON object",
            Self::UnknownParameter(_) => "unsupported parameter",
            Self::InvalidTarget(_) => "target must be a string or array of strings",
            Self::NoTarget => "missing target",
            Self::UnservedTarget(_) => "target is not a served chat",
            Self::InvalidAttachment => "attachment must be a base64 data URI",
        }
    }
}

impl Refusal {
    /// Builds the single-line JSON-RPC error response for this refusal.
    #[must_use]
    pub fn error_response(&self) -> String {
        let detail = match &self.reason {
            Reason::NotJson => "invalid JSON".to_owned(),
            Reason::NotRequest => format!(
                "request must be a JSON object with only {}",
                format_quoted_list(&ALLOWED_MEMBERS)
            ),
            Reason::UnknownMethod => format!(
                "unsupported method; allowed methods are {}",
                format_quoted_list(
                    &ALLOWED_METHODS
                        .iter()
                        .map(|(method, _)| *method)
                        .collect::<Vec<_>>()
                )
            ),
            Reason::ParamsNotObject => "`params` must be a JSON object".to_owned(),
            Reason::UnknownParameter(name) => format!(
                "unsupported parameter `{name}` for `{}`",
                self.method.unwrap_or_default()
            ),
            Reason::InvalidTarget(name) => {
                format!("`{name}` must be a string or array of strings")
            }
            Reason::NoTarget => {
                format!("request must specify at least one `{RECIPIENT_PARAM}` or `{GROUP_PARAM}`")
            }
            Reason::UnservedTarget(name) => format!("`{name}` contains an unserved chat"),
            Reason::InvalidAttachment => format!(
                "`{ATTACHMENTS_PARAM}` must be an array of \
                 `data:<type>/<subtype>[;filename=<name>];base64,<data>` URIs"
            ),
        };

        json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "error": {
                "code": self.reason.code(),
                "message": format!("signal-filter refused the request: {detail}"),
            },
        })
        .to_string()
    }

    /// Formats the stderr log line for this refusal, including the method name
    /// only when it is in [`ALLOWED_METHODS`] and omitting all request values.
    #[must_use]
    pub fn log_line(&self) -> String {
        let subject = match self.method {
            Some(method) => format!("`{method}` request"),
            None => "request".to_owned(),
        };

        format!(
            "signal-filter: refused {subject}: {}",
            self.reason.summary()
        )
    }
}

/// Validates that the JSON-RPC request on `line` may be forwarded to
/// `signal-cli` for the chats in `served`.
///
/// # Errors
///
/// Returns a [`Refusal`] if the line is not a valid request object, uses a
/// method or parameter outside [`ALLOWED_METHODS`], has a malformed target
/// parameter, specifies no target, targets an unserved chat, or has an
/// attachment that is not a base64 `data:` URI.
pub fn check(line: &str, served: &ServedChats) -> Result<(), Refusal> {
    let refuse = |id: &Value, method, reason| Refusal {
        id: id.clone(),
        method,
        reason,
    };

    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Err(refuse(&Value::Null, None, Reason::NotJson));
    };
    let Value::Object(request) = value else {
        return Err(refuse(&Value::Null, None, Reason::NotRequest));
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    if request
        .keys()
        .any(|member| !ALLOWED_MEMBERS.contains(&member.as_str()))
    {
        return Err(refuse(&id, None, Reason::NotRequest));
    }

    let method = request.get("method").and_then(Value::as_str);
    let Some((method, allowed)) = ALLOWED_METHODS
        .iter()
        .find(|(known, _)| Some(*known) == method)
        .copied()
    else {
        return Err(refuse(&id, None, Reason::UnknownMethod));
    };

    check_params(request.get("params"), allowed, served)
        .map_err(|reason| refuse(&id, Some(method), reason))
}

/// Validates that `params` is a JSON object containing only `allowed`
/// parameters, at least one served chat target, and only inline attachments.
fn check_params(
    params: Option<&Value>,
    allowed: &[&str],
    served: &ServedChats,
) -> Result<(), Reason> {
    let empty = Map::new();
    let params = match params {
        None => &empty,
        Some(Value::Object(params)) => params,
        Some(_) => return Err(Reason::ParamsNotObject),
    };
    if let Some(name) = params.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(Reason::UnknownParameter(name.clone()));
    }

    let mut target_count = 0;
    for (name, served_by) in [
        (
            RECIPIENT_PARAM,
            ServedChats::serves_account as fn(&ServedChats, &str) -> bool,
        ),
        (GROUP_PARAM, ServedChats::serves_group),
    ] {
        let Some(value) = params.get(name) else {
            continue;
        };
        let targets = parse_string_list(value).ok_or(Reason::InvalidTarget(name))?;
        if !targets.iter().all(|target| served_by(served, target)) {
            return Err(Reason::UnservedTarget(name));
        }
        target_count += targets.len();
    }
    if target_count == 0 {
        return Err(Reason::NoTarget);
    }

    // `signal-cli` accepts a single string only under the singular `attachment`
    // alias (which is not allowlisted); `attachments` must be an array.
    if let Some(value) = params.get(ATTACHMENTS_PARAM) {
        let Value::Array(attachments) = value else {
            return Err(Reason::InvalidAttachment);
        };
        if !attachments
            .iter()
            .all(|uri| uri.as_str().is_some_and(is_base64_data_uri))
        {
            return Err(Reason::InvalidAttachment);
        }
    }

    Ok(())
}

/// Returns whether `uri` is
/// `data:<type>/<subtype>[;filename=<name>];base64,<data>` with a non-empty,
/// padded standard base64 payload.
///
/// Accepts only the subset of RFC 2397 that `signal-cli` parses as inline data.
fn is_base64_data_uri(uri: &str) -> bool {
    // Up to `signal-cli` 0.14.8, an unparseable `data:` value falls back to
    // being opened as a file path, so validate the full grammar rather than
    // just the `data:` prefix.
    let Some((header, payload)) = uri
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(','))
    else {
        return false;
    };
    let Some(header) = header.strip_suffix(";base64") else {
        return false;
    };
    let (media_type, filename) = match header.split_once(';') {
        None => (header, None),
        Some((media_type, parameter)) => {
            let Some(filename) = parameter.strip_prefix("filename=") else {
                return false;
            };
            (media_type, Some(filename))
        }
    };

    is_media_type(media_type)
        && filename.is_none_or(is_filename)
        && !payload.is_empty()
        && STANDARD.decode(payload).is_ok()
}

/// Returns whether `value` is a `<type>/<subtype>` media type where each part
/// is a non-empty sequence of ASCII letters, digits, `-`, `+`, or `.`.
fn is_media_type(value: &str) -> bool {
    let is_token = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
    };

    value
        .split_once('/')
        .is_some_and(|(type_, subtype)| is_token(type_) && is_token(subtype))
}

/// Returns whether `value` is a non-empty `filename` parameter value.
///
/// Rejects `;`, `,`, and `=` (which alter how `signal-cli` splits the URI),
/// control characters (which terminate its match early), and a `%` not followed
/// by two hex digits (which `signal-cli` fails to percent-decode).
fn is_filename(value: &str) -> bool {
    /// Hex digits that follow `%` in a percent-escape.
    const ESCAPE_DIGITS: usize = 2;

    let bytes = value.as_bytes();
    let escapes_are_valid = bytes.iter().enumerate().all(|(index, &byte)| {
        byte != b'%'
            || bytes
                .get(index + 1..=index + ESCAPE_DIGITS)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    });

    !value.is_empty()
        && escapes_are_valid
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, ';' | ',' | '='))
}

/// Extracts a single string or an array of strings from `value`.
fn parse_string_list(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::String(one) => Some(vec![one.as_str()]),
        Value::Array(many) => many.iter().map(Value::as_str).collect(),
        _ => None,
    }
}

/// Formats `names` in backticks, separated by commas.
fn format_quoted_list(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
