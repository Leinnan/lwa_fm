//! The app's sled database: the thumbnails chosen for videos
//! (`thumbnail_choice`) and, to be brought over once, the open history
//! earlier builds kept here (`open_history`).
//!
//! It used to hold a cache of folder listings too, in its default tree. The
//! core reads every folder now and keeps the listings itself
//! (`dirfleet_effects::listing_cache`), so what earlier builds left there is
//! cleared.
use std::sync::LazyLock;

#[cfg_attr(test, allow(dead_code, reason = "tests keep nothing between runs"))]
pub static SLED_DIRS: LazyLock<sled::Db> = LazyLock::new(|| {
    // Tests never touch the real database.
    if cfg!(test) {
        return sled::Config::new()
            .temporary(true)
            .open()
            .expect("Failed to open a temporary database");
    }
    let path = crate::paths::project_dirs().expect("");
    if !path.data_dir.exists() {
        std::fs::create_dir_all(&path.data_dir).expect("Failed to create data directory");
    }
    let dir = path.data_dir.join("dirs");
    // Another running copy of the app holds the database's lock. This copy
    // then keeps what it would store in memory only, for as long as it runs.
    let db = sled::open(&dir).unwrap_or_else(|error| {
        log::warn!(
            "Database at {} unavailable ({error}); using a temporary one",
            dir.display()
        );
        sled::Config::new()
            .temporary(true)
            .open()
            .expect("Failed to open a temporary database")
    });
    forget_cached_listings(&db);
    db
});

/// Clears the listings earlier builds cached in the default tree (up to
/// 100 MB of them), off the caller's thread. The named trees are untouched.
#[cfg_attr(test, allow(dead_code, reason = "tests keep nothing between runs"))]
fn forget_cached_listings(db: &sled::Db) {
    if db.is_empty() {
        return;
    }
    let db = db.clone();
    let cleared = std::thread::Builder::new()
        .name("lwa_fm_forget_listings".into())
        .spawn(move || {
            if let Err(error) = db.clear().and_then(|()| db.flush()) {
                log::warn!("Old cached listings not cleared: {error}");
            }
        });
    if let Err(error) = cleared {
        log::warn!("Old cached listings not cleared: {error}");
    }
}
