//! Thumbnails and animated previews of the images and videos on screen, for
//! every shell, egui's among them.
//!
//! After each event the core asks for the media files each shown tab has in
//! view, sized for how the tab is drawn, and for the inspector's item at a
//! larger size, a few at a time. They come back as image files in the
//! thumbnail cache, which shells draw. A file that changed since gets a new
//! thumbnail.
//!
//! Videos and GIFs also play, as animated GIFs made from their frames: in the
//! inspector always, on a grid tile once the pointer has rested on it for
//! [`HOVER_MILLIS`], and on the one selected tile when
//! `Settings::animate_selected_previews` is on.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crux_core::Command;
use crux_core::capability::Operation;
use crux_core::render::render;
use facet::Facet;
use serde::{Deserialize, Serialize};

use super::picker::{self, ChosenFrame, ThumbnailChoice};
use super::{
    DEFAULT_VISIBLE_ROWS, Delay, DirFleet, Effect, Event, Model, OVERSCAN, Tab, ToastKind, tab_id,
};
use crate::DisplayType;
use crate::listing::kinds::{MediaKind, media_kind};
use crate::listing::{DirEntryMetaData, EntryType};

/// Still thumbnails asked for and not answered yet, at most.
/// Paired with the fast cache-hit lane and LIFO cold lane in `dirfleet_effects`,
/// warm folders clear in fewer round-trips while cold decodes stay bounded.
const IN_FLIGHT: usize = 24;
/// Animated previews asked for and not answered yet, at most: each is long
/// work, and must not hold up the stills of the rows in view.
const IN_FLIGHT_ANIMATED: usize = 1;
/// Thumbnails remembered at most; the oldest go first.
const KEPT: usize = 4096;
/// A list row's thumbnail edge, in pixels, as egui's.
pub const LIST_EDGE: u32 = 64;
/// The inspector's preview edge, in pixels.
pub const PREVIEW_EDGE: u32 = 480;
/// Pixels per point on the displays thumbnails are made for.
const SCALE: u32 = 2;
/// The sizes grid thumbnails are made at, as egui's: icon sizes share them,
/// so changing the icon size reuses what was made, and the shells share the
/// cache with egui.
const GRID_TIERS: [u32; 4] = [160, 240, 360, 480];
/// How long the pointer rests on a tile before it plays, as egui's.
pub const HOVER_MILLIS: u64 = 250;

/// Layout of a packed video overview sprite sheet encoded in its filename
/// (`_strip_v1_{cols}x{rows}n{count}d{delay_ms}.jpg`).
///
/// Carrying the grid geometry in the filename keeps the cache file a plain
/// JPEG with no extra sidecar and no FFI schema break: every shell can decode
/// it once and step UV / layer rects purely on the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpriteSheet {
    pub cols: u32,
    pub rows: u32,
    pub count: u32,
    pub delay_ms: u32,
}

impl SpriteSheet {
    /// Grid dimensions (`cols`, `rows`) for `count` overview frames.
    #[must_use]
    pub const fn grid_for_count(count: u32) -> (u32, u32) {
        match count {
            0..=1 => (1, 1),
            2..=4 => (2, 2),
            5..=6 => (3, 2),
            7..=9 => (3, 3),
            _ => (4, 3),
        }
    }

    /// Parses a sprite sheet layout from its file path or name.
    #[must_use]
    pub fn parse(path: &str) -> Option<Self> {
        let stem = path
            .strip_suffix(".jpg")
            .or_else(|| path.strip_suffix(".JPG"))?;
        let (_, spec) = stem.rsplit_once("_strip_v1_")?;
        let (grid, rest) = spec.split_once('n')?;
        let (cols_text, rows_text) = grid.split_once('x')?;
        let (count_text, delay_text) = rest.split_once('d')?;
        let cols: u32 = cols_text.parse().ok()?;
        let rows: u32 = rows_text.parse().ok()?;
        let count: u32 = count_text.parse().ok()?;
        let delay_ms: u32 = delay_text.parse().ok()?;
        (cols > 0 && rows > 0 && count > 0 && count <= cols.saturating_mul(rows) && delay_ms > 0)
            .then_some(Self {
                cols,
                rows,
                count,
                delay_ms,
            })
    }

