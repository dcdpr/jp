//! Whether a JSON-RPC request may reach `signal-cli`.
//!
//! [`check`] passes a request only when its method is one of [`METHODS`], every
//! parameter is one that method lists, and every target (`recipient`,
//! `groupId`) is a served chat.
//! Parameters are listed rather than refused because `signal-cli` reads a
//! parameter under several names: `groupId`, `group-id`, and their plurals
//! `groupIds` and `group-ids` all name the same targets, and `send` also takes
//! `username` and `noteToSelf` as targets.
//! A refused request never reaches `signal-cli`; [`Refusal::reply`] is the
//! JSON-RPC error to answer it with.

use serde_json::{Map, Value, json};

use crate::served::ServedChats;

/// The methods a request may call, each with the parameters it may carry.
pub const METHODS: &[(&str, &[&str])] = &[
    ("send", &[
        RECIPIENT,
        GROUP,
        "message",
        "textStyle",
        "mention",
        "quoteTimestamp",
        "quoteAuthor",
        "quoteMessage",
    ]),
    ("sendTyping", &[RECIPIENT, GROUP, "stop"]),
];

/// The parameter naming direct chats a request goes to.
const RECIPIENT: &str = "recipient";

/// The parameter naming group chats a request goes to.
const GROUP: &str = "groupId";

/// The members a request object may have.
const MEMBERS: [&str; 4] = ["jsonrpc", "id", "method", "params"];

/// JSON-RPC 2.0's error codes for a line that is not JSON, a value that is not
/// a request, an unknown method, and parameters a method does not take.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// A request that may not reach `signal-cli`, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The request's `id`, or `null` when it has none.
    pub id: Value,

    /// The request's method, when it is one of [`METHODS`].
    pub method: Option<&'static str>,

    pub reason: Reason,
}

/// Why a request was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The line is not JSON.
    NotJson,

    /// The line is not one request object with only the JSON-RPC members.
    NotRequest,

    /// The method is not one of [`METHODS`].
    UnknownMethod,

    /// `params` is not an object.
    ParamsNotObject,

    /// A parameter the method does not list.
    UnknownParameter(String),

    /// A target parameter that is not a string or a list of strings.
    InvalidTarget(&'static str),

    /// The request names no target.
    NoTarget,

    /// A target that is not a served chat.
    UnservedTarget(&'static str),
}

impl Reason {
    /// The JSON-RPC error code.
    fn code(&self) -> i64 {
        match self {
            Self::NotJson => PARSE_ERROR,
            Self::NotRequest => INVALID_REQUEST,
            Self::UnknownMethod => METHOD_NOT_FOUND,
            Self::ParamsNotObject
            | Self::UnknownParameter(_)
            | Self::InvalidTarget(_)
            | Self::NoTarget
            | Self::UnservedTarget(_) => INVALID_PARAMS,
        }
    }

    /// What was wrong, without naming a parameter the request chose.
    fn summary(&self) -> &'static str {
        match self {
            Self::NotJson => "it is not JSON",
            Self::NotRequest => "it is not a request object",
            Self::UnknownMethod => "its method is not one signal-filter forwards",
            Self::ParamsNotObject => "its params are not an object",
            Self::UnknownParameter(_) => "it has a parameter signal-filter does not forward",
            Self::InvalidTarget(_) => "a target is not a string or a list of strings",
            Self::NoTarget => "it names no target",
            Self::UnservedTarget(_) => "a target is not a served chat",
        }
    }
}

impl Refusal {
    /// The JSON-RPC error response to the refused request, as one line.
    #[must_use]
    pub fn reply(&self) -> String {
        let detail = match &self.reason {
            Reason::NotJson => "the line is not JSON".to_owned(),
            Reason::NotRequest => format!(
                "the line is not one request object with only {}",
                quoted(&MEMBERS)
            ),
            Reason::UnknownMethod => format!(
                "the method is not one signal-filter forwards: {}",
                quoted(
                    &METHODS
                        .iter()
                        .map(|(method, _)| *method)
                        .collect::<Vec<_>>()
                )
            ),
            Reason::ParamsNotObject => "`params` is not an object".to_owned(),
            Reason::UnknownParameter(name) => format!(
                "`{}` takes no `{name}` through signal-filter",
                self.method.unwrap_or_default()
            ),
            Reason::InvalidTarget(name) => {
                format!("`{name}` is not a string or a list of strings")
            }
            Reason::NoTarget => format!("the request names no `{RECIPIENT}` or `{GROUP}`"),
            Reason::UnservedTarget(name) => format!("a `{name}` is not a served chat"),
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

    /// A line for the log saying a request was refused, naming its method when
    /// it is a known one, and nothing the request carried.
    #[must_use]
    pub fn note(&self) -> String {
        let what = match self.method {
            Some(method) => format!("a `{method}` request"),
            None => "a request".to_owned(),
        };

        format!("signal-filter: refused {what}: {}", self.reason.summary())
    }
}

/// Check that the request on `line` may reach `signal-cli` serving the chats in
/// `served`.
///
/// # Errors
///
/// Returns the [`Refusal`] when the line is not one request object, names a
/// method or parameter that is not listed in [`METHODS`], has a target that is
/// not a string or list of strings, names no target, or names a target that is
/// not served.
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
        .any(|member| !MEMBERS.contains(&member.as_str()))
    {
        return Err(refuse(&id, None, Reason::NotRequest));
    }

    let method = request.get("method").and_then(Value::as_str);
    let Some((method, allowed)) = METHODS
        .iter()
        .find(|(known, _)| Some(*known) == method)
        .copied()
    else {
        return Err(refuse(&id, None, Reason::UnknownMethod));
    };

    check_params(request.get("params"), allowed, served)
        .map_err(|reason| refuse(&id, Some(method), reason))
}

/// Check that `params` is an object holding only the parameters in `allowed`,
/// and naming at least one target, every one of them served.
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

    let mut targets = 0;
    for (name, served_by) in [
        (
            RECIPIENT,
            ServedChats::serves_account as fn(&ServedChats, &str) -> bool,
        ),
        (GROUP, ServedChats::serves_group),
    ] {
        let Some(value) = params.get(name) else {
            continue;
        };
        let named = strings(value).ok_or(Reason::InvalidTarget(name))?;
        if !named.iter().all(|target| served_by(served, target)) {
            return Err(Reason::UnservedTarget(name));
        }
        targets += named.len();
    }
    if targets == 0 {
        return Err(Reason::NoTarget);
    }

    Ok(())
}

/// `value` as a list of strings: a string alone, or an array of strings.
fn strings(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::String(one) => Some(vec![one.as_str()]),
        Value::Array(many) => many.iter().map(Value::as_str).collect(),
        _ => None,
    }
}

/// `names`, each in backticks, joined by commas.
fn quoted(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
