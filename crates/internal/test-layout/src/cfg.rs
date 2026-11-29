//! Classify `cfg` and test attributes.

use syn::{Attribute, Macro, Meta, MetaList, Token, punctuated::Punctuated};

/// How a `cfg` attribute's predicate relates to `test`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestCfg {
    /// The item is compiled only under `cfg(test)`: the predicate is `test`, an
    /// `all(…)` containing a branch that requires `test`, or an `any(…)`
    /// where every branch requires `test`.
    Requires,

    /// The predicate negates `test`, so the item is compiled in production and
    /// excluded under test.
    Excludes,

    /// The predicate neither requires nor excludes `test` (for example,
    /// `any(test, feature = "mock")`, which a feature can enable in
    /// production).
    Neither,
}

/// Classify a `cfg` attribute's predicate.
///
/// Returns [`TestCfg::Neither`] for non-`cfg` attributes (including `cfg_attr`)
/// and predicates that cannot be parsed.
pub(crate) fn classify(attr: &Attribute) -> TestCfg {
    if !attr.path().is_ident("cfg") {
        return TestCfg::Neither;
    }
    let Ok(predicate) = attr.parse_args::<Meta>() else {
        return TestCfg::Neither;
    };

    if requires(&predicate) {
        TestCfg::Requires
    } else if negates(&predicate) {
        TestCfg::Excludes
    } else {
        TestCfg::Neither
    }
}

/// The first attribute in `attrs` whose `cfg` requires `test`.
pub(crate) fn requiring_test(attrs: &[Attribute]) -> Option<&Attribute> {
    attrs
        .iter()
        .find(|attr| classify(attr) == TestCfg::Requires)
}

/// Whether `mac` is a `cfg!` check whose predicate names `test` anywhere, as
/// `cfg!(test)` and `cfg!(not(test))` both do.
pub(crate) fn macro_mentions_test(mac: &Macro) -> bool {
    mac.path.is_ident("cfg")
        && mac
            .parse_body::<Meta>()
            .is_ok_and(|predicate| mentions_test(&predicate))
}

/// Whether `attr` marks a test function: `#[test]`, or any attribute whose path
/// ends in `test`, such as `#[tokio::test]`.
pub(crate) fn is_test_function(attr: &Attribute) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "test")
}

fn requires(predicate: &Meta) -> bool {
    match predicate {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) if list.path.is_ident("all") => arguments(list).iter().any(requires),
        Meta::List(list) if list.path.is_ident("any") => {
            let branches = arguments(list);
            !branches.is_empty() && branches.iter().all(requires)
        }
        _ => false,
    }
}

fn negates(predicate: &Meta) -> bool {
    match predicate {
        Meta::List(list) if list.path.is_ident("not") => arguments(list).iter().any(mentions_test),
        Meta::List(list) => arguments(list).iter().any(negates),
        _ => false,
    }
}

fn mentions_test(predicate: &Meta) -> bool {
    match predicate {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => arguments(list).iter().any(mentions_test),
        Meta::NameValue(_) => false,
    }
}

/// The comma-separated predicates inside `all(…)`, `any(…)`, or `not(…)`.
fn arguments(list: &MetaList) -> Vec<Meta> {
    list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .map_or_default(|arguments| arguments.into_iter().collect())
}

#[cfg(test)]
#[path = "cfg_tests.rs"]
mod tests;