    /// Normalized top-left-origin UV rectangle `(u0, v0, u1, v1)` for `index`.
    #[must_use]
    pub fn uv_rect(self, index: u32) -> (f32, f32, f32, f32) {
        let clamped = index.min(self.count.saturating_sub(1));
        let col = clamped % self.cols;
        let row = clamped / self.cols;
        let cols = self.cols as f32;
        let rows = self.rows as f32;
        (
            col as f32 / cols,
            row as f32 / rows,
            (col + 1) as f32 / cols,
            (row + 1) as f32 / rows,
        )
    }

    /// Filename suffix carrying this layout.
    #[must_use]
    pub fn suffix(self) -> String {
        format!(
            "strip_v1_{}x{}n{}d{}.jpg",
            self.cols, self.rows, self.count, self.delay_ms
        )
    }
}

/// Makes (or finds in the cache) the thumbnail of `path`, fitted to `edge`
/// pixels.
///
/// With `animated` it is a looping GIF of a video's or GIF's frames.
/// `revision` (modified time in nanoseconds) and `size` say which version of
/// the file it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub path: String,
    pub edge: u32,
    pub revision: u128,
    pub size: u64,
    pub animated: bool,
}

impl Operation for Thumbnail {
    type Output = ThumbnailOutcome;
}

/// Which thumbnail: of the file at `path`, at `edge`, animated or not.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbnailKey {
    pub path: String,
    pub edge: u32,
    pub animated: bool,
}

/// Stops making the thumbnails `keys` name, which are wanted no more.
///
/// They were asked for, then scrolled out of view or the pointer moved on:
/// a queued one is dropped and a running one cancelled. Each is still
/// answered, as [`ThumbnailOutcome::Retry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetThumbnails {
    pub keys: Vec<ThumbnailKey>,
}

impl Operation for ForgetThumbnails {
    type Output = ();
}

/// What became of a thumbnail asked for. Opaque to facet: it never leaves
/// the core.
#[derive(Clone, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
#[repr(C)]
pub enum ThumbnailOutcome {
    /// The image file to draw.
    Made(String),
    /// None now, through no fault of the file (other work came first, it
    /// took too long, a tool is still missing): asked for again later.
    Retry,
    /// The file has no thumbnail.
    Failed,
}

/// The first wait before a thumbnail is asked for again, in milliseconds;
/// it doubles with each further try, up to [`RETRY_MAX_MILLIS`].
const RETRY_MILLIS: u64 = 2_000;
const RETRY_MAX_MILLIS: u64 = 64_000;

/// How long to wait after the `tries`-th attempt in a row came to nothing.
fn retry_millis(tries: u32) -> u64 {
    let shift = tries.saturating_sub(1).min(5);
    (RETRY_MILLIS << shift).min(RETRY_MAX_MILLIS)
}

/// Notices from the media service, such as `FFmpeg` being downloaded, for
/// as long as the app runs. Starting it also fetches `FFmpeg` when it is
/// missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaNotices;

/// A notice to show as a toast. Opaque to facet: it never leaves the core.
#[derive(Clone, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
pub struct MediaNotice {
    pub kind: ToastKind,
    pub text: String,
}

impl Operation for MediaNotices {
    type Output = MediaNotice;
}

/// The inspector's preview of its item.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub enum PreviewState {
    /// Not an image or a video.
    None,
    Loading,
    /// The image file to draw.
    Ready(String),
    /// It couldn't be made: `RetryPreview` tries again.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    path: String,
    edge: u32,
    animated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Asked,
    Made(String),
    Failed,
    /// Not made this time; asked for again once the wait is over.
    Waiting,
    /// The wait is over: the next pass asks again if it is still in view.
    Due,
}

