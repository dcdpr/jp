use ignore::gitignore::Gitignore;
use jp_process::SystemProcessRunner;
use revision::Revision;
use utils::suppress_matcher;

use crate::{
    Context, Tool,
    git::env_from_options,
    util::{OneOrMany, ToolResult, error},
};

mod create_file;
mod delete_file;
mod grep_files;
mod list_files;
mod modify_file;
mod move_file;
mod read_file;
mod revision;
pub(crate) mod utils;

use create_file::fs_create_file;
use delete_file::fs_delete_file;
use grep_files::{fs_grep_files, fs_grep_files_at};
use list_files::{fs_list_files, fs_list_files_at};
use modify_file::fs_modify_file;
pub(crate) use modify_file::{Change, write_changes};
use move_file::fs_move_file;
use read_file::{fs_read_file, fs_read_file_at};

/// Error message returned when `revision` is passed while
/// `options.allow_revision` is disabled.
///
/// The `revision` parameter stays in the tool's declared schema regardless of
/// configuration, so callers may still pass it.
const REVISION_DISABLED: &str = "Reading at a revision is disabled for this tool. Retry without \
                                 `revision`, or ask the user to set `options.allow_revision = \
                                 true` in the tool's configuration.";

pub async fn run(ctx: Context, t: Tool) -> ToolResult {
    // Paths these tools may read but never return. Honored by the tools that exist
    // to hand file contents or paths back; the write tools return confirmations
    // rather than content, and what they may touch is the access policy's
    // question.
    //
    // Parsed strictly rather than through `option_or`: a disclosure control that
    // falls back to "suppress nothing" when its configuration is malformed hands
    // over the very paths it was told to hold back, and does it silently.
    let patterns: Vec<String> = match t.options.get("suppress") {
        None => vec![],
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| format!("Invalid `suppress` option for tool '{}': {error}", t.name))?,
    };
    let suppress = suppress_matcher(&ctx.root, &patterns)?;

    let name = t.name.trim_start_matches("fs_");
    // Treat an empty or whitespace-only `revision` as omitted, reading the
    // working tree instead. Models occasionally pass `""` for unused optional
    // parameters.
    if matches!(
        name,
        "list_files" | "read_file" | "grep_files" | "grep_user_docs"
    ) && let Some(revision) = t
        .opt::<String>("revision")?
        .filter(|revision| !revision.trim().is_empty())
    {
        if !t.option_or("allow_revision", false) {
            return error(REVISION_DISABLED);
        }

        let env = env_from_options(&t.options);
        let revision = match Revision::resolve(&ctx.root, &revision, &SystemProcessRunner, &env)? {
            Ok(revision) => revision,
            Err(message) => return error(message),
        };

        return run_at(&ctx, &t, &suppress, &revision);
    }

    match name {
        "list_files" => fs_list_files(
            &ctx.root,
            ctx.access.as_ref(),
            t.opt("prefixes")?,
            t.opt("extensions")?,
            &suppress,
        )
        .await
        .map(|files| files.render())
        .map(Into::into),

        "read_file" => {
            fs_read_file(
                &ctx,
                &suppress,
                t.req("path")?,
                t.opt("start_line")?,
                t.opt("end_line")?,
                t.opt("ranges")?,
            )
            .await
        }

        "grep_files" => fs_grep_files(
            &ctx.root,
            ctx.access.as_ref(),
            t.req("pattern")?,
            t.opt("context")?,
            t.opt("paths")?,
            None,
            &suppress,
        )
        .await
        .map(Into::into),

        // Scope to the docs tree and restrict to markdown sources. The
        // `.ignore` whitelist already prunes the rendered `.vitepress/dist`
        // and `cache` output; the extension filter additionally drops the
        // vitepress build config and theme (`.mts`, `.vue`, `.css`, ...),
        // leaving only the documentation prose.
        "grep_user_docs" => fs_grep_files(
            &ctx.root,
            ctx.access.as_ref(),
            t.req("pattern")?,
            t.opt("context")?,
            Some(vec!["docs".to_owned()].into()),
            Some(vec!["md".to_owned()].into()),
            &suppress,
        )
        .await
        .map(Into::into),

        "create_file" => fs_create_file(ctx, &t.answers, t.req("path")?, t.opt("content")?).await,

        "delete_file" => {
            fs_delete_file(&ctx.root, ctx.access.as_ref(), &t.answers, t.req("path")?).await
        }

        "move_file" => {
            fs_move_file(
                &ctx.root,
                ctx.access.as_ref(),
                &t.answers,
                t.req("source")?,
                t.req("target")?,
            )
            .await
        }

        "modify_file" => {
            fs_modify_file(
                ctx,
                &t.answers,
                &t.options,
                t.opt("path")?,
                t.req::<OneOrMany<_>>("patterns")?.into_vec(),
                t.opt("replace_using_regex")?.unwrap_or(false),
                t.opt("replace_all")?.unwrap_or(true),
                t.opt("case_sensitive")?.unwrap_or(true),
            )
            .await
        }

        _ => Err(format!("Unknown tool '{}'", t.name).into()),
    }
}

/// Run a read tool against the files tracked at `revision` instead of the
/// working tree.
fn run_at(ctx: &Context, t: &Tool, suppress: &Gitignore, revision: &Revision<'_>) -> ToolResult {
    let access = ctx.access.as_ref();

    match t.name.trim_start_matches("fs_") {
        "list_files" => fs_list_files_at(
            revision,
            access,
            t.opt("prefixes")?,
            t.opt::<OneOrMany<String>>("extensions")?.as_ref(),
            suppress,
        )
        .map(|files| files.render().into()),

        "read_file" => fs_read_file_at(
            revision,
            access,
            suppress,
            &t.req::<String>("path")?,
            t.opt("start_line")?,
            t.opt("end_line")?,
            t.opt("ranges")?,
        ),

        "grep_files" => fs_grep_files_at(
            revision,
            access,
            t.req("pattern")?,
            t.opt("context")?,
            t.opt("paths")?,
            None,
            suppress,
        )
        .map(Into::into),

        // Same scope as the working-tree `grep_user_docs` in `run`.
        "grep_user_docs" => fs_grep_files_at(
            revision,
            access,
            t.req("pattern")?,
            t.opt("context")?,
            Some(vec!["docs".to_owned()].into()),
            Some(&vec!["md".to_owned()].into()),
            suppress,
        )
        .map(Into::into),

        _ => Err(format!("Tool '{}' cannot read at a revision", t.name).into()),
    }
}

#[cfg(test)]
#[path = "fs_tests.rs"]
mod tests;
