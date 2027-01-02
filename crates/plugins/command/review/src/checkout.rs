//! Checkout ownership and lookup for reviews.
//!
//! A checkout is one copy of the workspace files on disk, such as a git
//! worktree.
//! Because every checkout of a workspace shares the user-local review store,
//! each review records the checkout it was started in ([`Checkout`], stored as
//! the `checkout` field in `review.json`).
//! File reads, snapshots, and edits target that checkout regardless of which
//! checkout the command or server runs in ([`Checkouts::checkout_root`]).
//! Passes and delegated reviews execute their turn in the calling process's
//! checkout, so they only start from the review's own checkout
//! ([`Checkouts::claim`]).
//!
//! The stored record contains only the host's opaque key and the checkout
//! directory name, never an absolute path.
//! [`Checkouts`] resolves keys to paths via the host ([`Roots`]) when file
//! access is needed.
//! A store configured with a relative `dir` inside a checkout belongs to that
//! single checkout, and its reviews do not record a checkout ([`StoreScope`]).
//! Every other store, the default user-local store included, is shared.
//!
//! A process holds the plugin options of its own checkout only.
//! A comparison review is snapshotted with the comparison commands its checkout
//! configures, so only a process running in that checkout reads its working
//! tree ([`comparison_configured_elsewhere`]).

use std::sync::{Mutex, MutexGuard, PoisonError};

use camino::{Utf8Path, Utf8PathBuf};
use jp_plugin::message::{InitMessage, RootInfo};
use serde::{Deserialize, Serialize};

use crate::{id::ReviewId, model::Review, store::Store};

/// Checkout metadata persisted in `review.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    /// Opaque key the host assigns to the checkout (`root_key` in host
    /// requests).
    pub key: String,

    /// Directory name of the checkout, used for display even after the checkout
    /// is removed.
    pub name: String,
}

/// Checkout currently present on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveCheckout {
    pub checkout: Checkout,

    /// Root directory of the checkout; review file paths are relative to it.
    pub root: Utf8PathBuf,
}

impl LiveCheckout {
    /// Construct the checkout the plugin started in from the host's `init`
    /// message.
    pub(crate) fn from_init(init: &InitMessage) -> Self {
        let root = init.workspace.root.clone();

        Self {
            checkout: Checkout {
                key: init.workspace.root_key.clone(),
                name: root.file_name().unwrap_or(root.as_str()).to_owned(),
            },
            root,
        }
    }
}

impl From<RootInfo> for LiveCheckout {
    fn from(root: RootInfo) -> Self {
        Self {
            checkout: Checkout {
                key: root.root_key,
                name: root.name,
            },
            root: root.path,
        }
    }
}

/// Queries the host for existing workspace checkouts.
pub(crate) trait Roots: Send + Sync {
    /// Return the workspace's live checkouts from the host's `list_roots`
    /// response.
    fn list(&self) -> Result<Vec<LiveCheckout>, String>;
}

impl<T: Roots + ?Sized> Roots for &T {
    fn list(&self) -> Result<Vec<LiveCheckout>, String> {
        (**self).list()
    }
}

/// [`Roots`] implementation for processes without a host connection, such as
/// tool-call invocations.
pub(crate) struct NoHostRoots;

impl Roots for NoHostRoots {
    fn list(&self) -> Result<Vec<LiveCheckout>, String> {
        Err("Workspace checkouts cannot be listed from this process.".to_owned())
    }
}

/// Whether a review store is shared across workspace checkouts or local to a
/// single checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreScope {
    /// Every checkout resolves to the same store, so each review records the
    /// checkout it belongs to.
    Shared,

    /// The store belongs to its containing checkout, so its reviews do not
    /// record a checkout.
    CheckoutLocal,
}

impl StoreScope {
    /// Determine the scope of `store` for the checkout at `root` given the
    /// configured `dir` option (`None` for the default user-local store).
    ///
    /// A store is checkout-local only when `dir` is a relative path that
    /// resolves inside `root`.
    /// The default store and an absolute `dir` resolve to the same directory
    /// from every checkout, so the store is shared even when that directory
    /// lies inside `root`.
    pub(crate) fn of(dir: Option<&Utf8Path>, root: &Utf8Path, store: &Store) -> Self {
        let relative = dir.is_some_and(Utf8Path::is_relative);
        if relative && store.within(root) {
            return Self::CheckoutLocal;
        }

        Self::Shared
    }
}

/// Checkout ownership of a review, relative to the current process's checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The review belongs to this checkout, or the store lives inside it.
    Here,

    /// The review does not record a checkout.
    Unrecorded,

    /// The review belongs to another checkout that still exists on disk.
    Elsewhere(LiveCheckout),

    /// The review's files are in a checkout that no longer exists on disk: the
    /// recorded checkout, or the current checkout once its directory is
    /// removed.
    Removed(Checkout),
}