impl From<Key> for ThumbnailKey {
    fn from(key: Key) -> Self {
        Self {
            path: key.path,
            edge: key.edge,
            animated: key.animated,
        }
    }
}

/// A thumbnail and the version of the file it is for: its revision, size
/// and, for a video's poster, the frame chosen for it.
#[derive(Clone, Debug)]
struct Known {
    revision: u128,
    size: u64,
    frame: Option<u64>,
    state: State,
    /// Attempts in a row that ended in [`ThumbnailOutcome::Retry`].
    retries: u32,
    /// Which request this is, so a late answer to an earlier one (asked for,
    /// forgotten, asked for again) is told apart.
    attempt: u64,
    /// The file made for an earlier version, shown until this one's comes,
    /// instead of the icon.
    previous: Option<String>,
    /// The pass that last wanted it, for forgetting the least used first.
    used: u64,
}

#[derive(Default)]
pub(super) struct Thumbnails {
    known: HashMap<Key, Known>,
    /// Passes over what is wanted so far.
    pass: u64,
    /// The attempt the last request was.
    attempts: u64,
    in_flight: usize,
    in_flight_animated: usize,
    /// The frames chosen as videos' thumbnails, as the effects keep them.
    choices: HashMap<String, ChosenFrame>,
}

/// The pointer resting on a grid tile.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Hover {
    row: Option<u32>,
    /// Bumped on every move, so a late dwell for an earlier tile is dropped.
    count: u64,
    /// The pointer has rested long enough for the tile to play.
    rested: bool,
}

impl Thumbnails {
    /// The frame chosen for this version of the video at `path`, if any.
    pub(super) fn chosen(&self, path: &str, meta: &DirEntryMetaData) -> Option<u64> {
        self.chosen_for(path, meta.source_revision, meta.size)
    }

    fn chosen_for(&self, path: &str, revision: u128, size: u64) -> Option<u64> {
        self.choices
            .get(path)
            .filter(|chosen| (chosen.revision, chosen.size) == (revision, size))
            .map(|chosen| chosen.at_ms)
    }

    /// Whether the row's thumbnail can be chosen, and was.
    pub(super) fn choice(&self, path: &str, meta: &DirEntryMetaData) -> ThumbnailChoice {
        if !picker::is_video(path, meta.entry_type) {
            ThumbnailChoice::None
        } else if self.chosen(path, meta).is_some() {
            ThumbnailChoice::Chosen
        } else {
            ThumbnailChoice::Automatic
        }
    }

    /// The choices changed: posters made for others are asked for again.
    pub(super) fn set_choices(&mut self, choices: Vec<(String, ChosenFrame)>) {
        self.choices = choices.into_iter().collect();
    }

    /// The frame a thumbnail is made from: the chosen one for a poster.
    fn frame_of(&self, path: &str, animated: bool, revision: u128, size: u64) -> Option<u64> {
        if animated {
            None
        } else {
            self.chosen_for(path, revision, size)
        }
    }

    fn state(
        &self,
        path: &str,
        edge: u32,
        animated: bool,
        meta: &DirEntryMetaData,
    ) -> Option<&State> {
        let known = self.known.get(&Key {
            path: path.to_owned(),
            edge,
            animated,
        })?;
        let current = (
            meta.source_revision,
            meta.size,
            self.frame_of(path, animated, meta.source_revision, meta.size),
        );
        ((known.revision, known.size, known.frame) == current).then_some(&known.state)
    }

