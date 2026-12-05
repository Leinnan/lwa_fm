//! Matching lives in `dirfleet_core::search::filter`; the open-history test
//! below checks it against the app's own open history.

pub use dirfleet_core::search::filter::*;

#[cfg(test)]
mod tests {
    use crate::app::search::{Search, query};
    use crate::data::files::{DirEntry, Listing};

    #[test]
    fn opened_filter_uses_the_open_history() {
        let entries: Vec<DirEntry> = ["seen.txt", "unseen.txt"]
            .iter()
            .map(|name| DirEntry::test_new(&format!("/opened_filter/{name}")))
            .collect();
        let listing = Listing::from_entries(&entries);
        crate::app::open_history::record(
            &egui::Context::default(),
            std::path::Path::new("/opened_filter/seen.txt"),
        );
        let search = Search {
            chips: query::parse("opened:today").chips,
            ..Default::default()
        };
        let view = dirfleet_core::app::ListView {
            sort: crate::app::Sort::Name,
            invert: false,
            show_hidden: true,
            filter: Some(std::sync::Arc::new(search)),
        };
        let history = crate::app::open_history::history();
        let shown = dirfleet_effects::display_order_with(&listing, &view, &*history);
        assert_eq!(shown, vec![0]);
    }
}
