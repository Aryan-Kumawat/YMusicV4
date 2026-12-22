//! Which YouTube videos are already saved (Library files tagged with their id), for the
//! "downloaded" mark on feed items. One set per app, re-read when the media store changes (a
//! finished download lands there) and when a surface asks (a new feed).

use std::collections::HashSet;

use gpui_kit::*;

use crate::downloads::offline_ids;

#[derive(Default, PartialEq, Clone)]
pub struct SongIndex(std::collections::HashMap<(String, String), Vec<Option<i64>>>);

fn normalize(value: &str) -> String {
    value.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn identity(title: &str, artist: Option<&str>) -> Option<(String, String)> {
    let (by, title) = match title.split_once(" - ") {
        Some((by, title)) if artist.is_none_or(|a| a.is_empty() || normalize(a) == normalize(by)) => (by, title),
        _ => (artist?, title),
    };
    let by = normalize(crate::playback::music_artist(by));
    let title = normalize(title);
    (!by.is_empty() && !title.is_empty() && by != "unknownartist").then_some((title, by))
}

impl SongIndex {
    pub fn matches(&self, item: &ym_engine::yt::YtFeedItem) -> bool {
        let artist = item.channel_title.as_deref().or(item.subtitle_line1.as_deref());
        identity(&item.title, artist).and_then(|key| self.0.get(&key)).is_some_and(|durations| {
            durations.iter().any(|d| match (*d, item.duration_ms) {
                (Some(a), Some(b)) if a > 0 && b > 0 => a.abs_diff(b) <= 3000,
                _ => durations.len() == 1,
            })
        })
    }
}

pub fn songs(cx: &App) -> impl Future<Output = SongIndex> + use<> {
    let media = cx.global::<crate::graph::AppGraph>().media.clone();
    let task = crate::graph::on_core(cx, async move {
        tokio::task::spawn_blocking(move || {
            let mut index = SongIndex::default();
            for song in media.all_items().unwrap_or_default() {
                if song.video_codec.is_none()
                    && let Some(key) = identity(&song.title, song.artist.as_deref())
                {
                    index.0.entry(key).or_default().push(song.duration_ms);
                }
            }
            index
        })
        .await
        .unwrap_or_default()
    });
    async move { task.await.unwrap_or_default() }
}

pub struct OfflineMarks {
    pub songs: SongIndex,
    ids: HashSet<String>,
    generation: u64,
}

struct Shared(Entity<OfflineMarks>);

impl Global for Shared {}

impl OfflineMarks {
    /// The app's set, created (and first read) on the first call.
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let marks = cx.new(|cx| {
            let mut marks = Self { ids: HashSet::new(), generation: 0, songs: SongIndex::default() };
            crate::library::on_library_change(cx, Self::reload);
            marks.reload(cx);
            marks
        });
        cx.set_global(Shared(marks.clone()));
        marks
    }

    /// Re-reads the set if it exists; nothing shows it otherwise.
    pub fn refresh(cx: &mut App) {
        if let Some(shared) = cx.try_global::<Shared>() {
            shared.0.clone().update(cx, |marks, cx| marks.reload(cx));
        }
    }

    pub fn contains(&self, video_id: &str) -> bool {
        self.ids.contains(video_id)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let load = offline_ids(cx);
        let music = songs(cx);
        cx.spawn(async move |this, cx| {
            let (ids, songs) = futures::join!(load, music);
            this.update(cx, |marks, cx| {
                if marks.generation == generation && (marks.ids != ids || marks.songs != songs) {
                    marks.songs = songs;
                    marks.ids = ids;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// The mark itself: an accent triangle in the thumbnail's top-left corner (JVM `AvailableOfflineMark`),
/// rounded off as a thumbnail with `corner_radius` clips it.
pub fn offline_mark(color: Hsla, corner_radius: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let radius = px(corner_radius);
            let mut corner = PathBuilder::fill();
            corner.move_to(point(bounds.left(), bounds.top() + radius));
            corner.arc_to(point(radius, radius), px(0.), false, true, point(bounds.left() + radius, bounds.top()));
            corner.line_to(point(bounds.right(), bounds.top()));
            corner.line_to(point(bounds.left(), bounds.bottom()));
            corner.close();
            if let Ok(corner) = corner.build() {
                window.paint_path(corner, color);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size(px(20.))
}
