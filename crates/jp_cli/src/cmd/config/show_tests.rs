use super::*;

/// The list marks the themes `auto` picks under the shipped defaults, read from
/// the config schema so the two cannot disagree.
#[test]
fn the_theme_list_marks_the_defaults_of_auto() {
    let defaults = PartialMarkdownConfig::default_values(&()).unwrap().unwrap();

    assert_eq!(
        list_themes(
            defaults.theme_light.as_deref(),
            defaults.theme_dark.as_deref()
        ),
        indoc::indoc! {"
            auto (default)
            github-light
            github-dark
            ansi
            base16
            base16-eighties.dark
            base16-mocha.dark
            base16-ocean.dark
            base16-ocean.light
            base16-256
            Coldark-Cold
            Coldark-Dark
            DarkNeon
            Dracula
            GitHub
            gruvbox-dark (default on a dark terminal)
            gruvbox-light (default on a light terminal)
            InspiredGitHub
            1337
            Monokai Extended
            Monokai Extended Bright
            Monokai Extended Light
            Monokai Extended Origin
            Nord
            OneHalfDark
            OneHalfLight
            Solarized (dark)
            Solarized (light)
            Sublime Snazzy
            TwoDark
            zenburn"}
    );
}
