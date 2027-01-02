use std::{collections::BTreeMap, fs};

use camino_tempfile::Utf8TempDir;
use chrono::{TimeZone as _, Utc};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
    model::{ComparisonRef, Review},
    tests::test_support::{MockRoots, OTHER_KEY, ROOT_KEY, live_checkout},
};

struct Workspace {
    _tmp: Utf8TempDir,
    main: LiveCheckout,
    feature: LiveCheckout,
    store: Store,
    store_dir: Utf8PathBuf,
}

fn workspace() -> Workspace {
    let tmp = Utf8TempDir::new().unwrap();
    let main = tmp.path().join("main");
    let feature = tmp.path().join("feature");
    fs::create_dir(&main).unwrap();
    fs::create_dir(&feature).unwrap();

    Workspace {
        store: Store::new(tmp.path().join("user/review")),
        store_dir: tmp.path().join("user/review"),
        main: live_checkout(ROOT_KEY, &main),
        feature: live_checkout(OTHER_KEY, &feature),
        _tmp: tmp,
    }
}

fn review(store: &Store, checkout: Option<&Checkout>) -> ReviewId {
    let at = Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap();
    let mut review = Review::new("Review".to_owned(), "Jane".to_owned(), at, vec![]);
    review.checkout = checkout.cloned();

    store.create(&review, &[]).unwrap()
}

fn recorded(store: &Store, id: ReviewId) -> Option<Checkout> {
    store.peek(id).unwrap().checkout
}

#[test]
fn a_checkout_is_recorded_as_its_key_and_its_name() {
    let checkout = Checkout {
        key: ROOT_KEY.to_owned(),
        name: "main".to_owned(),
    };
    let json = r#"{"key":"3fa9c1d27b604e18","name":"main"}"#;

    assert_eq!(serde_json::to_string(&checkout).unwrap(), json);
    assert_eq!(serde_json::from_str::<Checkout>(json).unwrap(), checkout);
}

#[test]
fn a_review_without_a_checkout_omits_the_field_on_round_trip() {
    let w = workspace();
    let without = review(&w.store, None);
    let with = review(&w.store, Some(&w.main.checkout));
    let stored = |id: ReviewId| -> serde_json::Value {
        let file = w.store_dir.join(id.as_str()).join("review.json");
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    };

    assert_eq!(stored(without).get("checkout"), None);
    assert_eq!(
        stored(with)["checkout"],
        serde_json::json!({ "key": "3fa9c1d27b604e18", "name": "main" })
    );
    assert_eq!(recorded(&w.store, without), None);
    assert_eq!(recorded(&w.store, with), Some(w.main.checkout.clone()));
}

#[test]
fn a_review_started_here_belongs_here_without_asking_the_host() {
    let w = workspace();
    let listed = MockRoots::of(vec![]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, checkouts.stored_checkout(&w.main).as_ref());

    assert_eq!(
        checkouts.stored_checkout(&w.main),
        Some(w.main.checkout.clone())
    );
    assert_eq!(
        checkouts.owner(recorded(&w.store, id).as_ref()),
        Ok(Owner::Here)
    );
    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Ok(w.main.root.clone())
    );
    assert_eq!(listed.request_count(), 0);
}

#[test]
fn a_review_without_a_checkout_reads_files_in_the_current_checkout() {
    let w = workspace();
    let listed = MockRoots::of(vec![]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, None);

    assert_eq!(
        checkouts.owner(recorded(&w.store, id).as_ref()),
        Ok(Owner::Unrecorded)
    );
    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Ok(w.main.root.clone())
    );
    assert_eq!(listed.request_count(), 0);
}

#[test]
fn a_review_of_another_checkout_reads_its_files_there() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, Some(&w.feature.checkout));

    assert_eq!(
        checkouts.owner(recorded(&w.store, id).as_ref()),
        Ok(Owner::Elsewhere(w.feature.clone()))
    );
    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Ok(w.feature.root.clone())
    );
    assert_eq!(listed.request_count(), 1);
}

