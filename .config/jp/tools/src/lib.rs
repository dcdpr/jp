#![allow(clippy::print_stdout, clippy::print_stderr)]

mod bash;
mod cargo;
mod code;
mod debug_app;
mod debug_jp;
mod fs;
mod git;
mod github;
mod ios;
mod markdown;
mod plan;
mod swift;
mod unix;
mod util;
mod web;

use std::fmt::Display;

use jp_tool::Context;
use serde::Serialize;
use serde_json::{Map, Value};

type Error = Box<dyn std::error::Error + Send + Sync + 'static>;
type Result<T> = std::result::Result<T, Error>;

pub async fn run(ctx: Context, t: Tool) -> util::ToolResult {
    match t.name.as_str() {
        s if s.starts_with("cargo_") => cargo::run(ctx, t).await,
        s if s.starts_with("github_") => github::run(ctx, t).await,
        s if s.starts_with("fs_") => fs::run(ctx, t).await,
        s if s.starts_with("debug_app_") => debug_app::run(ctx, t).await,
        s if s.starts_with("debug_jp_") => debug_jp::run(ctx, t).await,
        s if s.starts_with("web_") => web::run(ctx, t).await,
        s if s.starts_with("git_") => git::run(ctx, t).await,
        s if s.starts_with("swift_") => swift::run(ctx, t).await,
        s if s.starts_with("code_") => code::run(ctx, t),
        s if s.starts_with("markdown_") => markdown::run(ctx, t),
        s if s.starts_with("unix_") => unix::run(ctx, t),
        s if s.starts_with("ios_") => ios::run(ctx, t).await,
        "bash" => bash::run(ctx, t),
        "plan" => plan::run(ctx, t),
        _ => util::unknown_tool(t),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct Tool {
    pub name: String,
    pub arguments: Map<String, Value>,
    #[serde(default)]
    pub answers: Map<String, Value>,
    #[serde(default)]
    pub options: Map<String, Value>,
}

impl Tool {
    fn req<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<T> {
        self.arguments
            .get(key)
            .cloned()
            .ok_or(format!("Missing argument '{key}' for tool '{}'", self.name))
            .and_then(|v| {
                serde_json::from_value(v).map_err(|error| {
                    format!(
                        "Unable to parse argument '{key}' for tool '{}': {error}",
                        self.name
                    )
                })
            })
            .map_err(Into::into)
    }

    fn opt<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.arguments.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => self.req(key).map(Some),
        }
    }

    /// Read an optional argument, treating an empty string (`""`) or empty
    /// array (`[]`) as omitted.
    ///
    /// Absent, `null`, `""`, and `[]` all return `None`.
    fn opt_or_empty<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.arguments.get(key) {
            Some(Value::String(value)) if value.is_empty() => Ok(None),
            Some(Value::Array(values)) if values.is_empty() => Ok(None),
            _ => self.opt(key),
        }
    }

    /// Read a typed value from the options map, returning a default if the key
    /// is missing or the value can't be deserialized to `T`.
    fn option_or<T: serde::de::DeserializeOwned>(&self, key: &str, default: T) -> T {
        self.options
            .get(key)
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or(default)
    }
}

fn to_xml<T: serde::Serialize>(value: T) -> Result<String> {
    to_xml_with_root(&value, "").or_else(|_| to_xml_with_root(&value, "result"))
}

fn to_xml_with_root<T: serde::Serialize>(value: &T, root: &str) -> Result<String> {
    let root = if root.is_empty() { None } else { Some(root) };
    let mut buffer = String::new();
    let mut serializer = quick_xml::se::Serializer::with_root(&mut buffer, root)?;
    serializer.indent(' ', 2);
    value
        .serialize(serializer)
        .map_err(|e| format!("Unable to serialize XML: {e}"))?;

    Ok(format!("```xml\n{buffer}\n```"))
}

/// Serializes a struct into an LLM-friendly XML format.
pub fn to_simple_xml<T: Serialize>(data: &T) -> Result<String> {
    util::xml::to_simple_xml_with_root(data, "root")
}

pub fn to_simple_xml_with_root<T: Serialize>(data: &T, root: &str) -> Result<String> {
    util::xml::to_simple_xml_with_root(data, root)
}

/// Renders a sequence as a bulleted list wrapped in `<root>` tags.
pub fn to_list_with_root<I>(items: I, root: &str) -> String
where
    I: IntoIterator,
    I::Item: Display,
{
    util::xml::to_list_with_root(items, root)
}

#[cfg(test)]
#[path = "lib/tests.rs"]
mod tests;