    /// The file to draw: this version's, or while it is made, the earlier
    /// version's.
    fn shown_file(
        &self,
        path: &str,
        edge: u32,
        animated: bool,
        meta: &DirEntryMetaData,
    ) -> Option<&String> {
        let known = self.known.get(&Key {
            path: path.to_owned(),
            edge,
            animated,
        })?;
        let current = (
            meta.source_revision,
            meta.size,
            self.frame_of(path, animated, meta.source_revision, meta.size),
        );
        if (known.revision, known.size, known.frame) != current {
            return None;
        }
        match &known.state {
            State::Made(file) => Some(file),
            State::Asked | State::Waiting | State::Due => known.previous.as_ref(),
            State::Failed => None,
        }
    }

    fn file_of(&self, path: &str, edge: u32, animated: bool, meta: &DirEntryMetaData) -> String {
        self.shown_file(path, edge, animated, meta)
            .cloned()
            .unwrap_or_default()
    }

    /// The image file for a row, or "" while there is none.
    pub(super) fn file(&self, path: &str, edge: u32, meta: &DirEntryMetaData) -> String {
        self.file_of(path, edge, false, meta)
    }

    /// The animated GIF for a row that plays, or "" while there is none.
    pub(super) fn animation(&self, path: &str, edge: u32, meta: &DirEntryMetaData) -> String {
        self.file_of(path, edge, true, meta)
    }

    pub(super) fn preview(&self, path: &str, meta: &DirEntryMetaData) -> PreviewState {
        if !wants_thumbnail(path, meta) {
            return PreviewState::None;
        }
        if let Some(file) = self.shown_file(path, PREVIEW_EDGE, false, meta) {
            return PreviewState::Ready(file.clone());
        }
        match self.state(path, PREVIEW_EDGE, false, meta) {
            Some(State::Failed) => PreviewState::Unavailable,
            _ => PreviewState::Loading,
        }
    }

    /// Asks for `request` (named `key`) unless it was asked, made or failed
    /// already, or there is no room for it now; `pass` is this pass over
    /// what is wanted.
    fn ask(&mut self, key: Key, request: Thumbnail, pass: u64) -> Option<Command<Effect, Event>> {
        let frame = self.frame_of(
            &request.path,
            request.animated,
            request.revision,
            request.size,
        );
        let room = if request.animated {
            self.in_flight_animated < IN_FLIGHT_ANIMATED
        } else {
            self.in_flight < IN_FLIGHT
        };
        let attempt = self.attempts + 1;
        let asked = |previous| Known {
            revision: request.revision,
            size: request.size,
            frame,
            state: State::Asked,
            retries: 0,
            attempt,
            previous,
            used: pass,
        };
        match self.known.get_mut(&key) {
            Some(known)
                if (known.revision, known.size, known.frame)
                    == (request.revision, request.size, frame) =>
            {
                known.used = pass;
                // Asked, made or failed already; a retry once it is due.
                if known.state != State::Due || !room {
                    return None;
                }
                known.state = State::Asked;
                known.attempt = attempt;
            }
            _ if !room => return None,
            Some(known) => {
                // A new version: the earlier one's file shows until this
                // one's comes.
                let previous = match &known.state {
                    State::Made(file) => Some(file.clone()),
                    _ => known.previous.take(),
                };
                *known = asked(previous);
            }
            None => {
                self.known.insert(key, asked(None));
            }
        }
        self.attempts = attempt;
        if request.animated {
            self.in_flight_animated += 1;
        } else {
            self.in_flight += 1;
        }
        let Thumbnail {
            path,
            edge,
            animated,
            ..
        } = request.clone();
        Some(
            Command::request_from_shell(request).then_send(move |outcome| Event::ThumbnailMade {
                path,
                edge,
                animated,
                attempt,
                outcome,
            }),
        )
    }