/// Each checkout configures the commands behind a comparison name, and a
/// process holds the configuration of its own checkout only.
#[test]
fn the_working_tree_of_a_comparison_review_is_read_only_from_its_checkout() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed));
    let compared = |checkout: &Checkout| {
        let at = Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap();
        let mut review = Review::new("Review".to_owned(), "Jane".to_owned(), at, vec![]);
        review.checkout = Some(checkout.clone());
        review.comparison = Some(ComparisonRef {
            name: "branch".to_owned(),
            args: BTreeMap::new(),
        });

        w.store.create(&review, &[]).unwrap()
    };
    let here = compared(&w.main.checkout);
    let there = compared(&w.feature.checkout);

    assert_eq!(
        checkouts.checkout_root(&w.store, here),
        Ok(w.main.root.clone())
    );
    assert_eq!(
        checkouts.checkout_root(&w.store, there),
        Err(Error::Elsewhere(format!(
            "{there} belongs to checkout `feature`, which configures its `branch` comparison, so \
             its working tree can only be read from that checkout."
        )))
    );
}

/// An unknown checkout key forces a fresh host query so newly created worktrees
/// are found without restarting the server.
#[test]
fn a_checkout_added_since_the_last_listing_is_found() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, Some(&w.feature.checkout));
    assert_eq!(
        checkouts.owner(recorded(&w.store, id).as_ref()),
        Ok(Owner::Removed(w.feature.checkout.clone()))
    );
    assert_eq!(listed.request_count(), 1);

    listed.set(vec![w.main.clone(), w.feature.clone()]);

    assert_eq!(
        checkouts.owner(recorded(&w.store, id).as_ref()),
        Ok(Owner::Elsewhere(w.feature.clone()))
    );
    assert_eq!(listed.request_count(), 2);
}

/// A cached checkout whose directory was deleted must trigger a fresh lookup
/// instead of letting every tracked file appear deleted.
#[test]
fn a_checkout_removed_since_the_last_listing_is_noticed() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, Some(&w.feature.checkout));
    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Ok(w.feature.root.clone())
    );
    assert_eq!(listed.request_count(), 1);

    fs::remove_dir(&w.feature.root).unwrap();
    listed.set(vec![w.main.clone()]);

    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `feature`, which no longer exists, so its files cannot be \
             read. Run `jp review submit {id}` from another checkout to adopt it."
        )))
    );
    assert_eq!(listed.request_count(), 2);
}

#[test]
fn a_host_that_cannot_list_the_checkouts_fails_the_lookup() {
    let w = workspace();
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(NoHostRoots));
    let id = review(&w.store, Some(&w.feature.checkout));

    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Err(Error::Failed(
            "Workspace checkouts cannot be listed from this process.".to_owned()
        ))
    );
}

/// A store inside a checkout belongs to that checkout alone and may be
/// committed, so its reviews omit checkout keys.
#[test]
fn a_store_inside_the_checkout_records_no_checkout() {
    let w = workspace();
    let store = Store::new(w.main.root.join(".jp/reviews"));
    let scope = StoreScope::of(Some(Utf8Path::new(".jp/reviews")), &w.main.root, &store);
    let listed = MockRoots::of(vec![]);
    let checkouts = Checkouts::new(w.main.clone(), scope, Box::new(listed.clone()));
    let id = review(&store, checkouts.stored_checkout(&w.main).as_ref());

    assert_eq!(scope, StoreScope::CheckoutLocal);
    assert_eq!(checkouts.stored_checkout(&w.main), None);
    assert_eq!(checkouts.list(), Ok(vec![w.main.clone()]));
    assert_eq!(checkouts.resolve(OTHER_KEY), Ok(None));
    assert_eq!(recorded(&store, id), None);
    assert_eq!(
        checkouts.owner(recorded(&store, id).as_ref()),
        Ok(Owner::Here)
    );
    assert_eq!(checkouts.claim(&store, id, RemovedPolicy::Refuse), Ok(None));
    assert_eq!(recorded(&store, id), None);
    assert_eq!(listed.request_count(), 0);
}