/// Return the checkout that configures the comparison of `review`, when `owner`
/// is a live checkout other than the current one.
///
/// A comparison review stores the name of its comparison, and each checkout
/// configures the commands behind that name.
/// The current process holds the configuration of its own checkout only, so it
/// cannot snapshot the working tree of a review this function returns a
/// checkout for.
/// Returns `None` for a review of named files.
pub(crate) fn comparison_configured_elsewhere<'o>(
    review: &Review,
    owner: &'o Owner,
) -> Option<&'o LiveCheckout> {
    match owner {
        Owner::Elsewhere(live) if review.comparison.is_some() => Some(live),
        _ => None,
    }
}

/// Policy for [`Checkouts::claim`] when a review's checkout no longer exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemovedPolicy {
    /// Reassign the review to the current checkout.
    Adopt,

    /// Leave the review unchanged and return an error.
    Refuse,
}

/// Error returned when a checkout operation cannot proceed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Error {
    /// The review belongs to a different or removed checkout; the message names
    /// it.
    Elsewhere(String),

    /// Failed to read the review metadata or query workspace checkouts.
    Failed(String),
}

impl From<Error> for String {
    fn from(error: Error) -> Self {
        match error {
            Error::Elsewhere(message) | Error::Failed(message) => message,
        }
    }
}

/// Workspace checkouts, viewed from the checkout the current process runs in.
pub(crate) struct Checkouts<'a> {
    here: LiveCheckout,

    /// Whether the store is shared across workspace checkouts
    /// ([`StoreScope::Shared`]).
    shared: bool,

    /// Cached checkouts from the last host query; empty until a foreign
    /// checkout is looked up.
    known: Mutex<Vec<LiveCheckout>>,

    roots: Box<dyn Roots + 'a>,
}

impl<'a> Checkouts<'a> {
    /// Create a checkout view for a process running in `here` against a store
    /// of the given `scope`, querying `roots` when resolving other checkouts.
    pub(crate) fn new(here: LiveCheckout, scope: StoreScope, roots: Box<dyn Roots + 'a>) -> Self {
        Self {
            shared: scope == StoreScope::Shared,
            here,
            known: Mutex::default(),
            roots,
        }
    }

    /// Return the checkout this process runs in.
    pub(crate) fn here(&self) -> &LiveCheckout {
        &self.here
    }

    /// Return the [`Checkout`] metadata to persist for a review started in
    /// `target`, or `None` when the store is local to this checkout.
    pub(crate) fn stored_checkout(&self, target: &LiveCheckout) -> Option<Checkout> {
        self.shared.then(|| target.checkout.clone())
    }

    /// List all checkouts where a review can be started, querying the host for
    /// a shared store or returning only this checkout for a checkout-local
    /// store.
    pub(crate) fn list(&self) -> Result<Vec<LiveCheckout>, String> {
        if !self.shared {
            return Ok(vec![self.here.clone()]);
        }

        let listed = self.roots.list()?;
        lock(&self.known).clone_from(&listed);

        Ok(listed)
    }

    /// Resolve `key` to an existing checkout where a review can be started.
    pub(crate) fn resolve(&self, key: &str) -> Result<Option<LiveCheckout>, String> {
        if key == self.here.checkout.key {
            return Ok(Some(self.here.clone()));
        }
        if !self.shared {
            return Ok(None);
        }

        self.find(key)
    }