    /// The effects answered the request `attempt` for `key` with `outcome`.
    fn made(
        &mut self,
        key: Key,
        attempt: u64,
        outcome: ThumbnailOutcome,
    ) -> Command<Effect, Event> {
        if key.animated {
            self.in_flight_animated = self.in_flight_animated.saturating_sub(1);
        } else {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        let Some(known) = self.known.get_mut(&key) else {
            return Command::done();
        };
        // An answer to an earlier request (for an older version of the file,
        // the frame chosen before, or one forgotten since) is dropped.
        if known.attempt != attempt || known.state != State::Asked {
            return Command::done();
        }
        match outcome {
            ThumbnailOutcome::Made(file) => {
                known.state = State::Made(file);
                known.retries = 0;
                known.previous = None;
                render()
            }
            ThumbnailOutcome::Failed => {
                known.state = State::Failed;
                render()
            }
            ThumbnailOutcome::Retry => DirFleet::retry_later(key, known),
        }
    }

    /// Forgets what was asked for and is not in `wanted`: the effects drop
    /// or cancel it, and it is asked for afresh if it comes back into view.
    /// Its slot frees when the effects answer.
    fn forget_unwanted(&mut self, wanted: &HashSet<Key>) -> Option<Command<Effect, Event>> {
        let forgotten: Vec<Key> = self
            .known
            .iter()
            .filter(|(key, known)| known.state == State::Asked && !wanted.contains(*key))
            .map(|(key, _)| key.clone())
            .collect();
        if forgotten.is_empty() {
            return None;
        }
        for key in &forgotten {
            self.known.remove(key);
        }
        Some(
            Command::notify_shell(ForgetThumbnails {
                keys: forgotten.into_iter().map(ThumbnailKey::from).collect(),
            })
            .into(),
        )
    }

    /// Forgets the thumbnails wanted longest ago beyond [`KEPT`], a quarter
    /// over it at a time so this runs rarely; those asked for stay.
    fn trim(&mut self) {
        if self.known.len() <= KEPT + KEPT / 4 {
            return;
        }
        let mut used: Vec<u64> = self
            .known
            .values()
            .filter(|known| known.state != State::Asked)
            .map(|known| known.used)
            .collect();
        let excess = (self.known.len() - KEPT).min(used.len());
        if excess == 0 {
            return;
        }
        let (_, newest_dropped, _) = used.select_nth_unstable(excess - 1);
        let newest_dropped = *newest_dropped;
        self.known
            .retain(|_, known| known.state == State::Asked || known.used > newest_dropped);
    }
}

fn wants_thumbnail(path: &str, meta: &DirEntryMetaData) -> bool {
    meta.entry_type == EntryType::File && media_kind(Path::new(path)).is_some()
}

pub(super) fn plays(path: &str, meta: &DirEntryMetaData) -> bool {
    meta.entry_type == EntryType::File
        && media_kind(Path::new(path)).is_some_and(MediaKind::is_animated)
}

/// The edge a tab's rows are made at, in pixels: a list's, or the smallest
/// grid tier the icons fit in.
pub(super) fn row_edge(tab: &Tab, model: &Model) -> u32 {
    match tab.view.display {
        DisplayType::List => LIST_EDGE,
        DisplayType::Icons => grid_edge_for(model.settings.icon_size),
    }
}

/// The edge grid thumbnails are made at for icons of `size`.
pub fn grid_edge_for(size: super::IconSize) -> u32 {
    let drawn = size.points() * SCALE;
    GRID_TIERS
        .into_iter()
        .find(|tier| *tier >= drawn)
        .unwrap_or(PREVIEW_EDGE)
}

impl Tab {
    /// The media files in view (with overscan) that need a thumbnail.
    fn wanted_thumbnails(&self, edge: u32, wanted: &mut Vec<Thumbnail>) {
        let total = self.order.len();
        let visible = if self.visible_rows == 0 {
            DEFAULT_VISIBLE_ROWS
        } else {
            self.visible_rows
        } as usize;
        let first = self.first_row as usize;
        let end = first
            .saturating_add(visible)
            .saturating_add(OVERSCAN as usize)
            .min(total);
        // Rows in view first, then the overscan around them.
        let rows = (first.min(end)..end)
            .chain((first.saturating_sub(OVERSCAN as usize)..first.min(total)).rev());
        for row in rows {
            if let Some(thumbnail) = self.thumbnail_of(row, edge, false) {
                wanted.push(thumbnail);
            }
        }
    }

