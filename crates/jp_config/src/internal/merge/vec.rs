//! Vec merge strategies.

#![expect(clippy::unnecessary_wraps, clippy::trivially_copy_pass_by_ref)]

use schematic::{MergeResult, Schematic};
use serde::{Serialize, de::DeserializeOwned};

use crate::types::vec::{MergeableVec, MergedVec, MergedVecStrategy};

/// Merge two `MergeableVec` values.
pub fn vec_with_strategy<T>(
    prev: MergeableVec<T>,
    next: MergeableVec<T>,
    _context: &(),
) -> MergeResult<MergeableVec<T>>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + Schematic,
{
    // Resolve the explicit dedup opinion: next's choice wins, then inherit from
    // prev. `None` means neither side expressed one.
    //
    // A discarded prev still contributes dedup when next has no opinion (None /
    // "inherit"), but NOT when next explicitly sets it.
    let dedup = dedup_flag(&next).or_else(|| dedup_flag(&prev));

    // If prev is default, replace regardless of strategy. Nothing is combined,
    // so only an explicit opt-in deduplicates — see the note on `dedup_active`
    // below.
    if prev.discard_when_merged() {
        let mut next = next;
        if dedup == Some(true) {
            dedup_in_place(&mut next);
        }

        return Ok(Some(with_dedup_flag(next, dedup)));
    }

    // An empty `next` means the incoming layer left the field unset. Return
    // `prev` as-is so the default deduplication pass below does not strip
    // duplicate elements from lists that the layer did not modify.
    if next.is_empty() {
        return Ok(Some(prev));
    }

    let prev_replaces = prev.replaces();
    let mut prev_value = prev.into_vec();

    let next_is_merged = matches!(next, MergeableVec::Merged(_));
    let (strategy, mut next_value, discard_when_merged) = match next {
        MergeableVec::Vec(v) => (None, v, false),
        MergeableVec::Merged(v) => (v.strategy, v.value, v.discard_when_merged),
    };

    // Deduplicate unless a config explicitly opts out. Applying the same config
    // source twice — through an `extends` diamond, or by re-supplying `--cfg`
    // on a conversation that already merged it — must not duplicate entries.
    //
    // Only merges that actually combine two sources deduplicate by default. A
    // `replace` contributes no second source, so duplicates in it are the
    // author's own data: free-form `JsonValue` arrays (tool options, template
    // values) are merged through here with an implicit `replace`, and their
    // contents must survive untouched. An explicit `dedup = true` still applies.
    let dedup_active = if matches!(strategy, Some(MergedVecStrategy::Replace)) {
        dedup == Some(true)
    } else {
        dedup.unwrap_or(true)
    };

    let mut value = match strategy {
        None | Some(MergedVecStrategy::Append) => {
            prev_value.append(&mut next_value);
            prev_value
        }
        Some(MergedVecStrategy::Prepend) => {
            next_value.append(&mut prev_value);
            next_value
        }
        Some(MergedVecStrategy::Replace) => next_value,
    };

    if dedup_active {
        dedup_in_place(&mut value);
    }

    // Preserve `replace` when a later layer appends or prepends:
    // `replace [a]` followed by `append [b]` remains `replace [a, b]`.
    let strategy = prev_replaces
        .then_some(MergedVecStrategy::Replace)
        .or(strategy);

    // An explicit opinion needs the `Merged` wrapper to survive the next merge.
    // Without one, the shape is left alone.
    Ok(Some(
        if next_is_merged || dedup.is_some() || prev_replaces {
            MergeableVec::Merged(MergedVec {
                value,
                strategy,
                dedup,
                discard_when_merged,
            })
        } else {
            MergeableVec::Vec(value)
        },
    ))
}

/// Merge two lists whose repetition is significant.
///
/// Identical to [`vec_with_strategy`] except that duplicates survive unless a
/// config explicitly asks for deduplication, rather than the other way round.
///
/// An argument list is a command line: `["--flag", "x", "--flag", "y"]` means
/// something different once the second `--flag` is dropped.
/// Stating the opinion here rather than on the field's default is what makes it
/// hold during config layering, which merges partials before any defaults are
/// filled in.
pub fn ordered_vec_with_strategy<T>(
    prev: MergeableVec<T>,
    next: MergeableVec<T>,
    context: &(),
) -> MergeResult<MergeableVec<T>>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + Schematic,
{
    let next = if dedup_flag(&prev).is_none() && dedup_flag(&next).is_none() {
        with_dedup_flag(next, Some(false))
    } else {
        next
    };

    vec_with_strategy(prev, next, context)
}