#[test]
fn a_store_is_checkout_local_only_under_a_relative_dir_inside_the_checkout() {
    let w = workspace();
    let inside = Store::new(w.main.root.join(".jp/reviews"));
    let beside = Store::new(w.main.root.join("../reviews"));
    let scope = |dir: Option<&Utf8Path>, store: &Store| StoreScope::of(dir, &w.main.root, store);

    assert_eq!(scope(None, &w.store), StoreScope::Shared);
    assert_eq!(scope(None, &inside), StoreScope::Shared);
    assert_eq!(
        scope(Some(Utf8Path::new(".jp/reviews")), &inside),
        StoreScope::CheckoutLocal
    );
    assert_eq!(
        scope(Some(Utf8Path::new("../reviews")), &beside),
        StoreScope::Shared
    );
}

/// The default store is located by workspace ID, so every checkout resolves to
/// the same directory, wherever the user data directory is.
#[test]
fn a_default_store_inside_one_checkout_is_shared_from_every_checkout() {
    let w = workspace();
    let store = Store::new(w.main.root.join("data/review"));
    let from_main = StoreScope::of(None, &w.main.root, &store);
    let from_feature = StoreScope::of(None, &w.feature.root, &store);
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let in_feature = Checkouts::new(w.feature.clone(), from_feature, Box::new(NoHostRoots));
    let in_main = Checkouts::new(w.main.clone(), from_main, Box::new(listed));

    let id = review(&store, in_feature.stored_checkout(&w.feature).as_ref());

    assert_eq!(
        (from_main, from_feature),
        (StoreScope::Shared, StoreScope::Shared)
    );
    assert_eq!(recorded(&store, id), Some(w.feature.checkout.clone()));
    assert_eq!(
        in_main.claim(&store, id, RemovedPolicy::Adopt),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `feature`. Run its passes and delegated reviews from that \
             checkout."
        )))
    );
}

/// An absolute `dir` names the same directory from every checkout, so the
/// checkout containing it must not treat the store as its own.
#[test]
fn an_absolute_dir_inside_one_checkout_is_shared_from_every_checkout() {
    let w = workspace();
    let dir = w.main.root.join(".jp/reviews");
    let store = Store::new(dir.clone());
    let from_main = StoreScope::of(Some(&dir), &w.main.root, &store);
    let from_feature = StoreScope::of(Some(&dir), &w.feature.root, &store);
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let in_feature = Checkouts::new(w.feature.clone(), from_feature, Box::new(NoHostRoots));
    let in_main = Checkouts::new(w.main.clone(), from_main, Box::new(listed));

    let id = review(&store, in_feature.stored_checkout(&w.feature).as_ref());

    assert_eq!(
        (from_main, from_feature),
        (StoreScope::Shared, StoreScope::Shared)
    );
    assert_eq!(recorded(&store, id), Some(w.feature.checkout.clone()));
    assert_eq!(
        in_main.claim(&store, id, RemovedPolicy::Adopt),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `feature`. Run its passes and delegated reviews from that \
             checkout."
        )))
    );
    assert_eq!(
        in_main.checkout_root(&store, id),
        Ok(w.feature.root.clone())
    );
}

/// A long-running server can outlive the worktree it was started in.
/// Without its directory, every tracked file would read as deleted.
#[test]
fn a_review_of_this_checkout_is_removed_once_the_checkout_directory_is_gone() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));
    let id = review(&w.store, Some(&w.main.checkout));
    let unrecorded = review(&w.store, None);
    assert_eq!(checkouts.owner(Some(&w.main.checkout)), Ok(Owner::Here));

    fs::remove_dir(&w.main.root).unwrap();

    assert_eq!(
        checkouts.owner(Some(&w.main.checkout)),
        Ok(Owner::Removed(w.main.checkout.clone()))
    );
    assert_eq!(
        checkouts.owner(None),
        Ok(Owner::Removed(w.main.checkout.clone()))
    );
    assert_eq!(
        checkouts.checkout_root(&w.store, id),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `main`, which no longer exists, so its files cannot be \
             read. Run `jp review submit {id}` from another checkout to adopt it."
        )))
    );
    assert_eq!(
        checkouts.claim(&w.store, unrecorded, RemovedPolicy::Refuse),
        Err(Error::Elsewhere(format!(
            "{unrecorded} belongs to checkout `main`, which no longer exists. Run `jp review \
             submit {unrecorded}` from another checkout to adopt it."
        )))
    );
    assert_eq!(recorded(&w.store, unrecorded), None);
    assert_eq!(listed.request_count(), 0);
}