    /// What row `row` needs, when it is an image or a video (`animated`: a
    /// video or a GIF).
    fn thumbnail_of(&self, row: usize, edge: u32, animated: bool) -> Option<Thumbnail> {
        let meta = self.listing.meta(*self.order.get(row)? as usize);
        let path = self.row_path(row)?.to_string_lossy().into_owned();
        let wanted = if animated {
            plays(&path, meta)
        } else {
            wants_thumbnail(&path, meta)
        };
        wanted.then_some(Thumbnail {
            path,
            edge,
            revision: meta.source_revision,
            size: meta.size,
            animated,
        })
    }

    /// The one item selected, or the cursor when nothing is.
    pub(super) fn single_item(&self) -> Option<usize> {
        match self.selection.len() {
            0 => self.selection.cursor(),
            1 => self.selection.rows().next(),
            _ => None,
        }
    }

    /// The grid tile that plays: the one the pointer rests on, or else the
    /// one selected tile when `selected` previews play.
    pub(super) fn playing_row(&self, selected: bool) -> Option<usize> {
        if self.view.display != DisplayType::Icons {
            return None;
        }
        if self.hover.rested
            && let Some(row) = self.hover.row
        {
            return Some(row as usize);
        }
        if !selected {
            return None;
        }
        match self.selection.rows().collect::<Vec<_>>().as_slice() {
            [row] => Some(*row),
            _ => None,
        }
    }
}

impl DirFleet {
    /// Asks for the thumbnails the shown tabs and the inspector need and
    /// don't have, up to [`IN_FLIGHT`] stills and [`IN_FLIGHT_ANIMATED`]
    /// animated at once: what plays first, then the inspector's preview,
    /// then the rows in view. What was asked for and is no longer wanted is
    /// forgotten, so the effects drop it instead of making it.
    pub(super) fn request_thumbnails(model: &mut Model) -> Command<Effect, Event> {
        let wanted = Self::wanted_thumbnails(model);
        let thumbnails = &mut model.thumbnails;
        thumbnails.pass += 1;
        let pass = thumbnails.pass;
        let mut commands = Vec::new();
        let mut seen = HashSet::with_capacity(wanted.len());
        for request in wanted {
            let key = Key {
                path: request.path.clone(),
                edge: request.edge,
                animated: request.animated,
            };
            if seen.insert(key.clone())
                && let Some(command) = thumbnails.ask(key, request, pass)
            {
                commands.push(command);
            }
        }
        commands.extend(thumbnails.forget_unwanted(&seen));
        thumbnails.trim();
        Command::all(commands)
    }

    /// What the shown tabs and the inspector want, most wanted first.
    fn wanted_thumbnails(model: &Model) -> Vec<Thumbnail> {
        let selected = model.settings.animate_selected_previews;
        let mut wanted = Vec::new();
        for window in &model.windows {
            if model.inspector_shown
                && let Some(tab) = model.tabs.get(&window.focused)
                && let Some(row) = tab.single_item()
            {
                wanted.extend(tab.thumbnail_of(row, PREVIEW_EDGE, true));
                wanted.extend(tab.thumbnail_of(row, PREVIEW_EDGE, false));
            }
            for id in window.layout.shown() {
                let Some(tab) = model.tabs.get(&id) else {
                    continue;
                };
                let edge = row_edge(tab, model);
                if let Some(row) = tab.playing_row(selected) {
                    wanted.extend(tab.thumbnail_of(row, edge, true));
                }
                tab.wanted_thumbnails(edge, &mut wanted);
            }
        }
        wanted
    }

    /// Listens to the media service from the start.
    pub(super) fn start_media() -> Command<Effect, Event> {
        Command::stream_from_shell(MediaNotices).then_send(|notice| Event::MediaNoticed { notice })
    }

