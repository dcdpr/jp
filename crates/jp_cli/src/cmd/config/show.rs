use std::{collections::BTreeMap, iter};

use clap::{Arg, ArgAction, ArgMatches, Command};
use jp_config::{AppConfig, PartialAppConfig, style::markdown::PartialMarkdownConfig};
use jp_md::theme::all_theme_names;
use schematic::PartialConfig as _;

use crate::{Ctx, cli::CommandArgs, cmd::Output};

/// `jp config show`.
#[derive(Debug)]
pub(crate) struct Show {
    /// Print the default configuration instead.
    defaults: bool,

    /// List the syntax highlighting themes instead.
    themes: bool,
}

impl CommandArgs for Show {
    fn augment(cmd: Command) -> Command {
        cmd.arg(
            Arg::new("defaults")
                .long("defaults")
                .action(ArgAction::SetTrue)
                .help("Show the default configurations"),
        )
        .arg(
            Arg::new("themes")
                .long("themes")
                .action(ArgAction::SetTrue)
                .help("List available syntax highlighting themes"),
        )
    }

    fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        Ok(Self {
            defaults: matches.get_flag("defaults"),
            themes: matches.get_flag("themes"),
        })
    }
}

impl Show {
    pub(crate) fn run(self, ctx: &mut Ctx) -> Output {
        if self.defaults {
            ctx.printer
                .println(toml::to_string_pretty(&PartialAppConfig::default_values(
                    &(),
                )?)?);
            return Ok(());
        }

        if self.themes {
            let defaults = PartialMarkdownConfig::default_values(&())?.unwrap_or_default();
            ctx.printer.println(list_themes(
                defaults.theme_light.as_deref(),
                defaults.theme_dark.as_deref(),
            ));
            return Ok(());
        }

        ctx.printer.println(config_skeleton());
        Ok(())
    }
}

/// Build a commented TOML skeleton showing all available config keys.
fn config_skeleton() -> String {
    let fields = AppConfig::fields();

    // Group fields by their TOML section path (everything before the last
    // dot-separated component). Top-level fields have an empty section key.
    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for field in &fields {
        let (section, key) = match field.rsplit_once('.') {
            Some((s, k)) => (s.to_owned(), k.to_owned()),
            None => (String::new(), field.clone()),
        };
        sections.entry(section).or_default().push(key);
    }

    let mut out = String::new();

    for (section, keys) in &sections {
        if !out.is_empty() {
            out.push('\n');
        }

        if !section.is_empty() {
            out.push_str(&format!("[{section}]\n"));
        }

        for key in keys {
            out.push_str(&format!("# {key} =\n"));
        }
    }

    out
}

/// Build a human-readable list of available syntax highlighting themes.
///
/// `auto` leads the list, since it is the default value of
/// `style.markdown.theme`, and the themes it picks by default are marked.
fn list_themes(default_light: Option<&str>, default_dark: Option<&str>) -> String {
    let is = |default: Option<&str>, name: &str| {
        default.is_some_and(|default| default.eq_ignore_ascii_case(name))
    };

    let themes = all_theme_names().iter().map(|theme| {
        let name = theme.as_name();
        if is(default_light, name) {
            format!("{name} (default on a light terminal)")
        } else if is(default_dark, name) {
            format!("{name} (default on a dark terminal)")
        } else {
            name.to_owned()
        }
    });

    iter::once("auto (default)".to_owned())
        .chain(themes)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "show_tests.rs"]
mod tests;
