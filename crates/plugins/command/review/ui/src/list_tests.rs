use pretty_assertions::assert_eq;

use super::*;

#[test]
fn selected_checkout_drops_removed_checkouts() {
    let listed = |key: &str, here: bool| ListedCheckout {
        key: key.to_owned(),
        name: "a checkout".to_owned(),
        here,
    };
    let checkouts = [
        listed("3fa9c1d27b604e18", true),
        listed("b81e07c45a92df36", false),
    ];

    assert_eq!(selected_checkout(&checkouts, None), None);
    assert_eq!(
        selected_checkout(&checkouts, Some("b81e07c45a92df36")).as_deref(),
        Some("b81e07c45a92df36")
    );
    assert_eq!(
        selected_checkout(&checkouts[..1], Some("b81e07c45a92df36")),
        None
    );
}

#[test]
fn the_files_are_read_one_per_line_or_comma() {
    assert_eq!(paths(" docs/a.md\n\ndocs/b.md, docs/c.md ,"), [
        "docs/a.md",
        "docs/b.md",
        "docs/c.md"
    ]);
    assert_eq!(paths("  \n"), Vec::<String>::new());
}