    /// Return `recorded` if it belongs to a different checkout from this one.
    pub(crate) fn other_checkout<'r>(
        &self,
        recorded: Option<&'r Checkout>,
    ) -> Option<&'r Checkout> {
        recorded.filter(|recorded| self.shared && recorded.key != self.here.checkout.key)
    }

    /// Determine which checkout owns a review with the given `recorded`
    /// metadata.
    ///
    /// Queries the host when `recorded` names an unknown checkout or a cached
    /// checkout whose directory no longer exists on disk.
    /// Returns [`Owner::Removed`] for a review whose files are in the current
    /// checkout once the current checkout's directory no longer exists.
    pub(crate) fn owner(&self, recorded: Option<&Checkout>) -> Result<Owner, String> {
        if !self.shared {
            return Ok(Owner::Here);
        }
        let here = &self.here.checkout;
        if let Some(recorded) = recorded.filter(|recorded| recorded.key != here.key) {
            return Ok(match self.find(&recorded.key)? {
                Some(live) => Owner::Elsewhere(live),
                None => Owner::Removed(recorded.clone()),
            });
        }

        // A long-running server outlives a removed worktree. Without the
        // directory, every tracked file would read as deleted.
        if !self.here.root.is_dir() {
            return Ok(Owner::Removed(here.clone()));
        }

        Ok(match recorded {
            Some(_) => Owner::Here,
            None => Owner::Unrecorded,
        })
    }

    /// Return the root directory for reading and writing files of a review
    /// owned by `owner`.
    ///
    /// Returns the removed [`Checkout`] as an error if the checkout no longer
    /// exists on disk.
    pub(crate) fn root_of<'o>(&'o self, owner: &'o Owner) -> Result<&'o Utf8Path, &'o Checkout> {
        match owner {
            Owner::Here | Owner::Unrecorded => Ok(&self.here.root),
            Owner::Elsewhere(live) => Ok(&live.root),
            Owner::Removed(was) => Err(was),
        }
    }

    /// Return the root directory for reading and writing files of review `id`.
    ///
    /// Returns [`Error::Elsewhere`] if the review's checkout no longer exists,
    /// or if the review is a comparison review of another checkout, whose
    /// comparison commands this process does not hold
    /// ([`comparison_configured_elsewhere`]).
    pub(crate) fn checkout_root(&self, store: &Store, id: ReviewId) -> Result<Utf8PathBuf, Error> {
        let review = store.peek(id).map_err(Error::Failed)?;
        let owner = self
            .owner(review.checkout.as_ref())
            .map_err(Error::Failed)?;
        if let (Some(live), Some(compared)) = (
            comparison_configured_elsewhere(&review, &owner),
            &review.comparison,
        ) {
            return Err(Error::Elsewhere(format!(
                "{id} belongs to checkout `{}`, which configures its `{}` comparison, so its \
                 working tree can only be read from that checkout.",
                live.checkout.name, compared.name
            )));
        }

        self.root_of(&owner).map(Utf8Path::to_owned).map_err(|was| {
            Error::Elsewhere(format!(
                "{id} belongs to checkout `{}`, which no longer exists, so its files cannot be \
                 read. Run `jp review submit {id}` from another checkout to adopt it.",
                was.name
            ))
        })
    }

    /// Check that a pass or delegated review of review `id` can run in the
    /// current checkout.
    ///
    /// Returns the checkout to record on the review when the run adopts it: the
    /// review has no recorded checkout, or its checkout was removed and
    /// `removed` is [`RemovedPolicy::Adopt`].
    /// Returns `None` when the review already belongs to the current checkout.
    /// Returns [`Error::Elsewhere`] if the review belongs to another existing
    /// checkout.
    ///
    /// This method performs no writes; the caller persists the returned
    /// checkout inside the same store update that records the pass or delegated
    /// review, so a refused run leaves checkout ownership unchanged.
    /// The caller must hold the review's `.pass` lock so concurrent claims
    /// cannot race.
    pub(crate) fn claim(
        &self,
        store: &Store,
        id: ReviewId,
        removed: RemovedPolicy,
    ) -> Result<Option<Checkout>, Error> {
        let adopt = || Ok(Some(self.here.checkout.clone()));
        let review = store.peek(id).map_err(Error::Failed)?;

        match self
            .owner(review.checkout.as_ref())
            .map_err(Error::Failed)?
        {
            Owner::Here => Ok(None),
            Owner::Unrecorded => adopt(),
            Owner::Removed(_) if removed == RemovedPolicy::Adopt => adopt(),
            Owner::Removed(was) => Err(Error::Elsewhere(format!(
                "{id} belongs to checkout `{}`, which no longer exists. Run `jp review submit \
                 {id}` from another checkout to adopt it.",
                was.name
            ))),
            Owner::Elsewhere(live) => Err(Error::Elsewhere(format!(
                "{id} belongs to checkout `{}`. Run its passes and delegated reviews from that \
                 checkout.",
                live.checkout.name
            ))),
        }
    }

    /// Look up `key` in the cached checkout list, refreshing from the host on a
    /// cache miss or if the cached directory no longer exists.
    fn find(&self, key: &str) -> Result<Option<LiveCheckout>, String> {
        let by_key =
            |known: &[LiveCheckout]| known.iter().find(|live| live.checkout.key == key).cloned();
        // Verify the cached directory still exists; otherwise missing files
        // would look like deletions in the working tree.
        if let Some(live) = by_key(&lock(&self.known)).filter(|live| live.root.is_dir()) {
            return Ok(Some(live));
        }

        let listed = self.roots.list()?;
        let found = by_key(&listed);
        *lock(&self.known) = listed;

        Ok(found)
    }
}

/// Lock `mutex`, recovering the inner value if a previous holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