/// Merge two lists whose elements only mean something together, such as a
/// command line.
///
/// A later list replaces the earlier one unless it states another strategy, so
/// two layers never combine into a list neither of them wrote.
/// An empty later list replaces too.
/// Duplicates survive, as in [`ordered_vec_with_strategy`].
///
/// A list that states no strategy replaces on either side of the merge, so a
/// plain `[a]` followed by an appended `[b]` merges into a replacing `[a, b]`.
/// Merging two lists first and applying the result then gives the same list as
/// applying them one after the other.
pub fn replacing_vec_with_strategy<T>(
    prev: MergeableVec<T>,
    next: MergeableVec<T>,
    context: &(),
) -> MergeResult<MergeableVec<T>>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + Schematic,
{
    ordered_vec_with_strategy(stated_replace(prev), stated_replace(next), context)
}

/// `list` with `replace` stated, unless it already states a strategy.
fn stated_replace<T>(list: MergeableVec<T>) -> MergeableVec<T> {
    match list {
        MergeableVec::Vec(value) => MergeableVec::Merged(MergedVec {
            value,
            strategy: Some(MergedVecStrategy::Replace),
            dedup: None,
            discard_when_merged: false,
        }),
        MergeableVec::Merged(mut merged) => {
            merged.strategy.get_or_insert(MergedVecStrategy::Replace);
            MergeableVec::Merged(merged)
        }
    }
}

/// Normalization for partial list items before merge deduplication.
///
/// A partial field left `None` and the same field set to `Some(default)`
/// resolve to the same value, but compare unequal in [`PartialEq`].
/// Normalizing both to a canonical form allows list deduplication to treat them
/// as equal.
pub trait CanonicalItem {
    /// Normalize `self` in place so equivalent partials compare equal.
    fn canonicalize(&mut self);
}

/// Merge two `MergeableVec` values after normalizing items via
/// [`CanonicalItem`].
///
/// Normalizes every element in `prev` and `next` before merging and
/// deduplicating with [`vec_with_strategy`], so equivalent partials (for
/// example, `position: None` and `position: Some(0)`) are deduplicated.
pub fn canonical_vec_with_strategy<T>(
    mut prev: MergeableVec<T>,
    mut next: MergeableVec<T>,
    context: &(),
) -> MergeResult<MergeableVec<T>>
where
    T: CanonicalItem + Clone + PartialEq + Serialize + DeserializeOwned + Schematic,
{
    prev.iter_mut().for_each(CanonicalItem::canonicalize);
    next.iter_mut().for_each(CanonicalItem::canonicalize);

    vec_with_strategy(prev, next, context)
}

/// Extract the explicit dedup flag from a `MergeableVec`.
const fn dedup_flag<T>(v: &MergeableVec<T>) -> Option<bool> {
    match v {
        MergeableVec::Merged(m) => m.dedup,
        MergeableVec::Vec(_) => None,
    }
}

/// Attach an explicit `dedup` opinion to a `MergeableVec`, wrapping a plain
/// `Vec` in `Merged` so the flag survives the next merge.
///
/// A `None` opinion is left implicit and the value's shape is unchanged.
fn with_dedup_flag<T>(v: MergeableVec<T>, dedup: Option<bool>) -> MergeableVec<T> {
    if dedup.is_none() {
        return v;
    }

    match v {
        MergeableVec::Vec(value) => MergeableVec::Merged(MergedVec {
            value,
            strategy: None,
            dedup,
            discard_when_merged: false,
        }),
        MergeableVec::Merged(mut m) => {
            m.dedup = dedup;
            MergeableVec::Merged(m)
        }
    }
}

/// Remove duplicate items in-place, preserving insertion order.
fn dedup_in_place<T: PartialEq>(vec: &mut Vec<T>) {
    let mut i = 0;
    while i < vec.len() {
        if vec[..i].iter().any(|prev| prev == &vec[i]) {
            vec.remove(i);
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
#[path = "vec_tests.rs"]
mod tests;
