//! A listing's display order, computed off the UI thread (in parallel for
//! large folders): the one sort every shell uses.
use std::cmp::Reverse;

use dirfleet_core::Sort;
use dirfleet_core::listing::{Listing, kind_label};
use rayon::slice::ParallelSliceMut;

/// Where "Date opened" and "Times opened" come from.
pub trait OpeningHistory: Sync {
    /// `(times opened, last opened)` for each entry of `listing`, in order.
    fn keys(&self, listing: &Listing) -> Vec<(u32, u32)>;

    /// Which item has which tag, where that is kept with the history:
    /// searches for `tag:name` are answered from it.
    fn tags(&self) -> Option<std::sync::Arc<crate::tags::TagStore>> {
        None
    }
}

/// No open history: an entry was last opened when the file system last
/// accessed it, and never counted.
pub struct AccessTimes;

impl OpeningHistory for AccessTimes {
    fn keys(&self, listing: &Listing) -> Vec<(u32, u32)> {
        (0..listing.len())
            .map(|index| (0, *listing.meta(index).accessed_at))
            .collect()
    }
}

/// Folders first in both directions, like the other sorts; ties break by
/// name ascending so entries with identical counts/timestamps never jump.
fn sort_by_opening(
    order: &mut [u32],
    listing: &Listing,
    keys: &[(u32, u32)],
    is_file: &(impl Fn(u32) -> bool + Sync),
    invert: bool,
) {
    let names = listing.sort_keys();
    order.par_sort_unstable_by(|a, b| {
        let (a, b) = (*a, *b);
        let key_cmp = if invert {
            keys[b as usize].cmp(&keys[a as usize])
        } else {
            keys[a as usize].cmp(&keys[b as usize])
        };
        is_file(a)
            .cmp(&is_file(b))
            .then(key_cmp)
            .then_with(|| names.get(a as usize).cmp(names.get(b as usize)))
    });
}

/// The display order (indices into `listing`) for `sort`, reversed when
/// `invert`. Folders stay first except in random order.
pub fn sort_order(
    listing: &Listing,
    sort: Sort,
    invert: bool,
    history: &dyn OpeningHistory,
) -> Vec<u32> {
    let mut order: Vec<u32> = (0..listing.len() as u32).collect();
    let is_file = |index: u32| listing.is_file(index as usize);
    let meta = |index: u32| listing.meta(index as usize);
    match (sort, invert) {
        (Sort::Name, invert) => {
            let keys = listing.sort_keys();
            // Folders stay first in both directions; only names reverse.
            order.par_sort_unstable_by(|a, b| {
                let names = keys.get(*a as usize).cmp(keys.get(*b as usize));
                is_file(*a)
                    .cmp(&is_file(*b))
                    .then(if invert { names.reverse() } else { names })
            });
        }
        (Sort::Modified, false) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), meta(i).modified_at));
        }
        (Sort::Modified, true) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), Reverse(meta(i).modified_at)));
        }
        (Sort::Created, false) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), meta(i).created_at));
        }
        (Sort::Created, true) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), Reverse(meta(i).created_at)));
        }
        (Sort::Accessed, invert) => {
            let opened: Vec<_> = history
                .keys(listing)
                .into_iter()
                .map(|(_, last)| (0, last))
                .collect();
            sort_by_opening(&mut order, listing, &opened, &is_file, invert);
        }
        (Sort::MostOpened, invert) => {
            // Ties (most files: never opened here) fall back to recency, then name.
            sort_by_opening(&mut order, listing, &history.keys(listing), &is_file, invert);
        }
        (Sort::Size, false) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), meta(i).size));
        }
        (Sort::Size, true) => {
            order.par_sort_unstable_by_key(|&i| (is_file(i), Reverse(meta(i).size)));
        }
        (Sort::Kind, invert) => {
            // By extension, then name; folders first in both directions.
            let keys = listing.sort_keys();
            let kinds: Vec<String> = (0..listing.len())
                .map(|index| kind_label(listing.name(index), listing.meta(index).entry_type))
                .collect();
            order.par_sort_unstable_by(|a, b| {
                let (a, b) = (*a as usize, *b as usize);
                let kind = kinds[a].cmp(&kinds[b]);
                listing.is_file(a).cmp(&listing.is_file(b)).then(
                    (if invert { kind.reverse() } else { kind })
                        .then_with(|| keys.get(a).cmp(keys.get(b))),
                )
            });
        }
        (Sort::Random, _) => {
            use rand::seq::SliceRandom;
            order.shuffle(&mut rand::thread_rng());
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirfleet_core::listing::{DirEntry, EntryType, TimestampSeconds};

    fn file(name: &str, accessed: u32) -> DirEntry {
        let mut entry = DirEntry::test_new(&format!("/tie/{name}"));
        entry.meta.entry_type = EntryType::File;
        entry.meta.accessed_at = TimestampSeconds::from_unix(accessed);
        entry
    }

    #[test]
    fn accessed_and_most_opened_break_ties_by_name_deterministically() {
        let listing = Listing::from_entries(&[
            file("delta.txt", 10),
            file("alpha.txt", 10),
            file("charlie.txt", 10),
            file("bravo.txt", 10),
        ]);
        for sort in [Sort::Accessed, Sort::MostOpened] {
            for invert in [false, true] {
                let order = sort_order(&listing, sort, invert, &AccessTimes);
                let names: Vec<_> = order
                    .iter()
                    .map(|&i| listing.name(i as usize))
                    .collect();
                assert_eq!(
                    names,
                    ["alpha.txt", "bravo.txt", "charlie.txt", "delta.txt"],
                    "{sort:?} invert={invert}"
                );
            }
        }
    }
}