    /// `known` (for `key`) wasn't made this time: it waits, longer with each
    /// try in a row, then is due to be asked for again.
    fn retry_later(key: Key, known: &mut Known) -> Command<Effect, Event> {
        known.state = State::Waiting;
        known.retries = known.retries.saturating_add(1);
        let millis = retry_millis(known.retries);
        let attempt = known.attempt;
        Command::request_from_shell(Delay { millis }).then_send(move |()| Event::ThumbnailDue {
            path: key.path,
            edge: key.edge,
            animated: key.animated,
            attempt,
        })
    }

    /// The events thumbnails and previews answer to.
    pub(super) fn thumbnail_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        let thumbnails = &mut model.thumbnails;
        match event {
            Event::ThumbnailMade {
                path,
                edge,
                animated,
                attempt,
                outcome,
            } => thumbnails.made(
                Key {
                    path,
                    edge,
                    animated,
                },
                attempt,
                outcome,
            ),
            Event::ThumbnailUnreadable { file } => {
                // A shell couldn't read the file it was given: each row
                // showing it is made again, after a wait (so a file a shell
                // can't draw at all isn't asked for over and over).
                let commands: Vec<_> = thumbnails
                    .known
                    .iter_mut()
                    .filter(|(_, known)| matches!(&known.state, State::Made(made) if *made == file))
                    .map(|(key, known)| Self::retry_later(key.clone(), known))
                    .collect();
                Command::all(commands)
            }
            Event::ThumbnailDue {
                path,
                edge,
                animated,
                attempt,
            } => {
                if let Some(known) = thumbnails.known.get_mut(&Key {
                    path,
                    edge,
                    animated,
                }) && known.attempt == attempt
                    && known.state == State::Waiting
                {
                    known.state = State::Due;
                }
                // The pass after every event asks for it, if still in view.
                Command::done()
            }
            Event::RetryPreview { path } => {
                for animated in [false, true] {
                    let key = Key {
                        path: path.clone(),
                        edge: PREVIEW_EDGE,
                        animated,
                    };
                    if thumbnails
                        .known
                        .get(&key)
                        .is_some_and(|known| known.state == State::Failed)
                    {
                        thumbnails.known.remove(&key);
                    }
                }
                render()
            }
            Event::HoverRow { tab, row, inside } => Self::hover(model, tab, row, inside),
            Event::HoverRested { tab, count } => {
                let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
                    return Command::done();
                };
                if state.hover.count != count || state.hover.row.is_none() {
                    return Command::done();
                }
                state.hover.rested = true;
                render()
            }
            Event::MediaNoticed { notice } => {
                // FFmpeg is ready: what failed for want of it is asked again.
                if notice.kind == ToastKind::Success {
                    let thumbnails = &mut model.thumbnails;
                    thumbnails
                        .known
                        .retain(|_, known| known.state != State::Failed);
                    model.media.retry_unread();
                }
                Self::media_toast(model, notice.kind, notice.text)
            }
            _ => Command::done(),
        }
    }

    /// The pointer entered (`inside`) or left the tile `row`.
    fn hover(model: &mut Model, tab: u32, row: u32, inside: bool) -> Command<Effect, Event> {
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        // Leaving a tile after entering the next one changes nothing.
        if !inside && state.hover.row != Some(row) {
            return Command::done();
        }
        let was_playing = state.hover.rested;
        state.hover = Hover {
            row: inside.then_some(row),
            count: state.hover.count + 1,
            rested: false,
        };
        let playable = inside
            && state.thumbnail_of(row as usize, 0, true).is_some()
            && state.view.display == DisplayType::Icons;
        let count = state.hover.count;
        let wait = if playable {
            Command::request_from_shell(Delay {
                millis: HOVER_MILLIS,
            })
            .then_send(move |()| Event::HoverRested { tab, count })
        } else {
            Command::done()
        };
        if was_playing {
            render().and(wait)
        } else {
            wait
        }
    }
}