#[test]
fn list_refreshes_available_checkouts_from_the_host() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed.clone()));

    assert_eq!(checkouts.list(), Ok(vec![w.main.clone()]));
    listed.set(vec![w.main.clone(), w.feature.clone()]);
    assert_eq!(
        checkouts.list(),
        Ok(vec![w.main.clone(), w.feature.clone()])
    );
    assert_eq!(listed.request_count(), 2);

    assert_eq!(
        checkouts.stored_checkout(&w.feature),
        Some(w.feature.checkout.clone())
    );
    assert_eq!(checkouts.resolve(ROOT_KEY), Ok(Some(w.main.clone())));
    assert_eq!(checkouts.resolve(OTHER_KEY), Ok(Some(w.feature.clone())));
    assert_eq!(checkouts.resolve("0000000000000000"), Ok(None));
}

#[test]
fn other_checkout_returns_only_foreign_checkouts() {
    let w = workspace();
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(NoHostRoots));

    assert_eq!(checkouts.other_checkout(None), None);
    assert_eq!(checkouts.other_checkout(Some(&w.main.checkout)), None);
    assert_eq!(
        checkouts.other_checkout(Some(&w.feature.checkout)),
        Some(&w.feature.checkout)
    );
}

#[test]
fn claiming_a_review_of_this_checkout_changes_nothing() {
    let w = workspace();
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(NoHostRoots));
    let id = review(&w.store, Some(&w.main.checkout));

    assert_eq!(
        checkouts.claim(&w.store, id, RemovedPolicy::Refuse),
        Ok(None)
    );
    assert_eq!(recorded(&w.store, id), Some(w.main.checkout.clone()));
}

/// The caller records the checkout together with the pass, so a refused pass
/// leaves the review unowned.
#[test]
fn claiming_a_review_without_a_checkout_returns_this_checkout_and_writes_nothing() {
    let w = workspace();
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(NoHostRoots));
    let id = review(&w.store, None);

    assert_eq!(
        checkouts.claim(&w.store, id, RemovedPolicy::Refuse),
        Ok(Some(w.main.checkout.clone()))
    );

    assert_eq!(recorded(&w.store, id), None);
}

#[test]
fn claiming_a_review_of_another_checkout_is_refused() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone(), w.feature.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed));
    let id = review(&w.store, Some(&w.feature.checkout));

    assert_eq!(
        checkouts.claim(&w.store, id, RemovedPolicy::Adopt),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `feature`. Run its passes and delegated reviews from that \
             checkout."
        )))
    );
    assert_eq!(recorded(&w.store, id), Some(w.feature.checkout.clone()));
}

#[test]
fn claiming_a_review_of_a_removed_checkout_returns_this_checkout_when_asked_to() {
    let w = workspace();
    let listed = MockRoots::of(vec![w.main.clone()]);
    let checkouts = Checkouts::new(w.main.clone(), StoreScope::Shared, Box::new(listed));
    let id = review(&w.store, Some(&w.feature.checkout));

    assert_eq!(
        checkouts.claim(&w.store, id, RemovedPolicy::Refuse),
        Err(Error::Elsewhere(format!(
            "{id} belongs to checkout `feature`, which no longer exists. Run `jp review submit \
             {id}` from another checkout to adopt it."
        )))
    );
    assert_eq!(recorded(&w.store, id), Some(w.feature.checkout.clone()));

    assert_eq!(
        checkouts.claim(&w.store, id, RemovedPolicy::Adopt),
        Ok(Some(w.main.checkout.clone()))
    );
    assert_eq!(recorded(&w.store, id), Some(w.feature.checkout.clone()));
}
