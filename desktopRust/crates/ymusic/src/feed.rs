//! A feed surface: one engine source (a Discover tab, search results, a playlist / channel / music
//! page), paged by continuation, rendered as titled sections of display items.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ym_common::log::Logger;
use ym_engine::yt::{YtFeedItem, YtFeedPage, YtFilterGroup, YtPageHeader, YtSectionHeader};
use ym_engine::{DynamicEngine, EngineError, ErrorKind};
use ym_i18n::{Str, t, tf};
use ym_image_loader::async_image::async_image_of;

use crate::a11y::{DragRow, FocusList, LoadMoreFocus, alert, announced, announced_as, heading, list_item};
use crate::action_icon::{HIT, ICON, action_icon, auto_mirrored, sized_action_icon};
use crate::assets::MaterialIcon;
use crate::download_dialog::DownloadTarget;
use crate::graph::{AppGraph, on_core};
use crate::item_menu::{ItemMenu, on_right_click};
use crate::lazy_rows::LazyRows;
use crate::local_playlist::LocalPlaylistFromDownloads;
use crate::offline::{OfflineMarks, offline_mark};
use crate::playlist_download::{OpenPlaylistDownload, PlaylistDownload};
use crate::quick_download::saved_preset;
use crate::settings_view::{HOVER_ALPHA, StackTones};
use crate::spinner::{BusyButton, LoadingLine, Spinner};
use crate::tab_row::tab_row;
use crate::youtube_thumbnails::thumb_request_sources;

#[derive(Debug, Clone, PartialEq)]
pub enum FeedSource {
    Home,
    Subscriptions,
    Recommended,
    MusicHome,
    MusicExplore,
    MusicNewReleases,
    /// The signed-in account's YT Music library.
    MusicLibrary,
    /// The most-watched YouTube videos from play history.
    TopTracks,
    /// The signed-in account's library.
    Account,
    Playlist(String),
    Channel(String),
    MusicBrowse(String),
    /// A query and the filter params picked for it.
    Search(String, Option<String>),
    MusicSearch(String, Option<String>),
}

impl FeedSource {
    /// The JVM app's per-surface empty text, for a page that brings none of its own.
    fn empty_message(&self) -> &'static str {
        t(match self {
            Self::Home => Str::DiscoverNoAnonymousHome,
            Self::Subscriptions => Str::FeedEmpty,
            Self::Recommended => Str::DiscoverNoRecommendations,
            Self::TopTracks => Str::DiscoverNoTopTracks,
            Self::Account => Str::AccountLibraryEmpty,
            Self::MusicHome | Self::MusicNewReleases => Str::YtmusicHomeEmpty,
            Self::MusicExplore => Str::YtmusicExploreEmpty,
            Self::MusicLibrary => Str::YtmusicLibraryEmpty,
            Self::Search(..) | Self::MusicSearch(..) => Str::SearchNoResults,
            Self::Playlist(_) | Self::Channel(_) | Self::MusicBrowse(_) => Str::FeedEmpty,
        })
    }

    /// Routes an engine-composed app link by its path prefix only; the whole link goes back to the
    /// engine verbatim. `None` = a scheme this build can't open (a newer bundle's), left inert.
    pub fn from_link(link: &str) -> Option<Self> {
        if link == "/feed/subscriptions" {
            Some(Self::Subscriptions)
        } else if link.starts_with("/ytmusic/browse") {
            Some(Self::MusicBrowse(link.to_owned()))
        } else if link.starts_with("/playlist?") {
            Some(Self::Playlist(link.to_owned()))
        } else if link.len() > "/channel/".len() && link.starts_with("/channel/")
            || link.len() > "/feed/".len() && link.starts_with("/feed/")
        {
            Some(Self::Channel(link.to_owned()))
        } else {
            None
        }
    }

    pub(crate) async fn load(
        self,
        engine: Arc<DynamicEngine>,
        history: Arc<ym_history::PlayHistory>,
        continuation: Option<String>,
        log: Logger,
    ) -> Result<YtFeedPage, EngineError> {
        self.fetch(engine, history, continuation, false, log).await
    }

    async fn fetch(
        self,
        engine: Arc<DynamicEngine>,
        history: Arc<ym_history::PlayHistory>,
        continuation: Option<String>,
        refresh: bool,
        log: Logger,
    ) -> Result<YtFeedPage, EngineError> {
        let continuation = continuation.as_deref();
        match &self {
            Self::TopTracks => top_tracks(history).await,
            Self::Account => engine.account_library(continuation, &log).await,
            Self::Home => engine.home_feed(continuation, refresh, &log).await,
            Self::Subscriptions => engine.channel_detail("/feed/subscriptions", continuation, &log).await,
            Self::Recommended => engine.recommended_feed(&log).await,
            Self::MusicHome => engine.music_home(continuation, refresh, &log).await,
            Self::MusicExplore => engine.music_explore(continuation, &log).await,
            Self::MusicNewReleases => engine.music_new_releases(continuation, &log).await,
            Self::MusicLibrary => engine.music_library(continuation, &log).await,
            Self::Playlist(url) => engine.playlist_detail(url, continuation, &log).await,
            Self::Channel(url) => engine.channel_detail(url, continuation, &log).await,
            Self::MusicBrowse(url) => engine.music_browse(url, continuation, &log).await,
            Self::Search(query, params) => {
                let (query, params) = first_page(continuation, query, params);
                engine.search(query, params, continuation, &log).await
            }
            Self::MusicSearch(query, params) => {
                let (query, params) = first_page(continuation, query, params);
                engine.music_search(query, params, continuation, &log).await
            }
        }
    }
}

/// Prefer the provider's ordering, then watch-next suggestions collected during playback.
/// Only a signed-out, empty first page needs public starter shelves. Keep search tokens
/// separate from Home continuations and label each shelf with the exact query.
async fn home_start(
    engine: Arc<DynamicEngine>,
    signed_in: bool,
    refresh: bool,
    log: Logger,
) -> Result<YtFeedPage, EngineError> {
    let mut home = engine.home_feed(None, refresh, &log).await?;
    let populated = |page: &YtFeedPage| page.sections.iter().any(|section| !section.items.is_empty());
    if signed_in || populated(&home) || home.continuation.is_some() {
        return Ok(home);
    }
    let picks = engine.recommended_feed(&log).await?;
    if populated(&picks) {
        return Ok(picks);
    }
    let topics = ["Space documentaries", "Technology reviews", "Travel films"];
    let results = tokio::join!(
        engine.search(Some(topics[0]), None, None, &log),
        engine.search(Some(topics[1]), None, None, &log),
        engine.search(Some(topics[2]), None, None, &log),
    );
    let mut seen = std::collections::HashSet::new();
    for (topic, result) in topics.into_iter().zip([results.0, results.1, results.2]) {
        let page = match result {
            Ok(page) => page,
            Err(error) => {
                home.partial_error_code = Some(error.code);
                continue;
            }
        };
        let items: Vec<_> = page
            .sections
            .into_iter()
            .flat_map(|section| section.items)
            .filter(|item| item.kind == "video" && seen.insert(item.id.clone()))
            .take(6)
            .collect();
        if !items.is_empty() {
            home.sections.push(ym_engine::yt::YtSection {
                header: Some(YtSectionHeader { title: Some(topic.to_owned()), ..Default::default() }),
                layout: "grid".into(),
                items,
                ..Default::default()
            });
        }
    }
    Ok(home)
}

fn discovery(source: &FeedSource) -> bool {
    matches!(source, FeedSource::MusicHome | FeedSource::MusicNewReleases | FeedSource::MusicExplore)
}

fn curate(page: &mut YtFeedPage) {
    let unwanted = |title: &str| {
        let title = title.to_lowercase();
        [
            "trending",
            "charts",
            "top 100",
            "top 50",
            "top songs",
            "top music videos",
            "top videos",
            "featured playlists",
            "community playlists",
        ]
        .iter()
        .any(|term| title.contains(term))
    };
    page.chips.retain(|chip| !unwanted(&chip.title));
    page.sections.retain_mut(|section| {
        if let Some(header) = &section.header
            && (section_title(header).is_some_and(|title| unwanted(&title))
                || header
                    .title_key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("top_") || key.starts_with("trending")))
        {
            return false;
        }
        section.items.retain(|item| {
            let album = item.album
                || item.id.starts_with("MPRE")
                || item.url.as_deref().is_some_and(|url| url.contains("MPRE"));
            album
                || (item.kind != "playlist"
                    && (item.kind == "video" || !(item.id.starts_with("VL") || item.id.starts_with("RD")))
                    && !item
                        .url
                        .as_deref()
                        .is_some_and(|url| url.contains("FEmusic_charts") || url.contains("list=RD"))
                    && (item.kind == "video" || !unwanted(&item.title)))
        });
        !section.items.is_empty()
    });
}

fn artist_key(artist: &str) -> String {
    artist.trim().trim_end_matches(" - Topic").trim_end_matches("VEVO").trim().to_lowercase()
}

#[derive(Default)]
struct Taste {
    weights: std::collections::HashMap<String, usize>,
    artists: std::collections::HashMap<String, usize>,
    known: std::collections::HashSet<String>,
}

fn song_key(title: &str) -> String {
    let name = title.split_once(" - ").map_or(title, |(_, name)| name);
    name.split(['(', '[', '|'])
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn music_credits(item: &YtFeedItem) -> Vec<String> {
    let by =
        item.channel_title.as_deref().filter(|s| !s.is_empty()).or(item.subtitle_line1.as_deref()).unwrap_or_default();
    crate::playback::music_artist(by).split([',', '&']).map(artist_key).filter(|s| !s.is_empty()).collect()
}

#[derive(Default)]
struct Discovery {
    songs: Vec<YtFeedItem>,
    stations: Vec<Vec<YtFeedItem>>,
}

async fn discover_music(engine: &DynamicEngine, taste: &Taste, log: &Logger) -> Discovery {
    let mut seeds: Vec<_> = taste.artists.iter().collect();
    seeds.sort_by_key(|(artist, weight)| (std::cmp::Reverse(**weight), artist.as_str()));
    let search = |index: usize| {
        let seed = seeds.get(index).map(|(name, _)| name.as_str());
        async move {
            let Some(name) = seed else { return Discovery::default() };
            let request = engine.music_search(Some(name), None, None, log);
            let Ok(Ok(result)) = tokio::time::timeout(std::time::Duration::from_secs(4), request).await else {
                return Discovery::default();
            };
            let songs: Vec<_> = result
                .sections
                .into_iter()
                .flat_map(|s| s.items)
                .filter(|i| i.kind == "video" && !i.live)
                .take(24)
                .collect();
            let mut stations = Vec::new();
            let seed = songs
                .iter()
                .filter(|song| !song.id.is_empty() && music_credits(song).iter().any(|by| by == name))
                .max_by_key(|song| {
                    (taste.weights.get(&song_key(&song.title)).copied().unwrap_or_default(), !song.music_video)
                });
            if let Some(song) = seed
                && let Ok(Ok(page)) =
                    tokio::time::timeout(std::time::Duration::from_secs(3), engine.start_radio_queue(&song.id, log))
                        .await
            {
                stations.push(page.sections.into_iter().flat_map(|section| section.items).take(40).collect());
            }
            Discovery { songs, stations }
        }
    };
    let (mut a, b, c) = tokio::join!(search(0), search(1), search(2));
    for result in [b, c] {
        a.songs.extend(result.songs);
        a.stations.extend(result.stations);
    }
    a
}

fn mentions_artist(title: &str, taste: &Taste) -> bool {
    // Labels frequently put the performers in the title instead of the channel.
    let title = title.to_lowercase();
    taste.artists.keys().any(|name| {
        title.match_indices(name).any(|(i, _)| {
            !title[..i].ends_with(char::is_alphanumeric) && !title[i + name.len()..].starts_with(char::is_alphanumeric)
        })
    })
}

fn new_artists(page: &mut YtFeedPage, taste: &Taste, stations: Vec<Vec<YtFeedItem>>) {
    let mut scores = std::collections::HashMap::new();
    for (index, tracks) in stations.into_iter().enumerate() {
        let mut heard = std::collections::HashSet::new();
        for (rank, track) in tracks.into_iter().enumerate() {
            let key = song_key(&track.title);
            if track.kind != "video"
                || track.live
                || track.id.is_empty()
                || key.is_empty()
                || track.watched_percent.unwrap_or_default() > 0
                || taste.known.contains(&track.id)
                || taste.known.contains(&format!("title:{key}"))
                || track.duration_ms.is_some_and(|ms| !(60000..=720000).contains(&ms))
            {
                continue;
            }
            let credits = music_credits(&track);
            let Some(by) = credits.first() else { continue };
            if credits.iter().any(|artist| taste.artists.contains_key(artist))
                || mentions_artist(&track.title, taste)
                || !heard.insert(by.clone())
            {
                continue;
            }
            let entry = scores.entry(by.clone()).or_insert((0usize, key, track));
            entry.0 += 100 + 40 / (1 + index) + 40 / (1 + rank);
        }
    }
    let mut best: Vec<_> = scores.into_values().collect();
    best.sort_by_key(|(score, _, item)| (std::cmp::Reverse(*score), item.id.clone()));
    let mut seen = std::collections::HashSet::new();
    let items: Vec<_> = best
        .into_iter()
        .filter(|(_, key, track)| seen.insert(key.clone()) && seen.insert(track.id.clone()))
        .take(12)
        .map(|(_, _, item)| item)
        .collect();
    if items.is_empty() {
        return;
    }
    for section in &mut page.sections {
        section.items.retain(|song| !items.iter().any(|i| i.id == song.id));
    }
    page.sections.retain(|section| !section.items.is_empty());
    page.sections.insert(
        0,
        ym_engine::yt::YtSection {
            header: Some(YtSectionHeader {
                title: Some("Discover  ·  New artists for you".into()),
                ..Default::default()
            }),
            items,
            play_mode: Some("queue".into()),
            ..Default::default()
        },
    );
}

fn rank_music(page: &mut YtFeedPage, taste: &Taste, extra: Vec<YtFeedItem>) {
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in extra.iter().chain(page.sections.iter().flat_map(|s| &s.items)) {
        if item.kind != "video" || item.live || item.id.is_empty() || taste.known.contains(&item.id) {
            continue;
        }
        let key = song_key(&item.title);
        if key.is_empty() || taste.known.contains(&format!("title:{key}")) {
            continue;
        }
        let artist = [item.channel_title.as_deref(), item.subtitle_line1.as_deref(), item.subtitle_line2.as_deref()]
            .into_iter()
            .flatten()
            .flat_map(|text| text.split(['·', '•', ',', '&']))
            .map(artist_key)
            .filter_map(|a| taste.artists.get(&a).map(|w| (a, *w)))
            .max_by_key(|(_, w)| *w);
        if let Some((artist, score)) = artist
            && seen.insert(item.id.clone())
            && seen.insert(format!("title:{key}"))
        {
            candidates.push((artist, score, item));
        }
    }
    candidates.sort_by_key(|(_, score, track)| (track.music_video, std::cmp::Reverse(*score)));
    let mut counts = std::collections::HashMap::new();
    let mut rounds = Vec::new();
    for (artist, _, item) in candidates {
        let n = counts.entry(artist).or_insert(0usize);
        rounds.push((*n, item));
        *n += 1;
    }
    rounds.sort_by_key(|(round, _)| *round);
    let items: Vec<_> = rounds.into_iter().take(12).map(|(_, i)| i.clone()).collect();
    if items.is_empty() {
        return;
    }
    for section in &mut page.sections {
        section.items.retain(|item| !items.iter().any(|pick| pick.id == item.id));
    }
    page.sections.retain(|section| !section.items.is_empty());
    page.sections.insert(
        0,
        ym_engine::yt::YtSection {
            header: Some(YtSectionHeader { title: Some("For you  ·  New to you".into()), ..Default::default() }),
            items,
            play_mode: Some("queue".into()),
            ..Default::default()
        },
    );
}

async fn music_home(
    engine: Arc<DynamicEngine>,
    history: Arc<ym_history::PlayHistory>,
    store: Arc<ym_store::MediaStore>,
    refresh: bool,
    log: Logger,
) -> Result<YtFeedPage, EngineError> {
    let profile = tokio::task::spawn_blocking(move || {
        let mut artists = std::collections::HashMap::<String, usize>::new();
        let mut played = std::collections::HashSet::new();
        let mut weights = std::collections::HashMap::new();
        let mut add = |name: &str, weight: usize| {
            let name = crate::playback::music_artist(name);
            for key in name.split([',', '&']).map(artist_key) {
                if !key.is_empty()
                    && key.len() <= 100
                    && !key.contains(['/', '\\', '@'])
                    && !matches!(key.as_str(), "unknown artist" | "unknown" | "various artists" | "song" | "video")
                {
                    *artists.entry(key).or_default() += weight;
                }
            }
        };
        for (rank, video) in history.youtube_top(1000).unwrap_or_default().into_iter().enumerate() {
            weights.insert(song_key(&video.title), 1 + 20 / (rank + 1));
            played.insert(video.video_id);
            played.insert(format!("title:{}", song_key(&video.title)));
            if video.duration_ms.is_none_or(|ms| (60000..=720000).contains(&ms))
                && let Some(artist) = video.artist
            {
                add(&artist, 1 + 20 / (rank + 1));
            }
        }
        let top = history.local_top(120).unwrap_or_default();
        let recent = history.local_recent(60).unwrap_or_default();
        let mut codes = std::collections::HashMap::new();
        for (rank, code) in top.into_iter().chain(recent).enumerate() {
            *codes.entry(code).or_insert(0) += 3 + 18 / (rank + 1);
        }
        for playlist in store.playlists().unwrap_or_default().into_iter().take(64) {
            for song in store.playlist_item_details(playlist.id).unwrap_or_default() {
                *codes.entry(song.code).or_insert(0) += 5;
            }
        }
        for item in store.all_items().unwrap_or_default() {
            let code = item.playlist_code();
            *weights.entry(song_key(&item.title)).or_default() += codes.get(&code).copied().unwrap_or(1);
            played.insert(format!("title:{}", song_key(&item.title)));
            if let Some(artist) = item.artist.as_deref().or_else(|| item.title.split_once(" - ").map(|(by, _)| by)) {
                add(artist, codes.get(&code).copied().unwrap_or(1));
            }
            played.insert(code);
        }
        Taste { artists, known: played, weights }
    });
    let recommendations = async {
        let taste = profile.await.unwrap_or_default();
        let extra = discover_music(&engine, &taste, &log).await;
        (taste, extra)
    };
    let (home, (taste, extra)) = tokio::join!(engine.music_home(None, refresh, &log), recommendations);
    let mut page = match home {
        Ok(page) => page,
        Err(err) if extra.songs.is_empty() => return Err(err),
        Err(_) => YtFeedPage::default(),
    };
    curate(&mut page);
    if !page.sections.iter().flat_map(|section| &section.items).any(|item| item.kind == "video")
        && let Ok(mut extra) = engine.music_new_releases(None, &log).await
    {
        curate(&mut extra);
        for section in extra.sections {
            if !page
                .sections
                .iter()
                .any(|existing| existing.items.first().map(|i| &i.id) == section.items.first().map(|i| &i.id))
            {
                page.sections.push(section);
            }
        }
    }
    rank_music(&mut page, &taste, extra.songs);
    new_artists(&mut page, &taste, extra.stations);
    Ok(page)
}

fn home_default(page: &YtFeedPage) -> Option<&ym_engine::yt::YtChip> {
    page.chips.iter().find(|chip| chip.selected).or_else(|| page.chips.first())
}

fn remember_home(saved: &mut Option<YtFeedPage>, current: &mut YtFeedPage, next: &mut YtFeedPage) {
    if saved.is_none() {
        // Move the potentially large feed. Keep its small menus available for topic responses that omit them.
        let original = YtFeedPage {
            sections: std::mem::take(&mut current.sections),
            continuation: current.continuation.take(),
            ..current.clone()
        };
        *saved = Some(original);
    }
    if !next.chips.is_empty()
        && let Some(default) = saved.as_ref().and_then(home_default)
        && !next.chips.iter().any(|chip| chip.title == default.title)
    {
        let mut reset = default.clone();
        reset.selected = false;
        next.chips.insert(0, reset);
    }
}

/// A continuation carries the query and filter on; only the first page sends them.
fn first_page<'a>(
    continuation: Option<&str>,
    query: &'a str,
    params: &'a Option<String>,
) -> (Option<&'a str>, Option<&'a str>) {
    if continuation.is_some() { (None, None) } else { (Some(query), params.as_deref()) }
}

/// Play history's most-watched videos as one section that plays in order.
async fn top_tracks(history: Arc<ym_history::PlayHistory>) -> Result<YtFeedPage, EngineError> {
    let videos = tokio::task::spawn_blocking(move || history.youtube_top(ym_history::RETAIN))
        .await
        .map_err(|error| EngineError::site("R90020", format!("top tracks: {error}")))?
        .map_err(|error| EngineError::site("R90020", format!("top tracks: {error}")))?;
    let items = videos
        .into_iter()
        .map(|video| YtFeedItem {
            kind: "video".into(),
            thumbs: vec![ym_engine::yt::YtThumb {
                url: video
                    .thumbnail_url
                    .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", video.video_id)),
                w: Some(320),
                h: Some(180),
            }],
            id: video.video_id,
            title: video.title,
            subtitle_line1: video.artist.clone(),
            channel_title: video.artist,
            duration: video.duration,
            duration_ms: video.duration_ms,
            ..YtFeedItem::default()
        })
        .collect::<Vec<_>>();
    let sections = if items.is_empty() {
        Vec::new()
    } else {
        vec![ym_engine::yt::YtSection {
            layout: "grid".into(),
            items,
            play_mode: Some("queue".into()),
            ..Default::default()
        }]
    };
    Ok(YtFeedPage { sections, ..YtFeedPage::default() })
}

/// A request to play a video; `queue` is set when its section plays in order.
pub struct Play {
    pub shorts: bool,
    pub item: YtFeedItem,
    pub queue: Option<Vec<YtFeedItem>>,
    pub shuffle: bool,
    /// The playlist page whose list the queue continues past the loaded videos (the JVM
    /// `queueSource` of a playlist page).
    pub playlist: Option<String>,
    /// That playlist's length, loaded or not, when its page says.
    pub playlist_total: Option<i32>,
}

/// Something to do with a video besides opening it.
pub struct ItemAction {
    pub item: YtFeedItem,
    pub action: FeedAction,
}

#[derive(Clone, Copy)]
pub enum FeedAction {
    QueueNext,
    QueueLast,
    Radio,
    Download,
}

/// A request to open a new surface on the current section's stack.
pub struct Navigate {
    pub source: FeedSource,
    pub title: Option<SharedString>,
}

/// The empty Home's Search videos: open the search field.
pub struct RequestSearch;

/// A menu option that re-serves the page in place, by its position.
#[derive(Clone, Copy, PartialEq)]
enum Refilter {
    Chip(usize),
    Sort(usize),
}

enum Phase {
    Loading,
    Ready,
    Failed(EngineError),
}

pub struct FeedView {
    source: FeedSource,
    title: Option<SharedString>,
    page: YtFeedPage,
    /// Unfiltered Home, scoped to this account and discarded on a fresh load.
    all_home: Option<YtFeedPage>,
    phase: Phase,
    loading_more: bool,
    more_failed: Option<EngineError>,
    more_focus: LoadMoreFocus,
    /// The chip or sort option whose page is loading; the current page stays up until it lands.
    refiltering: Option<Refilter>,
    /// An F5 reload is in flight; the page stays up under the loading line until it lands.
    refreshing: bool,
    /// A loaded page's `partial_error_code`, shown once as a notification on the next render.
    error_code: Option<String>,
    generation: u64,
    featured: usize,
    prior_feature: Option<(usize, std::time::Instant)>,
    shorts: Vec<YtFeedItem>,
    shorts_drag: DragRow,
    home_revision: usize,
    scroll: ScrollHandle,
    /// Collapsible sections the user expanded, by index.
    expanded: std::collections::HashSet<usize>,
    /// A header action (save, subscribe) is running.
    header_busy: bool,
    /// Every item's focus stop, by its index across all sections.
    focus: FocusList,
    /// Section header and Show more buttons, three per section.
    controls: FocusList,
    /// The filter chips, then the page's Show more.
    chips: FocusList,
    tabs: FocusList,
    actions: FocusList,
    /// The failed page's message and Retry.
    failure: FocusList,
    /// Drawn above the page, scrolling with it, in place of the page's own header (the Account
    /// tab's card, which already shows who the page belongs to).
    top: Option<AnyView>,
    chips_drag: DragRow,
    tabs_drag: DragRow,
    carousel_drags: std::cell::RefCell<std::collections::HashMap<usize, DragRow>>,
    /// Each list or grid section's lazily built rows, by section.
    section_rows: std::cell::RefCell<std::collections::HashMap<usize, LazyRows>>,
    carousel_rows: std::cell::RefCell<std::collections::HashMap<usize, LazyRows>>,
    offline: Entity<OfflineMarks>,
    /// False for a signed-in-only feed until its owner confirms a sign-in: it fetches nothing before
    /// (the JVM Account and YT Music Library tabs build their session only once signed in).
    gate_open: bool,
    _offline: Subscription,
    _accounts: Subscription,
}

/// Which page header a detail page shows.
#[derive(Clone, Copy, PartialEq)]
enum HeaderKind {
    /// Title, meta, and the actions row ending in the shuffle circle.
    Playlist,
    /// Banner, avatar, name and Subscribe.
    Channel,
    /// A YT Music category page: Play all and Shuffle all pills.
    Category,
    Generic,
}

impl EventEmitter<Navigate> for FeedView {}
impl EventEmitter<RequestSearch> for FeedView {}
impl EventEmitter<Play> for FeedView {}
impl EventEmitter<ItemAction> for FeedView {}
impl EventEmitter<OpenPlaylistDownload> for FeedView {}

impl FeedView {
    pub fn new(source: FeedSource, title: Option<SharedString>, cx: &mut Context<Self>) -> Self {
        let accounts = crate::account::AccountController::global(cx);
        let account = accounts.read(cx);
        let gate_open = match source {
            FeedSource::Home => account.profile_ready && account.profile_error.is_none(),
            FeedSource::Subscriptions => account.profile_ready && account.signed_in,
            FeedSource::Account | FeedSource::MusicLibrary => false,
            _ => true,
        };
        let scroll = ScrollHandle::new();
        OfflineMarks::refresh(cx);
        let offline = OfflineMarks::shared(cx);
        let observe_offline = cx.observe(&offline, |_, _, cx| cx.notify());
        let observe_accounts = cx.observe(&crate::account::AccountController::global(cx), |_, _, cx| cx.notify());
        let mut view = Self {
            source,
            title,
            page: YtFeedPage::default(),
            all_home: None,
            phase: Phase::Loading,
            loading_more: false,
            more_failed: None,
            more_focus: LoadMoreFocus::new(cx),
            refiltering: None,
            refreshing: false,
            error_code: None,
            generation: 0,
            featured: 0,
            prior_feature: None,
            shorts: Vec::new(),
            shorts_drag: DragRow::default(),
            home_revision: 0,
            scroll: scroll.clone(),
            expanded: std::collections::HashSet::new(),
            header_busy: false,
            focus: FocusList::new(Some(scroll.clone())),
            controls: FocusList::new(Some(scroll.clone())),
            chips: FocusList::new(Some(scroll.clone())),
            tabs: FocusList::new(None),
            actions: FocusList::new(Some(scroll)),
            failure: FocusList::new(None),
            top: None,
            chips_drag: DragRow::default(),
            tabs_drag: DragRow::default(),
            carousel_drags: Default::default(),
            section_rows: Default::default(),
            carousel_rows: Default::default(),
            offline,
            gate_open,
            _offline: observe_offline,
            _accounts: observe_accounts,
        };
        if view.gate_open {
            view.reload(cx);
        }
        view
    }

    /// Lets a signed-in-only feed fetch (true) or holds it (false).
    pub fn open_gate(&mut self, open: bool) {
        self.gate_open = open;
        if !open {
            self.generation += 1;
            self.phase = Phase::Loading;
            self.page = YtFeedPage::default();
            self.all_home = None;
            self.shorts.clear();
            self.home_revision += 1;
            self.loading_more = false;
            self.more_failed = None;
            self.refiltering = None;
            self.refreshing = false;
            self.error_code = None;
            self.expanded.clear();
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
    }

    pub fn title(&self) -> Option<SharedString> {
        self.title.clone().or_else(|| self.page.page_header.as_ref()?.title.clone().map(Into::into))
    }

    /// A YouTube Music page (album, artist, playlist), whose search is music search.
    pub fn is_music_page(&self) -> bool {
        discovery(&self.source)
            || matches!(
                self.source,
                FeedSource::MusicBrowse(_) | FeedSource::MusicLibrary | FeedSource::MusicSearch(..)
            )
    }

    /// Playlists title their bar "Playlist", not with the playlist's name.
    pub fn is_playlist_page(&self) -> bool {
        self.header_kind() == HeaderKind::Playlist
    }

    fn header_kind(&self) -> HeaderKind {
        let header = self.page.page_header.as_ref();
        let channel_like = header.is_some_and(|header| {
            header.channel_id.is_some() || header.subscribed.is_some() || !header.banner.is_empty()
        });
        let playlist_like =
            header.is_some_and(|header| header.save_playlist_id.is_some() || header.item_count.is_some());
        match &self.source {
            FeedSource::Playlist(_) => HeaderKind::Playlist,
            FeedSource::Channel(_) if header.is_some() => HeaderKind::Channel,
            FeedSource::MusicBrowse(_) if channel_like => HeaderKind::Channel,
            FeedSource::MusicBrowse(_) if playlist_like => HeaderKind::Playlist,
            FeedSource::MusicBrowse(_) => HeaderKind::Category,
            _ => HeaderKind::Generic,
        }
    }

    fn videos(&self) -> Vec<YtFeedItem> {
        self.page
            .sections
            .iter()
            .flat_map(|section| section.items.iter())
            .filter(|item| item.kind == "video")
            .cloned()
            .collect()
    }

    fn play_all(&mut self, shuffle: bool, cx: &mut Context<Self>) {
        let videos = self.videos();
        if videos.is_empty() {
            return;
        }
        let start = if shuffle { rand::Rng::random_range(&mut rand::rng(), 0..videos.len()) } else { 0 };
        let (playlist, playlist_total) = (self.playlist_url(), self.playlist_total());
        cx.emit(Play {
            shorts: false,
            item: videos[start].clone(),
            queue: Some(videos),
            shuffle,
            playlist,
            playlist_total,
        });
    }

    /// A playlist page's link, which its queue continues from.
    fn playlist_total(&self) -> Option<i32> {
        self.page.page_header.as_ref().and_then(|header| header.item_count)
    }

    fn playlist_url(&self) -> Option<String> {
        if self.header_kind() != HeaderKind::Playlist {
            return None;
        }
        match &self.source {
            FeedSource::Playlist(url) | FeedSource::MusicBrowse(url) => Some(url.clone()),
            _ => None,
        }
    }

    fn share_page(&self) -> Option<String> {
        match &self.source {
            FeedSource::Playlist(url) | FeedSource::Channel(url) if url.starts_with('/') => {
                Some(format!("https://www.youtube.com{url}"))
            }
            _ => {
                let header = self.page.page_header.as_ref()?;
                header
                    .save_playlist_id
                    .as_ref()
                    .map(|id| format!("https://www.youtube.com/playlist?list={id}"))
                    .or_else(|| header.channel_id.as_ref().map(|id| format!("https://www.youtube.com/channel/{id}")))
            }
        }
    }

    /// Saves the playlist to (or removes it from) the account library.
    fn toggle_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(header) = &self.page.page_header else { return };
        let (Some(playlist_id), Some(saved)) = (header.save_playlist_id.clone(), header.saved) else { return };
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("save-playlist"));
        let request = on_core(cx, async move { engine.save_playlist(&playlist_id, !saved, &log).await });
        self.run_header_action(request, window, cx, move |header| {
            header.saved = Some(!saved);
            Some(t(if saved { Str::PlaylistRemoved } else { Str::PlaylistSaved }))
        });
    }

    fn toggle_subscribed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(header) = &self.page.page_header else { return };
        let (Some(channel_id), Some(subscribed)) = (header.channel_id.clone(), header.subscribed) else { return };
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("subscribe"));
        let request = on_core(cx, async move { engine.subscribe_channel(&channel_id, !subscribed, &log).await });
        self.run_header_action(request, window, cx, move |header| {
            header.subscribed = Some(!subscribed);
            None
        });
    }

    /// Runs a header request: busy until it lands, then applies `done` (showing the message it
    /// returns), or shows the error.
    fn run_header_action(
        &mut self,
        request: impl Future<Output = Option<Result<(), EngineError>>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut YtPageHeader) -> Option<&'static str> + 'static,
    ) {
        if self.header_busy {
            return;
        }
        self.header_busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |view, window, cx| {
                view.header_busy = false;
                match result {
                    Some(Ok(())) => {
                        if let Some(message) = view.page.page_header.as_mut().and_then(done) {
                            window.push_notification(message, cx);
                        }
                    }
                    Some(Err(error)) => window.push_notification(error_text(&error), cx),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The playlist download page (or, `local`, the local playlist from downloads); false while
    /// the page has no videos yet.
    pub fn open_playlist_dialog(&mut self, local: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.videos().is_empty() {
            return false;
        }
        let title = self.page.page_header.as_ref().and_then(|header| header.title.clone());
        let title = title.or_else(|| self.title.as_ref().map(|title| title.to_string())).unwrap_or_default();
        if local {
            LocalPlaylistFromDownloads::open(self.source.clone(), title, &self.page, window, cx);
        } else {
            let (source, page) = (self.source.clone(), &self.page);
            let view = cx.new(|cx| PlaylistDownload::new(source, title, page, cx));
            cx.emit(OpenPlaylistDownload(view));
        }
        true
    }

    /// The server's search filters; empty until a page is up, and on surfaces without them.
    pub fn filter_groups(&self) -> &[YtFilterGroup] {
        match self.phase {
            Phase::Ready => &self.page.filter_groups,
            _ => &[],
        }
    }

    /// Re-runs the search with a filter option's params.
    pub fn apply_filter(&mut self, params: String, cx: &mut Context<Self>) {
        match &mut self.source {
            FeedSource::Search(_, current) | FeedSource::MusicSearch(_, current) => *current = Some(params),
            _ => return,
        }
        self.reload(cx);
    }

    pub fn set_top(&mut self, top: Option<AnyView>) {
        self.top = top;
    }

    pub fn reload_identity(&mut self, signed_in: bool, cx: &mut Context<Self>) {
        self.open_gate(false);
        let ready = crate::account::AccountController::global(cx).read(cx).profile_error.is_none();
        self.open_gate(match self.source {
            FeedSource::Home => ready,
            FeedSource::Subscriptions => signed_in,
            _ => true,
        });
        self.reload(cx);
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Loading;
        if !self.gate_open {
            return;
        }
        self.fetch(None, false, cx);
    }

    /// F5 / Ctrl+R (the JVM app's `pager.reload()`): the page again from the top, without a chip
    /// filter, the current list staying up under the loading line until the new one lands; a
    /// failure keeps it and says why.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.gate_open {
            let accounts = crate::account::AccountController::global(cx);
            if matches!(self.source, FeedSource::Home | FeedSource::Subscriptions)
                && accounts.read(cx).profile_error.is_some()
            {
                accounts.update(cx, |controller, cx| controller.on_login_complete(cx));
            }
            return;
        }
        if !matches!(self.phase, Phase::Ready) {
            return self.reload(cx);
        }
        self.generation += 1;
        self.refreshing = true;
        cx.notify();
        let generation = self.generation;
        let (log, load) = self.load(None, true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            this.update_in(cx, |view, window, cx| {
                if view.generation != generation {
                    return;
                }
                view.refreshing = false;
                view.refiltering = None;
                view.loading_more = false;
                match result {
                    Some(Ok(page)) => {
                        view.replace(page, false);
                        view.load_shorts(cx);
                        view.scroll.set_offset(point(px(0.), px(0.)));
                    }
                    Some(Err(error)) => {
                        capture_unless_environmental(&log, &error, "feed reload failed");
                        window.push_notification(error_text(&error), cx);
                    }
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(continuation) = self.page.continuation.clone() else { return };
        if self.loading_more || self.more_failed.is_some() || self.refreshing {
            return;
        }
        self.loading_more = true;
        let loaded = self.page.sections.iter().map(|section| section.items.len()).sum();
        self.more_focus.start(loaded, window, cx);
        self.fetch(Some(continuation), true, cx);
    }

    /// Where focus goes once a page the user asked for settles: see [`LoadMoreFocus`].
    fn settle_more_focus(&mut self, bands: Bands, window: &mut Window, cx: &mut Context<Self>) {
        let total = self.page.sections.iter().map(|section| section.items.len()).sum();
        let Some(settled) = self.more_focus.settle(self.loading_more, total, window) else { return };
        let control = if self.more_failed.is_some() {
            Some(self.actions.handle(ACTION_RETRY_MORE, cx))
        } else if self.page.continuation.is_some() {
            Some(self.chips.handle(CHIPS_SHOW_MORE, cx))
        } else {
            None
        };
        let item = |index| self.item_shown(index, bands).then(|| self.focus.handle(index, cx));
        if let Some(target) = settled.target(item, control, None) {
            window.focus(&target, cx);
        }
    }

    /// Whether the item at `index` across all sections is on the page, not in a collapsed section's
    /// hidden part.
    fn item_shown(&self, index: usize, bands: Bands) -> bool {
        let mut first = 0;
        for (section_index, section) in self.page.sections.iter().enumerate() {
            if index < first + section.items.len() {
                return index - first < self.shown_count(section, section_index, bands);
            }
            first += section.items.len();
        }
        false
    }

    fn shown_count(&self, section: &ym_engine::yt::YtSection, section_index: usize, bands: Bands) -> usize {
        if section.layout != "carousel" && section.collapsible && !self.expanded.contains(&section_index) {
            collapsed_count(section, bands).min(section.items.len())
        } else {
            section.items.len()
        }
    }

    /// The selected chip on a fresh Home is All. Its token is often absent.
    /// Match the original label even when YouTube reorders or translates the row.
    fn select_chip(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chip) = self.page.chips.get(index) else { return };
        if self.source == FeedSource::Home {
            let original = self.all_home.as_ref().unwrap_or(&self.page);
            if home_default(original).is_some_and(|default| default.title == chip.title) {
                if self.all_home.is_none() && self.refiltering.is_none() {
                    return;
                }
                // A late topic response must never replace the restored Home.
                self.generation += 1;
                self.refiltering = None;
                self.loading_more = false;
                self.refreshing = false;
                if let Some(page) = self.all_home.take() {
                    self.replace(page, false);
                    self.load_shorts(cx);
                }
                self.scroll.set_offset(point(px(0.), px(0.)));
                self.chips_drag.scroll().set_offset(point(px(0.), px(0.)));
                cx.notify();
                return;
            }
        }
        if let Some(token) = chip.token.clone() {
            self.refilter(Refilter::Chip(index), token, window, cx);
        }
    }

    /// A chip or sort option re-serves the page in place: the current page stays up, the option
    /// spins, and the new page replaces it when it lands; a failure leaves the page and says why.
    fn refilter(&mut self, target: Refilter, token: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.refiltering == Some(target) {
            return;
        }
        self.refiltering = Some(target);
        self.refreshing = false;
        self.generation += 1;
        let generation = self.generation;
        let (log, load) = self.load(Some(token), false, cx);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = load.await;
            this.update_in(cx, |view, window, cx| {
                if view.generation != generation {
                    return;
                }
                view.refiltering = None;
                view.loading_more = false;
                match result {
                    Some(Ok(page)) => {
                        let (carried_chips, carried_sort) = (page.chips.is_empty(), page.sort.is_empty());
                        view.replace(page, true);
                        view.load_shorts(cx);
                        let marked = match target {
                            Refilter::Chip(index) if carried_chips => Some((&mut view.page.chips, index)),
                            Refilter::Sort(index) if carried_sort => Some((&mut view.page.sort, index)),
                            _ => None,
                        };
                        if let Some((options, index)) = marked {
                            for (position, option) in options.iter_mut().enumerate() {
                                option.selected = position == index;
                            }
                        }
                    }
                    Some(Err(error)) => {
                        capture_unless_environmental(&log, &error, "feed reload failed");
                        window.push_notification(error_text(&error), cx);
                    }
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The page load and the trail it runs on, which its failure is captured with.
    fn load(
        &self,
        continuation: Option<String>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) -> (Logger, impl Future<Output = Option<Result<YtFeedPage, EngineError>>> + 'static) {
        let graph = cx.global::<AppGraph>();
        let (engine, history, log) = (graph.engine(), graph.history.clone(), graph.log.fork("feed"));
        let media = graph.media.clone();
        let source = self.source.clone();
        let signed_in = crate::account::AccountController::global(cx).read(cx).signed_in;
        (
            log.clone(),
            on_core(cx, async move {
                if source == FeedSource::Home && continuation.is_none() {
                    home_start(engine, signed_in, refresh || signed_in, log).await
                } else if source == FeedSource::MusicHome && continuation.is_none() {
                    music_home(engine, history, media, refresh, log).await
                } else {
                    source.fetch(engine, history, continuation, refresh, log).await
                }
            }),
        )
    }

    fn fetch(&mut self, continuation: Option<String>, append: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        self.refreshing = false;
        if !append {
            self.refiltering = None;
        }
        let generation = self.generation;
        let (log, load) = self.load(continuation, false, cx);
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.loading_more = false;
                match result {
                    Some(Ok(page)) if append => view.append(page),
                    Some(Ok(page)) => {
                        view.replace(page, false);
                        view.load_shorts(cx);
                    }
                    Some(Err(error)) => {
                        capture_unless_environmental(&log, &error, "feed load failed");
                        if append {
                            view.more_failed = Some(error);
                        } else {
                            view.phase = Phase::Failed(error);
                        }
                    }
                    None => {}
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// `refiltered`: a chip or sort re-serve, which often omits the menus; they carry over. Any
    /// other load is a new surface (a channel tab) and must not inherit them.
    fn replace(&mut self, mut page: YtFeedPage, refiltered: bool) {
        if discovery(&self.source) {
            curate(&mut page);
        }
        if matches!(self.source, FeedSource::MusicSearch(..)) && !refiltered {
            page.sections.sort_by_key(|section| !section.items.iter().any(|item| item.kind == "video"));
        }
        if self.source == FeedSource::Home {
            if refiltered {
                remember_home(&mut self.all_home, &mut self.page, &mut page);
            } else {
                self.all_home = None;
            }
        }
        if refiltered {
            if page.chips.is_empty() {
                page.chips = std::mem::take(&mut self.page.chips);
            }
            if page.sort.is_empty() {
                page.sort = std::mem::take(&mut self.page.sort);
            }
            if page.filter_groups.is_empty() {
                page.filter_groups = std::mem::take(&mut self.page.filter_groups);
            }
            page.chips_wrap |= self.page.chips_wrap;
        }
        if page.page_header.is_none() {
            page.page_header = self.page.page_header.take();
            page.page_tabs = std::mem::take(&mut self.page.page_tabs);
        }
        self.error_code = page.partial_error_code.clone();
        self.page = page;
        self.phase = Phase::Ready;
        self.more_failed = None;
    }

    // Only a channel's Shorts endpoint marks short-form videos reliably. Keep the
    // secondary request off the critical path and discard responses after a feed swap.
    fn load_shorts(&mut self, cx: &mut Context<Self>) {
        if self.source != FeedSource::Home {
            return;
        }
        self.featured = 0;
        self.prior_feature = None;
        self.shorts.clear();
        self.home_revision += 1;
        let revision = self.home_revision;
        let mut channels = Vec::new();
        for item in self.page.sections.iter().flat_map(|s| &s.items) {
            if let Some(id) = item.channel_id.as_ref().filter(|id| id.starts_with("UC"))
                && !channels.contains(id)
            {
                channels.push(id.clone());
                if channels.len() == 6 {
                    break;
                }
            }
        }
        if channels.is_empty() {
            return;
        }
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("home-shorts"));
        let load = on_core(cx, async move {
            let fetch = |index: usize| {
                let engine = &engine;
                let log = &log;
                let channel = channels.get(index);
                async move {
                    let Some(id) = channel else { return Vec::new() };
                    let load = async {
                        let url = format!("/channel/{id}/shorts");
                        let home = engine.channel_detail(&url, None, log).await.ok()?;
                        let creator = home.page_header.as_ref().and_then(|header| header.title.clone());
                        let tab = home
                            .page_tabs
                            .iter()
                            .filter_map(|t| t.url.as_deref())
                            .find(|u| u.split('?').next() == Some(url.as_str()) && u.contains("params="));
                        let (page, dedicated) = if let Some(tab) = tab
                            && let Ok(page) = engine.channel_detail(tab, None, log).await
                        {
                            (page, true)
                        } else {
                            (home, false)
                        };
                        Some(
                            page.sections
                                .into_iter()
                                .flat_map(|s| s.items)
                                .filter(|i| {
                                    i.kind == "video"
                                        && !i.id.is_empty()
                                        && !i.live
                                        && !i.thumbs.is_empty()
                                        && (dedicated || i.thumbs.iter().any(|t| t.h > t.w))
                                })
                                .take(10)
                                .map(|mut clip| {
                                    if dedicated
                                        && clip.channel_title.as_deref().is_none_or(|title| title.trim().is_empty())
                                    {
                                        clip.channel_title = creator.clone();
                                    }
                                    clip
                                })
                                .collect::<Vec<_>>(),
                        )
                    };
                    tokio::time::timeout(std::time::Duration::from_secs(6), load)
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                }
            };
            let (mut a, mut b, mut c) = tokio::join!(fetch(0), fetch(1), fetch(2));
            if a.is_empty() && b.is_empty() && c.is_empty() {
                (a, b, c) = tokio::join!(fetch(3), fetch(4), fetch(5));
            }
            let mut clips = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for row in 0..10 {
                for channel in [&a, &b, &c] {
                    if let Some(clip) = channel.get(row)
                        && seen.insert(clip.id.clone())
                        && clips.len() < 15
                    {
                        clips.push(clip.clone());
                    }
                }
            }
            clips
        });
        cx.spawn(async move |this, cx| {
            if let Some(clips) = load.await {
                this.update(cx, |view, cx| {
                    if view.home_revision == revision {
                        view.shorts_drag.scroll().set_offset(point(px(0.), px(0.)));
                        view.shorts = clips;
                        #[cfg(debug_assertions)]
                        if std::env::var("YMUSIC_DEV_NOWPLAYING").is_ok_and(|v| v.starts_with("shorts:"))
                            && let Some(item) = view.shorts.first()
                        {
                            cx.emit(Play {
                                shorts: true,
                                item: item.clone(),
                                queue: Some(view.shorts.clone()),
                                shuffle: false,
                                playlist: None,
                                playlist_total: None,
                            });
                        }
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Subscribe / Unsubscribe from a channel item's menu, reported by notification.
    fn subscribe_channel(&mut self, channel_id: String, subscribe: bool, window: &mut Window, cx: &mut Context<Self>) {
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("channel-subscribe"));
        let request = on_core(cx, async move {
            let result = engine.subscribe_channel(&channel_id, subscribe, &log).await;
            if let Err(error) = &result {
                log.warn("subscribe from a channel item failed", Some(error));
            }
            result
        });
        cx.spawn_in(window, async move |_, cx| {
            let message = match request.await {
                Some(Ok(())) => t(if subscribe { Str::Subscribed } else { Str::Unsubscribed }).to_owned(),
                Some(Err(error)) => error_text(&error),
                None => return,
            };
            cx.update(|window, cx| window.push_notification(message, cx)).ok();
        })
        .detach();
    }

    fn append(&mut self, mut page: YtFeedPage) {
        if discovery(&self.source) {
            curate(&mut page);
        }
        self.page.sections.extend(page.sections);
        self.page.continuation = page.continuation;
    }

    fn open_item(&mut self, item: &YtFeedItem, queue: Option<Vec<YtFeedItem>>, cx: &mut Context<Self>) {
        let title = Some(SharedString::from(item.title.clone()));
        let source = match item.kind.as_str() {
            "video" => {
                // On a playlist page a tap plays the page's list from that video (the JVM playAll with
                // the page's queue source); elsewhere a section's own queue, or a radio.
                let playlist = self.playlist_url();
                let queue = if playlist.is_some() { Some(self.videos()) } else { queue };
                let playlist_total = self.playlist_total();
                cx.emit(Play { shorts: false, item: item.clone(), queue, shuffle: false, playlist, playlist_total });
                return;
            }
            "playlist" => item
                .url
                .as_deref()
                .map(|url| FeedSource::from_link(url).unwrap_or(FeedSource::Playlist(url.to_owned()))),
            "channel" => {
                item.url.as_deref().map(|url| FeedSource::from_link(url).unwrap_or(FeedSource::Channel(url.to_owned())))
            }
            _ => item.url.as_deref().and_then(FeedSource::from_link),
        };
        if let Some(source) = source {
            cx.emit(Navigate { source, title });
        }
    }

    pub fn open_link(&mut self, link: &str, title: Option<SharedString>, cx: &mut Context<Self>) {
        if let Some(source) = FeedSource::from_link(link) {
            cx.emit(Navigate { source, title });
        }
    }

    fn open_tab(&mut self, url: String, cx: &mut Context<Self>) {
        if let Some(source) = FeedSource::from_link(&url) {
            self.source = source;
            self.phase = Phase::Loading;
            self.fetch(None, false, cx);
        }
    }

    /// The Ctrl/Cmd+digit handler of a page with its own tab row (a channel's).
    pub fn select_page_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(url) = self.page.page_tabs.get(index).and_then(|tab| tab.url.clone()) {
            self.open_tab(url, cx);
        }
    }
}

/// A network failure is the user's environment, worth a warning; anything else is captured.
pub(crate) fn capture_unless_environmental(log: &Logger, error: &EngineError, message: &str) {
    if error.kind == ErrorKind::Network {
        log.warn(message, Some(error));
    } else {
        log.capture_error(message, error);
    }
}

/// What the user sees for a failure: a localized category, the server's own message, or the
/// generic message with the code to report.
pub fn error_text(error: &EngineError) -> String {
    match error.kind {
        ErrorKind::Network => t(Str::ErrorNetwork).to_owned(),
        _ => match error.details.as_ref().and_then(|details| details.user_message.clone()) {
            Some(message) => format!("{message} ({})", error.code),
            None => tf(Str::ErrorGeneric, &[&error.code]),
        },
    }
}

fn section_title(header: &YtSectionHeader) -> Option<String> {
    let localized = header.title_key.as_deref().and_then(|key| {
        Some(match key {
            "trending_music_videos" => Str::ChartTrendingMusicVideos,
            "top_songs" => Str::ChartTopSongs,
            "top_songs_daily" => Str::ChartTopSongsDaily,
            "top_songs_weekly" => Str::ChartTopSongsWeekly,
            "top_music_videos" => Str::ChartTopMusicVideos,
            "top_music_videos_daily" => Str::ChartTopMusicVideosDaily,
            "top_music_videos_weekly" => Str::ChartTopMusicVideosWeekly,
            "top_songs_on_shorts" => Str::ChartTopSongsOnShorts,
            "top_songs_on_shorts_daily" => Str::ChartTopSongsOnShortsDaily,
            "top_songs_on_shorts_weekly" => Str::ChartTopSongsOnShortsWeekly,
            "subscribed_channels" => Str::SectionSubscribedChannels,
            _ => return None,
        })
    });
    localized.map(|key| t(key).to_owned()).or_else(|| header.title.clone())
}

fn centered(content: impl IntoElement) -> Div {
    div().size_full().flex().items_center().justify_center().child(content)
}

impl FeedView {
    fn render_header(&self, header: &YtPageHeader, cx: &mut Context<Self>) -> AnyElement {
        match self.header_kind() {
            HeaderKind::Playlist => self.render_playlist_header(header, cx),
            HeaderKind::Channel => self.render_channel_header(header, cx),
            HeaderKind::Category => self.render_category_bar(cx),
            HeaderKind::Generic => self.render_generic_header(header, cx),
        }
    }

    /// Title and meta, then save · share ... the shuffle circle, over an inset divider.
    fn render_playlist_header(&self, header: &YtPageHeader, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let meta = [header.subtitle_line1.clone(), header.subtitle_line2.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let share = self.share_page();
        let has_videos = self.page.sections.iter().any(|section| section.items.iter().any(|item| item.kind == "video"));
        let mut actions = h_flex().px_4().py_2().gap_4().items_center();
        if let Some(saved) = header.saved.filter(|_| header.save_playlist_id.is_some()) {
            let label = t(if saved { Str::CdRemovePlaylistFromLibrary } else { Str::CdSavePlaylist });
            actions = actions.child(if self.header_busy {
                Spinner::new().into_any_element()
            } else {
                let save = action_icon(
                    "playlist-save",
                    auto_mirrored(if saved { MaterialIcon::PlaylistAddCheck } else { MaterialIcon::PlaylistAdd }),
                    label,
                )
                .selected(saved)
                .on_click(cx.listener(|view, _, window, cx| view.toggle_saved(window, cx)));
                self.actions.button(ACTION_SAVE, save, cx).into_any_element()
            });
        }
        let share = action_icon("playlist-share", MaterialIcon::ShareOutlined, t(Str::CdShare))
            .disabled(share.is_none())
            .on_click(move |_, window, cx| {
                if let Some(link) = share.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    window.push_notification(t(Str::LinkCopied), cx);
                }
            });
        actions = actions.child(self.actions.button(ACTION_SHARE, share, cx));
        let download = action_icon("playlist-download", MaterialIcon::FileDownloadOutlined, t(Str::CdDownload))
            .disabled(!has_videos)
            .on_click(cx.listener(|view, _, window, cx| {
                view.open_playlist_dialog(false, window, cx);
            }));
        actions = actions.child(self.actions.button(ACTION_DOWNLOAD, download, cx));
        let local = action_icon("playlist-local", MaterialIcon::LibraryAddOutlined, t(Str::LocalPlaylistCreate))
            .disabled(!has_videos)
            .on_click(cx.listener(|view, _, window, cx| {
                view.open_playlist_dialog(true, window, cx);
            }));
        actions = actions.child(self.actions.button(ACTION_LOCAL, local, cx));
        actions = actions.child(div().flex_1()).child(
            self.actions
                .item(
                    ACTION_SHUFFLE,
                    div().id("playlist-shuffle").role(Role::Button).aria_label(t(Str::ShuffleAll)),
                    cx,
                )
                .size(px(46.))
                .flex_shrink_0()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.primary)
                .text_color(theme.primary_foreground)
                .when(has_videos, |circle| circle.cursor_pointer())
                .when(!has_videos, |circle| circle.opacity(0.5))
                .child(Icon::new(MaterialIcon::Shuffle).size(px(20.)))
                .on_click(cx.listener(|view, _, _, cx| view.play_all(true, cx))),
        );
        v_flex()
            .child(
                v_flex()
                    .px_4()
                    .pt_2()
                    .gap_1()
                    .when_some(header.title.clone(), |column, title| {
                        column.child(div().text_xl().font_semibold().child(title))
                    })
                    .when(!meta.is_empty(), |column| {
                        column.child(div().text_sm().text_color(theme.muted_foreground).child(meta))
                    }),
            )
            .child(actions)
            .child(div().mx_4().mb_2().h(px(1.)).bg(cx.global::<StackTones>().near))
            .into_any_element()
    }

    /// The banner (when there is one), then avatar, name, meta and Subscribe.
    fn render_channel_header(&self, header: &YtPageHeader, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let avatar = thumb_request_sources(&header.thumbs);
        let banner = thumb_request_sources(&header.banner);
        let meta = [header.subtitle_line1.clone(), header.subtitle_line2.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let subscribe = header.subscribed.filter(|_| header.channel_id.is_some()).map(|subscribed| {
            let label = t(if subscribed { Str::Subscribed } else { Str::Subscribe });
            let pill = Button::new("subscribe").rounded_full().label(label).busy(self.header_busy);
            let pill = if subscribed { pill.outline() } else { pill.primary() };
            let pill = pill.on_click(cx.listener(|view, _, window, cx| view.toggle_subscribed(window, cx)));
            self.actions.button(ACTION_SUBSCRIBE, pill, cx)
        });
        v_flex()
            .when_some(banner, |column, request| {
                column.child(
                    div()
                        .mx_4()
                        .mt_2()
                        .h(px(96.))
                        .rounded(px(12.))
                        .overflow_hidden()
                        .bg(theme.secondary)
                        .child(async_image_of(Some(request)).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover)),
                )
            })
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .items_center()
                    .when_some(avatar, |row, request| {
                        row.child(
                            async_image_of(Some(request))
                                .size(px(64.))
                                .rounded_full()
                                .object_fit(ObjectFit::Cover)
                                .flex_shrink_0(),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .when_some(header.title.clone(), |column, title| {
                                column.child(div().font_semibold().truncate().child(title))
                            })
                            .when(!meta.is_empty(), |column| {
                                column.child(
                                    div()
                                        .pt(px(2.))
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(meta),
                                )
                            }),
                    )
                    .children(subscribe),
            )
            .into_any_element()
    }

    /// Play all (filled) and Shuffle all (outlined) pills.
    fn render_category_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .child(
                self.actions.button(
                    ACTION_PLAY_ALL,
                    Button::new("play-all")
                        .primary()
                        .rounded_full()
                        .icon(MaterialIcon::PlayArrow)
                        .label(t(Str::PlayAll))
                        .on_click(cx.listener(|view, _, _, cx| view.play_all(false, cx))),
                    cx,
                ),
            )
            .child(
                self.actions.button(
                    ACTION_SHUFFLE_ALL,
                    Button::new("shuffle-all")
                        .outline()
                        .rounded_full()
                        .icon(MaterialIcon::Shuffle)
                        .label(t(Str::ShuffleAll))
                        .on_click(cx.listener(|view, _, _, cx| view.play_all(true, cx))),
                    cx,
                ),
            )
            .into_any_element()
    }

    fn render_generic_header(&self, header: &YtPageHeader, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let avatar = thumb_request_sources(&header.thumbs);
        h_flex()
            .px_4()
            .pt_2()
            .gap_4()
            .pb_2()
            .when_some(avatar, |row, request| {
                row.child(
                    async_image_of(Some(request))
                        .size(px(88.))
                        .rounded_full()
                        .object_fit(ObjectFit::Cover)
                        .flex_shrink_0(),
                )
            })
            .child(
                v_flex()
                    .gap_1()
                    .min_w_0()
                    .when_some(header.title.clone(), |column, title| {
                        column.child(div().text_xl().font_semibold().child(title))
                    })
                    .when_some(header.subtitle_line1.clone(), |column, line| {
                        column.child(div().text_sm().text_color(theme.muted_foreground).child(line))
                    })
                    .when_some(header.subtitle_line2.clone(), |column, line| {
                        column.child(div().text_sm().text_color(theme.muted_foreground).child(line))
                    }),
            )
            .into_any_element()
    }
}

/// Grid and list geometry for a feed this wide (measured as if the rail were expanded).
#[derive(Clone, Copy)]
struct Bands {
    columns: usize,
    margin: f32,
    gutter: f32,
    /// List thumbnails: square below 320 wide, 16:9 below [`GRID_MIN`].
    square: bool,
}

/// The narrowest a grid card may render; the column count is however many of these fit.
const CARD_MIN: f32 = 228.;
const COMPACT_MARGIN: f32 = 16.;
const COMPACT_GUTTER: f32 = 8.;
/// Where the grid starts: two [`CARD_MIN`] cards fit at the compact margin and gutter.
const GRID_MIN: f32 = 2. * CARD_MIN + COMPACT_GUTTER + 2. * COMPACT_MARGIN;
/// The sort menu, after any chip.
const CHIPS_SORT: usize = 63;
/// The page header's buttons, the empty state's and the failed Show more's text and buttons, as
/// focus stops.
const ACTION_SAVE: usize = 0;
const ACTION_SHARE: usize = 1;
const ACTION_DOWNLOAD: usize = 2;
const ACTION_LOCAL: usize = 3;
const ACTION_SHUFFLE: usize = 4;
const ACTION_SUBSCRIBE: usize = 5;
const ACTION_PLAY_ALL: usize = 6;
const ACTION_SHUFFLE_ALL: usize = 7;
const ACTION_RELOAD: usize = 8;
const ACTION_SEARCH: usize = 9;
const ACTION_RETRY_MORE: usize = 10;
/// The page's Show more, after any chip.
const CHIPS_SHOW_MORE: usize = 64;
/// A grid card ⋮'s hit circle; its end overhangs into the card inset to bring the glyph to the edge.
const GRID_MENU_HIT: f32 = 32.;
const ROW_GAP: f32 = 16.;
const FEED_ROW_ESTIMATE: f32 = 112.;
const CAROUSEL_CELL: f32 = 80.;

impl Bands {
    fn for_width(width: f32) -> Self {
        let (margin, gutter) = if width >= 840. { (24., 16.) } else { (COMPACT_MARGIN, COMPACT_GUTTER) };
        let columns = if width < GRID_MIN {
            1
        } else {
            (((width - 2. * margin + gutter) / (CARD_MIN + gutter)).floor() as usize).max(2)
        };
        Self { columns, margin, gutter, square: width < 320. }
    }

    fn inset(&self) -> f32 {
        self.gutter / 2.
    }
}

/// The feed's width as the JVM app measures it: the window, less the expanded rail in rail mode.
pub fn feed_width(window: &Window) -> f32 {
    let viewport = window.viewport_size();
    let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
    if width >= 750. && height >= 480. { width - crate::shell::RAIL_EXPANDED } else { width }
}

/// What a screen reader says for a card or row.
fn item_label(item: &YtFeedItem, downloaded: bool) -> String {
    let kind = match item.kind.as_str() {
        "playlist" if item.album => t(Str::A11yKindAlbum),
        "playlist" => t(Str::A11yKindPlaylist),
        "channel" => t(Str::A11yKindChannel),
        _ if item.live => t(Str::A11yKindLive),
        _ if item.music_video => t(Str::A11yKindMusicVideo),
        _ => t(Str::A11yKindVideo),
    };
    [
        Some(item.title.clone()),
        item.subtitle_line1.clone(),
        item.subtitle_line2.clone(),
        item.duration.clone(),
        Some(kind.to_owned()),
        downloaded.then(|| t(Str::A11yDownloaded).to_owned()),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(", ")
}

fn subtitle(item: &YtFeedItem) -> Option<String> {
    let parts: Vec<String> = [item.subtitle_line1.clone(), item.subtitle_line2.clone()].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn badge(item: &YtFeedItem) -> Option<String> {
    if item.live {
        return Some(t(Str::BadgeLive).to_owned());
    }
    match item.kind.as_str() {
        "playlist" => item.item_count.clone(),
        _ => item.duration.clone(),
    }
}

/// The two card edges peeking up-right behind a `width` × `height` playlist list thumbnail, each
/// shifted by its offset and shrunk on every side (JVM `drawPlaylistStack`).
fn playlist_stack(width: f32, height: f32, tones: StackTones) -> [Div; 2] {
    let layer = |offset: f32, shrink: f32, color: Hsla| {
        div()
            .absolute()
            .left(px(offset + shrink))
            .top(px(shrink - offset))
            .w(px(width - 2. * shrink))
            .h(px(height - 2. * shrink))
            .rounded(px(6.))
            .bg(color)
    };
    [layer(8., 2., tones.far), layer(4., 1., tones.near)]
}

/// The next card's edge over a playlist grid thumbnail, 4 tall in the card's top inset (JVM
/// `FeedGridCard`); its lower half hides under the art.
fn playlist_tab(color: Hsla) -> Div {
    // Compose scales the tab's 6dp top corners down to its 4dp height.
    div().absolute().top(px(-4.)).left(px(6.)).right(px(6.)).h(px(8.)).rounded_t(px(4.)).bg(color)
}

impl FeedView {
    fn downloaded(&self, item: &YtFeedItem, cx: &App) -> bool {
        item.kind == "video"
            && (self.offline.read(cx).contains(&item.id)
                || (self.is_music_page() && self.offline.read(cx).songs.matches(item)))
    }

    fn more_button(&self, menu: &ItemMenu, key: (&'static str, usize), hit: f32, cx: &mut Context<Self>) -> AnyElement {
        let glyph = Icon::new(MaterialIcon::MoreVert).text_color(cx.theme().muted_foreground);
        let more = sized_action_icon(key, glyph, t(Str::CdMore), ICON, hit);
        menu.dropdown(self.focus.menu_button(key.1, more, cx), Anchor::TopRight).into_any_element()
    }

    fn item_menu(&self, item: &YtFeedItem, cx: &mut Context<Self>) -> ItemMenu {
        let view = cx.entity().downgrade();
        let target = item.clone();
        let top_tracks = matches!(self.source, FeedSource::TopTracks);
        let downloaded = self.downloaded(item, cx);
        let signed_in = crate::account::AccountController::global(cx).read(cx).signed_in;
        let channel_id = (item.kind == "channel" && signed_in)
            .then(|| item.channel_id.clone().unwrap_or_else(|| item.id.clone()))
            .filter(|id| !id.is_empty());
        ItemMenu::new(move |mut menu, _, cx| {
            let video = target.kind == "video";
            let live_locked = crate::ymix_live::live_locked(cx);
            let mut actions: Vec<(Str, MenuAction)> = Vec::new();
            if video {
                actions.push((Str::MenuPlaySingle, MenuAction::PlaySingle));
                actions.push((Str::MenuStartRadio, MenuAction::Feed(FeedAction::Radio)));
                actions.push((Str::QueueNext, MenuAction::Feed(FeedAction::QueueNext)));
                actions.push((Str::QueueLast, MenuAction::Feed(FeedAction::QueueLast)));
                if !target.live {
                    actions.push((Str::DownloadTitle, MenuAction::Feed(FeedAction::Download)));
                }
                actions.push((Str::CdAddToPlaylist, MenuAction::AddToPlaylist));
            }
            if target.remove_token.is_some() {
                actions.push((Str::MenuRemoveFromPlaylist, MenuAction::RemoveFromPlaylist));
            }
            if channel_id.is_some() {
                actions.push((Str::Subscribe, MenuAction::Subscribe(true)));
                actions.push((Str::Unsubscribe, MenuAction::Subscribe(false)));
            }
            if share_link(&target).is_some() {
                actions.push((Str::CdShare, MenuAction::Share));
            }
            if video && top_tracks {
                actions.push((Str::MenuRemove, MenuAction::RemoveFromTop));
            }
            for (label, action) in actions {
                let (view, item) = (view.clone(), target.clone());
                let queues = matches!(action, MenuAction::Feed(FeedAction::QueueNext | FeedAction::QueueLast));
                menu = menu.item(PopupMenuItem::new(t(label)).disabled(queues && live_locked).on_click(
                    move |_, window, cx| {
                        let item = item.clone();
                        view.update(cx, |view, cx| view.menu_action(item, action, window, cx)).ok();
                    },
                ));
            }
            // Kept last: quickest to reach with a screen reader (#340).
            if video && !target.live {
                let item = target.clone();
                let label = tf(Str::QuickDownloadMenu, &[&saved_preset(cx).short_label()]);
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    crate::quick_download::launch(DownloadTarget::from_feed(&item), window, cx);
                }));
            }
            if video && downloaded {
                let video_id = target.id.clone();
                menu = menu.separator().label(t(Str::SectionLibrary)).item(
                    PopupMenuItem::new(t(Str::CdAddToPlaylist)).on_click(move |_, window, cx| {
                        crate::library_playlist::AddToLocalPlaylist::open(vec![video_id.clone()], None, window, cx);
                    }),
                );
            }
            menu
        })
    }

    /// Takes the item off the viewer's own playlist, then off this page.
    fn remove_from_playlist(&mut self, item: YtFeedItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = item.remove_token.clone() else { return };
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("yt-playlist"));
        let request = on_core(cx, async move { engine.remove_from_playlist(&token, &log).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            this.update_in(cx, |view, window, cx| {
                match result {
                    Some(Ok(())) => {
                        for section in &mut view.page.sections {
                            section.items.retain(|kept| kept.remove_token != item.remove_token);
                        }
                        window.push_notification(t(Str::YtPlaylistRemovedVideo), cx);
                    }
                    Some(Err(error)) => window.push_notification(error_text(&error), cx),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn menu_action(&mut self, item: YtFeedItem, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            MenuAction::PlaySingle => cx.emit(Play {
                shorts: false,
                item: item.clone(),
                queue: Some(vec![item]),
                shuffle: false,
                playlist: None,
                playlist_total: None,
            }),
            MenuAction::Feed(action) => cx.emit(ItemAction { item, action }),
            MenuAction::Share => {
                if let Some(link) = share_link(&item) {
                    cx.write_to_clipboard(ClipboardItem::new_string(link));
                    window.push_notification(t(Str::LinkCopied), cx);
                }
            }
            MenuAction::AddToPlaylist => crate::yt_playlist::AddToPlaylist::open(item.id, window, cx),
            MenuAction::RemoveFromPlaylist => self.remove_from_playlist(item, window, cx),
            MenuAction::Subscribe(subscribe) => {
                let channel_id = item.channel_id.clone().unwrap_or(item.id);
                self.subscribe_channel(channel_id, subscribe, window, cx);
            }
            MenuAction::RemoveFromTop => {
                let history = cx.global::<AppGraph>().history.clone();
                let id = item.id.clone();
                let removed =
                    on_core(cx, async move { tokio::task::spawn_blocking(move || history.delete_youtube(&id)).await });
                cx.spawn(async move |this, cx| {
                    if let Some(Ok(Err(error))) = removed.await {
                        this.update(cx, |_, cx| {
                            cx.global::<AppGraph>().log.warn("top track removal failed", Some(&error))
                        })
                        .ok();
                    }
                    this.update(cx, |view, cx| view.reload(cx)).ok();
                })
                .detach();
            }
        }
    }

    /// The `position`th item of its section's list, `id.1` its index on the page.
    fn clickable(
        &self,
        id: (&'static str, usize),
        position: usize,
        item: &YtFeedItem,
        queue: Option<std::rc::Rc<Vec<YtFeedItem>>>,
        row: Option<ScrollHandle>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let clicked = item.clone();
        let theme = cx.theme();
        let element = list_item(div().id(id), position)
            .aria_label(item_label(item, self.downloaded(item, cx)))
            .cursor_pointer()
            .rounded(px(12.))
            .hover(|style| style.bg(theme.primary.opacity(HOVER_ALPHA)))
            .on_click(cx.listener(move |view, _, _, cx| {
                let queue =
                    queue.as_ref().map(|items| items.iter().filter(|item| item.kind == "video").cloned().collect());
                view.open_item(&clicked, queue, cx)
            }));
        self.focus.item_in(id.1, element, row, cx)
    }

    /// A grid card: 16:9 thumbnail on top, title and subtitle below with the ⋮ menu beside them;
    /// a channel is a centered avatar instead.
    fn render_card(
        &self,
        item: &YtFeedItem,
        index: usize,
        position: usize,
        bands: Bands,
        queue: Option<std::rc::Rc<Vec<YtFeedItem>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hit = if item.kind == "channel" { HIT } else { GRID_MENU_HIT };
        let menu = self.item_menu(item, cx);
        let more = self.more_button(&menu, ("card-more", index), hit, cx);
        let card = self
            .clickable(("feed-card", index), position, item, queue, None, cx)
            .flex_1()
            .min_w_0()
            .p(px(bands.inset()));
        if item.kind == "channel" {
            let card = card
                .relative()
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(div().size(px(76.)).rounded_full().overflow_hidden().bg(theme.secondary).when_some(
                            thumb_request_sources(&item.thumbs),
                            |frame, request| {
                                frame.child(
                                    async_image_of(Some(request))
                                        .size_full()
                                        .rounded_full()
                                        .object_fit(ObjectFit::Cover),
                                )
                            },
                        ))
                        .child(div().pt_1().text_base().font_semibold().truncate().child(item.title.clone()))
                        .when_some(subtitle(item), |column, line| {
                            column.child(div().text_sm().text_color(theme.muted_foreground).truncate().child(line))
                        }),
                )
                .child(div().absolute().top_0().right_0().child(more));
            return on_right_click(card, Some(&menu)).into_any_element();
        }
        if self.source == FeedSource::Home && item.kind == "video" {
            let art = div()
                .relative()
                .w_full()
                .aspect_ratio(16. / 9.)
                .rounded(px(18.))
                .overflow_hidden()
                .bg(rgb(0x24191d))
                .when_some(thumb_request_sources(&item.thumbs), |frame, req| {
                    frame.child(async_image_of(Some(req)).size_full().rounded(px(18.)).object_fit(ObjectFit::Cover))
                })
                .child(div().absolute().inset_0().rounded(px(18.)).border_1().border_color(white().opacity(0.14)).bg(
                    linear_gradient(
                        180.,
                        linear_color_stop(black().opacity(0.), 0.14),
                        linear_color_stop(black().opacity(0.96), 1.),
                    ),
                ))
                .when_some(badge(item), |d, time| {
                    d.child(
                        div()
                            .absolute()
                            .top_2()
                            .right_2()
                            .rounded_full()
                            .px_2()
                            .py_1()
                            .bg(black().opacity(0.76))
                            .text_color(white())
                            .text_xs()
                            .child(time),
                    )
                })
                .when(self.downloaded(item, cx), |d| d.child(offline_mark(theme.primary, 13.)))
                .child(
                    h_flex()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .pl_3()
                        .pr_1()
                        .pb_2()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .text_color(white())
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .line_height(px(18.))
                                        .line_clamp(2)
                                        .child(item.title.clone()),
                                )
                                .when_some(subtitle(item), |d, text| {
                                    d.child(div().text_xs().text_color(rgb(0xe2dce0)).truncate().child(text))
                                }),
                        )
                        .child(more),
                );
            return on_right_click(card.child(art), Some(&menu)).into_any_element();
        }
        let stack_tab = (item.kind == "playlist" && !self.is_music_page()).then(|| cx.global::<StackTones>().tab);
        let thumbnail = div()
            .relative()
            .w_full()
            .aspect_ratio(if self.is_music_page() && !item.music_video { 1. } else { 16. / 9. })
            .rounded(px(13.))
            .overflow_hidden()
            .bg(theme.secondary)
            .when_some(thumb_request_sources(&item.thumbs), |frame, request| {
                frame.child(async_image_of(Some(request)).size_full().rounded(px(13.)).object_fit(ObjectFit::Cover))
            })
            .when(self.downloaded(item, cx), |frame| frame.child(offline_mark(theme.primary, 13.)))
            .when_some(badge(item), |frame, text| {
                frame.child(
                    div()
                        .absolute()
                        .bottom_1()
                        .right_1()
                        .px(px(5.))
                        .py(px(2.))
                        .rounded(px(3.))
                        .bg(black().opacity(0.75))
                        .text_xs()
                        .font_semibold()
                        .text_color(white())
                        .child(text),
                )
            });
        let card = card
            .child(
                div()
                    .relative()
                    .w_full()
                    .when_some(stack_tab, |art, color| art.child(playlist_tab(color)))
                    .child(thumbnail),
            )
            .child(
                h_flex()
                    .pt_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_base().font_semibold().line_clamp(2).child(item.title.clone()))
                            .when_some(subtitle(item), |column, line| {
                                column.child(div().text_sm().text_color(theme.muted_foreground).truncate().child(line))
                            }),
                    )
                    .child({
                        let slot = div().mt(px(5.)).child(more);
                        if ym_i18n::is_rtl() { slot.ml(px(-bands.inset())) } else { slot.mr(px(-bands.inset())) }
                    }),
            );
        on_right_click(card, Some(&menu)).into_any_element()
    }

    /// A list row: thumbnail (square, 16:9, or a channel circle), then title and subtitle, ⋮ at the end.
    fn render_row(
        &self,
        item: &YtFeedItem,
        index: usize,
        position: usize,
        bands: Bands,
        queue: Option<std::rc::Rc<Vec<YtFeedItem>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let menu = self.item_menu(item, cx);
        let more = self.more_button(&menu, ("row-more", index), HIT, cx);
        let music = self.is_music_page();
        let (width, height, round) = match item.kind.as_str() {
            _ if music => (52., 52., item.kind == "channel"),
            "channel" => (74., 74., true),
            _ if bands.square => (92., 92., false),
            _ => (160., 90., false),
        };
        let stack = (item.kind == "playlist").then(|| playlist_stack(width, height, *cx.global::<StackTones>()));
        let thumbnail = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.secondary)
            .when(round, |frame| frame.rounded_full())
            .when(!round, |frame| frame.rounded(px(6.)))
            .when_some(thumb_request_sources(&item.thumbs), |frame, request| {
                let picture = async_image_of(Some(request)).size_full().object_fit(ObjectFit::Cover);
                frame.child(if round { picture.rounded_full() } else { picture.rounded(px(6.)) })
            })
            .when(self.downloaded(item, cx), |frame| frame.child(offline_mark(theme.primary, 6.)))
            .when_some(badge(item).filter(|_| !round && !music), |frame, text| {
                frame.child(
                    div()
                        .absolute()
                        .bottom_1()
                        .right_1()
                        .px(px(5.))
                        .py(px(2.))
                        .rounded(px(3.))
                        .bg(black().opacity(0.75))
                        .text_xs()
                        .text_color(white())
                        .child(text),
                )
            });
        let row = self.clickable(("feed-row", index), position, item, queue, None, cx).flex_1().min_w_0().child(
            h_flex()
                .pl_4()
                .pr_1()
                .py(px(if music { 6. } else { 10. }))
                .gap_4()
                .items_center()
                .when(music && matches!(self.source, FeedSource::MusicBrowse(_)) && item.kind == "video", |row| {
                    row.child(
                        div()
                            .w(px(26.))
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{:02}", position + 1)),
                    )
                })
                .child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .w(px(width))
                        .h(px(height))
                        .children(stack.into_iter().flatten())
                        .child(thumbnail),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .line_clamp(if music {
                                    1
                                } else if bands.square {
                                    2
                                } else {
                                    3
                                })
                                .child(item.title.clone()),
                        )
                        .when_some(subtitle(item), |column, line| {
                            column.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .line_clamp(if music { 1 } else { 2 })
                                    .child(line),
                            )
                        }),
                )
                .when(
                    music
                        && matches!(self.source, FeedSource::MusicBrowse(_) | FeedSource::MusicLibrary)
                        && item.kind == "video"
                        && !item.live,
                    |row| {
                        if self.downloaded(item, cx) {
                            row.child(div().text_xs().text_color(rgb(0xff6385)).child("Saved"))
                        } else {
                            let target = DownloadTarget::from_feed(item);
                            row.child(
                                sized_action_icon(
                                    ("save-song", index),
                                    MaterialIcon::FileDownloadOutlined,
                                    "Download audio",
                                    20.,
                                    34.,
                                )
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    crate::quick_download::save_song(target.clone(), window, cx);
                                }),
                            )
                        }
                    },
                )
                .when_some(item.duration.clone().filter(|_| music), |row, time| {
                    row.child(div().text_xs().text_color(theme.muted_foreground).child(time))
                })
                .child(more),
        );
        on_right_click(row, Some(&menu)).into_any_element()
    }

    /// Accent tick, optional avatar, title, count, then "View all" or the collapse chevron.
    fn render_section_header(
        &self,
        header: Option<&YtSectionHeader>,
        section_index: usize,
        collapsible: bool,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let title = header.and_then(section_title);
        let avatar = header.and_then(|header| thumb_request_sources(&header.icon_thumbs));
        let count = header.and_then(|header| header.count.clone());
        let cta = header.and_then(|header| header.cta_deeplink.clone().zip(header.cta_text.clone()));
        h_flex()
            .px_4()
            .pt_4()
            .pb_2()
            .gap_2()
            .items_center()
            .child(div().w(px(4.)).h(px(16.)).rounded_sm().bg(
                if self.source == FeedSource::Home || self.is_music_page() {
                    rgb(0xff324a).into()
                } else {
                    theme.primary
                },
            ))
            .when_some(avatar, |row, request| {
                row.child(async_image_of(Some(request)).size(px(26.)).rounded_full().object_fit(ObjectFit::Cover))
            })
            .child(
                match title.clone() {
                    Some(title) => heading(("section-title", section_index), 2, title),
                    None => div().id(("section-title", section_index)),
                }
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(16.5))
                .font_bold(),
            )
            .when_some(count, |row, count| row.child(div().text_sm().text_color(theme.muted_foreground).child(count)))
            .when_some(cta.filter(|_| !collapsible), |row, (link, label)| {
                let title = title.clone().map(SharedString::from);
                let button = Button::new(("cta", section_index))
                    .ghost()
                    .small()
                    .label(label)
                    .icon(auto_mirrored(MaterialIcon::KeyboardArrowRight))
                    .on_click(cx.listener(move |view, _, _, cx| view.open_link(&link, title.clone(), cx)));
                row.child(self.controls.button(section_index * 3, button, cx))
            })
            .when(collapsible, |row| {
                let chevron = Icon::new(MaterialIcon::KeyboardArrowDown)
                    .when(expanded, |chevron| chevron.rotate(percentage(0.5)))
                    .text_color(theme.muted_foreground);
                let label = t(if expanded { Str::CdCollapse } else { Str::CdExpand });
                let button = sized_action_icon(("collapse", section_index), chevron, label, 20., HIT)
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_section(section_index, cx)));
                row.child(self.controls.button(section_index * 3 + 1, button, cx))
            })
            .into_any_element()
    }

    fn new_rows(&self) -> LazyRows {
        LazyRows::new(self.scroll.clone(), FEED_ROW_ESTIMATE)
    }

    fn toggle_section(&mut self, section_index: usize, cx: &mut Context<Self>) {
        if !self.expanded.remove(&section_index) {
            self.expanded.insert(section_index);
        }
        cx.notify();
    }

    /// A section's Show more (N) / Show less: expanding focuses the first revealed item, collapsing
    /// keeps focus on the toggle and scrolls it back into view.
    fn toggle_more(
        &mut self,
        section_index: usize,
        first_revealed: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expanding = !self.expanded.contains(&section_index);
        self.toggle_section(section_index, cx);
        if expanding {
            window.focus(&self.focus.handle(first_revealed, cx), cx);
        } else {
            self.controls.reveal(section_index * 3 + 2, cx);
        }
    }

    fn render_section(
        &self,
        section: &ym_engine::yt::YtSection,
        section_index: usize,
        first_item: usize,
        bands: Bands,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let expanded = self.expanded.contains(&section_index);
        let title = section.header.as_ref().and_then(section_title).map(SharedString::from);
        let mut block = v_flex().w_full();
        if section_index > 0 {
            block = block.child(div().px_4().pt_4().child(div().h(px(1.)).w_full().bg(theme.border)));
        }
        if section.header.is_some() || section.collapsible {
            block = block.child(self.render_section_header(
                section.header.as_ref(),
                section_index,
                section.collapsible,
                expanded,
                cx,
            ));
        }
        let tracks =
            self.is_music_page() && section.items.iter().all(|item| item.kind == "video") && section.layout != "tags";
        let queue =
            (tracks || section.play_mode.as_deref() == Some("queue")).then(|| std::rc::Rc::new(section.items.clone()));
        let collapsed = collapsed_count(section, bands);
        let shown = self.shown_count(section, section_index, bands);
        match section.layout.as_str() {
            "tags" => {
                let stops = self.focus.list_stops(first_item..first_item + shown, window, cx);
                let mut pills = h_flex().id(("section-items", section_index)).flex_wrap().gap_2().px_4().py_1();
                for (offset, item) in section.items.iter().take(shown).enumerate() {
                    let link = item.url.clone();
                    let title = SharedString::from(item.title.clone());
                    let tag = Button::new(("tag", first_item + offset))
                        .small()
                        .outline()
                        .rounded_full()
                        .label(item.title.clone())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(link) = &link {
                                view.open_link(link, Some(title.clone()), cx);
                            }
                        }));
                    pills = pills.child(self.focus.button(first_item + offset, tag, cx));
                }
                if section.collapsible && section.items.len() > collapsed {
                    let label = if expanded {
                        t(Str::ShowLess).to_owned()
                    } else {
                        tf(Str::ShowMoreN, &[&(section.items.len() - collapsed)])
                    };
                    let more = Button::new(("tags-more", section_index))
                        .small()
                        .outline()
                        .rounded_full()
                        .label(label)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.toggle_more(section_index, first_item + collapsed, window, cx)
                        }));
                    pills = pills.child(self.controls.button(section_index * 3 + 2, more, cx));
                }
                return block.child(stops.wrap(pills, title, cx)).into_any_element();
            }
            "carousel" => {
                let drag = self.carousel_drags.borrow_mut().entry(section_index).or_default().clone();
                let row_scroll = drag.scroll().clone();
                let stops = self.focus.list_stops(first_item..first_item + section.items.len(), window, cx);
                let cells = self
                    .carousel_rows
                    .borrow_mut()
                    .entry(section_index)
                    .or_insert_with(|| LazyRows::horizontal(row_scroll.clone(), CAROUSEL_CELL))
                    .clone();
                let cells = cells.render(section.items.len(), 4., stops.kept(), window, |offset| {
                    let item = &section.items[offset];
                    self.clickable(("carousel", first_item + offset), offset, item, None, Some(row_scroll.clone()), cx)
                        .w(px(CAROUSEL_CELL))
                        .flex_shrink_0()
                        .p_1()
                        .child(
                            v_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div().size(px(64.)).rounded_full().overflow_hidden().bg(theme.secondary).when_some(
                                        thumb_request_sources(&item.thumbs),
                                        |frame, request| {
                                            frame.child(
                                                async_image_of(Some(request))
                                                    .size_full()
                                                    .rounded_full()
                                                    .object_fit(ObjectFit::Cover),
                                            )
                                        },
                                    ),
                                )
                                .child(div().w_full().text_xs().text_center().truncate().child(item.title.clone())),
                        )
                        .into_any_element()
                });
                let row = h_flex()
                    .id(("carousel-scroll", section_index))
                    .track_scroll(&row_scroll)
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .px_3()
                    .child(cells);
                return block.child(drag.wrap(stops.wrap(row, title, cx))).into_any_element();
            }
            _ => {}
        }
        let items = &section.items[..shown];
        let stops = self.focus.list_stops(first_item..first_item + shown, window, cx);
        let columns = if tracks {
            if matches!(self.source, FeedSource::MusicBrowse(_)) { 1 } else { (bands.columns / 2).clamp(1, 3) }
        } else {
            bands.columns
        };
        let lines = shown.div_ceil(columns);
        let kept: Vec<usize> = stops.kept().into_iter().map(|position| position / columns).collect();
        let rows = self.section_rows.borrow_mut().entry(section_index).or_insert_with(|| self.new_rows()).clone();
        let inset = bands.inset();
        let list = rows
            .render(lines, 0., kept, window, |line| {
                if columns == 1 {
                    return self.render_row(&items[line], first_item + line, line, bands, queue.clone(), cx);
                }
                let chunk = &items[line * columns..((line + 1) * columns).min(shown)];
                let mut row = h_flex()
                    .w_full()
                    .items_start()
                    .px(px(bands.margin - inset))
                    .pb(px(if tracks { 0. } else { ROW_GAP - 2. * inset }))
                    .gap(px(bands.gutter - 2. * inset));
                for (offset, item) in chunk.iter().enumerate() {
                    let position = line * columns + offset;
                    row = row.child(if tracks {
                        self.render_row(item, first_item + position, position, bands, queue.clone(), cx)
                    } else {
                        self.render_card(item, first_item + position, position, bands, queue.clone(), cx)
                    });
                }
                for _ in chunk.len()..columns {
                    row = row.child(div().flex_1().min_w_0());
                }
                row.into_any_element()
            })
            .id(("section-items", section_index));
        block = block.child(stops.wrap(list, title, cx));
        if section.collapsible && section.items.len() > collapsed {
            let label = if expanded {
                t(Str::ShowLess).to_owned()
            } else {
                tf(Str::ShowMoreN, &[&(section.items.len() - collapsed)])
            };
            let more = Button::new(("section-more", section_index))
                .outline()
                .rounded_full()
                .w_full()
                .label(label)
                .icon(
                    Icon::new(MaterialIcon::KeyboardArrowDown)
                        .when(expanded, |chevron| chevron.rotate(percentage(0.5))),
                )
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.toggle_more(section_index, first_item + collapsed, window, cx)
                }));
            block = block.child(
                div().px(px(bands.margin)).child(self.controls.button(section_index * 3 + 2, more, cx).w_full()),
            );
        }
        block.into_any_element()
    }
}

/// How many items a collapsible section shows collapsed: ten tags, or columns x rows, rows from the
/// engine's ladder or 4/3/2.
fn collapsed_count(section: &ym_engine::yt::YtSection, bands: Bands) -> usize {
    if section.layout == "tags" {
        return 10;
    }
    let ladder: Vec<usize> = if section.collapsed_rows.is_empty() {
        vec![4, 3, 2]
    } else {
        section.collapsed_rows.iter().map(|rows| (*rows).max(1) as usize).collect()
    };
    let rows = ladder.get(bands.columns - 1).or(ladder.last()).copied().unwrap_or(2);
    bands.columns * rows
}

impl FeedView {
    /// The JVM app's `EmptyState`: centred in the rest of the page, a picture, the source's own
    /// title, its message or this surface's, then Reload (Home leads with Search videos instead).
    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let (muted, ink) = (cx.theme().muted_foreground, cx.theme().foreground);
        let message = self.page.empty_message.clone().unwrap_or_else(|| self.source.empty_message().to_owned());
        // Material's filled / outlined button: a 40 px pill.
        let pill = |button: Button| button.h(px(40.)).px_6().rounded_full();
        let reload = pill(Button::new("empty-reload"))
            .label(t(Str::Reload))
            .on_click(cx.listener(|view, _, _, cx| view.reload(cx)));
        let actions = if self.source == FeedSource::Home {
            let search = pill(Button::new("empty-search"))
                .primary()
                .label(t(Str::SearchVideos))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestSearch)));
            h_flex()
                .gap_2()
                .child(self.actions.button(ACTION_RELOAD, reload.outline().icon(MaterialIcon::Refresh), cx))
                .child(self.actions.button(ACTION_SEARCH, search, cx))
        } else {
            h_flex().child(self.actions.button(ACTION_RELOAD, reload.primary(), cx))
        };
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .child(div().pb_1().child(Icon::new(MaterialIcon::InboxOutlined).size(px(52.)).text_color(muted)))
                    .when_some(self.page.empty_title.clone(), |empty, title| {
                        empty.child(
                            heading("empty-title", 2, title).text_base().font_semibold().text_color(ink).text_center(),
                        )
                    })
                    .child(
                        match &self.page.empty_title {
                            Some(title) => {
                                announced_as("empty-message", message.clone(), format!("{title}. {message}"))
                            }
                            None => announced("empty-message", message),
                        }
                        .text_center()
                        .text_color(muted),
                    )
                    .child(actions.pt_2()),
            )
            .into_any_element()
    }

    /// The server sort menu: the current order on the trigger, the options in a dropdown; picking
    /// one re-serves the feed through its token, keeping the page up like a chip.
    fn render_sort_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let options = self.page.sort.clone();
        let current = options.iter().find(|option| option.selected).or(options.first())?.title.clone();
        let busy = matches!(self.refiltering, Some(Refilter::Sort(_)));
        let view = cx.entity().downgrade();
        let trigger = Button::new("feed-sort")
            .outline()
            .small()
            .rounded_full()
            .when(!busy, |button| button.icon(auto_mirrored(MaterialIcon::Sort)))
            .label(current.clone())
            .busy(busy)
            .accessibility_label(format!("{}, {current}", t(Str::CdSort)))
            .track_focus(&self.chips.handle(CHIPS_SORT, cx))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let mut menu = crate::settings_view::sort_menu(menu);
                for (index, option) in options.iter().enumerate() {
                    let (view, token, selected) = (view.clone(), option.token.clone(), option.selected);
                    menu = menu.item(PopupMenuItem::new(option.title.clone()).checked(selected).on_click(
                        move |_, window, cx| {
                            if let Some(token) = token.clone().filter(|_| !selected) {
                                view.update(cx, |view, cx| view.refilter(Refilter::Sort(index), token, window, cx))
                                    .ok();
                            }
                        },
                    ));
                }
                menu
            });
        Some(self.chips.wrap(CHIPS_SORT, trigger, cx).into_any_element())
    }
}

#[derive(Clone, Copy)]
enum MenuAction {
    PlaySingle,
    Feed(FeedAction),
    Share,
    RemoveFromTop,
    AddToPlaylist,
    RemoveFromPlaylist,
    Subscribe(bool),
}

fn share_link(item: &YtFeedItem) -> Option<String> {
    youtube_share_link(&item.kind, &item.id)
}

/// The JVM `youtubeShareLink`: the YouTube web link of a video, playlist or channel on the app's own
/// domain; a YouTube Music browse id (an album's MPREb…) has no www page and keeps its music url.
pub fn youtube_share_link(kind: &str, id: &str) -> Option<String> {
    if kind == "playlist" && (id.starts_with("MPRE") || id.starts_with("FE")) {
        return Some(format!("https://music.youtube.com/browse/{id}"));
    }
    let path = match kind {
        "video" => format!("watch?v={id}"),
        "playlist" => format!("playlist?list={}", id.strip_prefix("VL").unwrap_or(id)),
        "channel" if id.starts_with("UC") => format!("channel/{id}"),
        _ => return None,
    };
    Some(format!("https://www.ymusicapp.com/{path}"))
}

impl FeedView {
    fn music_spotlight(&self, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tracks: Vec<_> = self
            .page
            .sections
            .iter()
            .flat_map(|section| &section.items)
            .filter(|item| item.kind == "video" && !item.live)
            .take(30)
            .cloned()
            .collect();
        let count = tracks.len().min(6);
        let item = tracks.get(self.featured % count.max(1))?.clone();
        let title = item.title.clone();
        let artist = item.channel_title.clone().or_else(|| subtitle(&item)).unwrap_or_default();
        let art = thumb_request_sources(&item.thumbs);
        let compact = width < 620.;
        let selected = self.featured % count;
        let play = Button::new("music-start")
            .rounded_full()
            .icon(MaterialIcon::PlayArrow)
            .label("Listen")
            .on_click(cx.listener(move |view, _, _, cx| view.open_item(&item, Some(tracks.clone()), cx)));
        let mut controls = h_flex().gap_2().items_center().child(play);
        for (forward, icon, label) in
            [(false, MaterialIcon::SkipPrevious, "Previous pick"), (true, MaterialIcon::SkipNext, "Next pick")]
        {
            if count > 1 {
                controls = controls.child(
                    action_icon(if forward { "music-next" } else { "music-prev" }, icon, label)
                        .on_click(cx.listener(move |view, _, _, cx| view.step_feature(forward, cx))),
                );
            }
        }
        let cover = if compact { 112. } else { 174. };
        Some(
            div()
                .px_4()
                .py_3()
                .child(
                    h_flex()
                        .w_full()
                        .gap_5()
                        .items_center()
                        .rounded(px(22.))
                        .p_4()
                        .bg(linear_gradient(
                            120.,
                            linear_color_stop(rgb(0xa21535), 0.),
                            linear_color_stop(rgb(0x190c16), 0.92),
                        ))
                        .text_color(white())
                        .when(width > 395., |row| {
                            row.child(
                                div().size(px(cover)).flex_shrink_0().rounded(px(14.)).overflow_hidden().when_some(
                                    art,
                                    |frame, request| {
                                        frame.child(
                                            async_image_of(Some(request))
                                                .size_full()
                                                .object_fit(ObjectFit::Cover)
                                                .rounded(px(14.)),
                                        )
                                    },
                                ),
                            )
                        })
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(div().text_xs().font_semibold().text_color(rgb(0xffc7d1)).child(format!(
                                    "IN ROTATION     /     {:02}   —   {:02}",
                                    selected + 1,
                                    count
                                )))
                                .child(
                                    div()
                                        .text_size(px(if compact { 20. } else { 30. }))
                                        .font_bold()
                                        .line_clamp(2)
                                        .child(title),
                                )
                                .child(div().text_sm().truncate().text_color(rgb(0xffced5)).child(artist))
                                .child(controls),
                        ),
                )
                .into_any_element(),
        )
    }
    fn featured_items(&self) -> Vec<&YtFeedItem> {
        self.page
            .sections
            .iter()
            .flat_map(|section| &section.items)
            .filter(|i| i.kind == "video" && !i.thumbs.is_empty())
            .take(6)
            .collect()
    }
    pub fn step_feature(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.featured_items().len();
        if count < 2 {
            return;
        }
        let current = self.featured % count;
        self.prior_feature = Some((current, std::time::Instant::now()));
        self.featured = (current + if forward { 1 } else { count - 1 }) % count;
        cx.notify();
    }
    fn spotlight(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picks = self.featured_items();
        let count = picks.len();
        let item = *picks.get(self.featured % count.max(1))?;
        let current = self.featured % count;
        let height = (width * 0.285).clamp(218., 330.);
        let wipe = self.prior_feature.and_then(|(previous, start)| {
            if crate::reorder::reduce_motion(cx) || start.elapsed().as_millis() > 620 {
                return None;
            }
            let request = thumb_request_sources(&picks.get(previous)?.thumbs)?;
            crate::audio_only::artwork_wipe(width * 0.72, start.elapsed(), || {
                async_image_of(Some(request.clone())).size_full().object_fit(ObjectFit::Cover).into_any_element()
            })
        });
        if wipe.is_some() {
            window.request_animation_frame();
        }
        let hero = div()
            .w_full()
            .h(px(height))
            .relative()
            .overflow_hidden()
            .rounded(px(25.))
            .bg(rgb(0x190d12))
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(relative(0.72))
                    .when_some(thumb_request_sources(&item.thumbs), |d, req| {
                        d.child(async_image_of(Some(req)).size_full().rounded(px(25.)).object_fit(ObjectFit::Cover))
                    })
                    .children(wipe),
            )
            .child(div().absolute().inset_0().rounded(px(25.)).bg(linear_gradient(
                90.,
                linear_color_stop(rgb(0x260a13), 0.32),
                linear_color_stop(black().opacity(0.06), 0.86),
            )))
            .child(div().absolute().inset_0().rounded(px(25.)).border_1().border_color(white().opacity(0.16)).bg(
                linear_gradient(
                    180.,
                    linear_color_stop(black().opacity(0.), 0.55),
                    linear_color_stop(black().opacity(0.61), 1.),
                ),
            ));
        let target = item.clone();
        let play = Button::new("featured-play")
            .custom(
                gpui_kit::component::button::ButtonCustomVariant::new(cx)
                    .color(white())
                    .foreground(rgb(0x17070c).into())
                    .hover(rgb(0xffdce1).into())
                    .active(rgb(0xffafbf).into()),
            )
            .px_5()
            .rounded_full()
            .icon(MaterialIcon::PlayArrow)
            .label(t(Str::CdPlay))
            .accessibility_label(item_label(item, self.downloaded(item, cx)))
            .on_click(cx.listener(move |view, _, _, cx| view.open_item(&target, None, cx)));
        let menu = self.item_menu(item, cx);
        let mut controls = h_flex().gap_2().child(div().rounded_full().bg(white()).child(play)).child(
            menu.dropdown(action_icon("feature-menu", MaterialIcon::MoreVert, t(Str::CdMore)), Anchor::TopRight),
        );
        if count > 1 {
            controls = controls.child(div().flex_1()).child(div().text_sm().text_color(white()).child(format!(
                "{:02} / {:02}",
                current + 1,
                count
            )));
            for (id, icon, label, forward) in [
                ("feature-back", MaterialIcon::ArrowBack, Str::CdPrevious, false),
                ("feature-next", MaterialIcon::KeyboardArrowRight, Str::CdNext, true),
            ] {
                controls = controls.child(
                    div()
                        .rounded_full()
                        .bg(black().opacity(0.55))
                        .border_1()
                        .border_color(white().opacity(0.32))
                        .child(action_icon(id, icon, t(label)).on_click(cx.listener(move |view, _, _, cx| {
                            view.step_feature(forward, cx);
                        }))),
                );
            }
        }
        let title_progress = if crate::reorder::reduce_motion(cx) {
            1.
        } else {
            self.prior_feature.map_or(1., |(_, start)| (start.elapsed().as_secs_f32() / 0.43).min(1.))
        };
        let channel = item
            .channel_title
            .clone()
            .or_else(|| item.subtitle_line1.clone())
            .unwrap_or_else(|| t(Str::SectionDiscover).to_owned());
        Some(
            div()
                .w_full()
                .h(px(height))
                .relative()
                .overflow_hidden()
                .rounded(px(25.))
                .child(hero)
                .child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .justify_between()
                        .p_5()
                        .text_color(white())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().size(px(8.)).rounded_full().bg(rgb(0xff324a)))
                                .child(div().truncate().font_semibold().text_sm().child(channel)),
                        )
                        .child(
                            heading("feature-title", 2, item.title.clone())
                                .relative()
                                .top(px((1. - title_progress).powi(3) * 12.))
                                .opacity(title_progress)
                                .w(relative(0.62))
                                .text_size(px(if width > 880. { 28. } else { 21. }))
                                .line_height(px(if width > 880. { 34. } else { 26. }))
                                .font_bold()
                                .line_clamp(3),
                        )
                        .child(controls),
                )
                .into_any_element(),
        )
    }

    fn shorts_shelf(&self, cx: &mut Context<Self>) -> Div {
        let mut row = h_flex()
            .id("shorts-row")
            .w_full()
            .gap_3()
            .overflow_x_scroll()
            .track_scroll(self.shorts_drag.scroll())
            .restrict_scroll_to_axis();
        for (index, clip) in self.shorts.iter().enumerate() {
            let target = clip.clone();
            let tile = Button::new(("short", index))
                .ghost()
                .w(px(160.))
                .h(px(260.))
                .p_0()
                .rounded(px(16.))
                .accessibility_label(item_label(clip, false))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .overflow_hidden()
                        .rounded(px(16.))
                        .bg(rgb(0x24191d))
                        .when_some(thumb_request_sources(&clip.thumbs), |d, req| {
                            d.child(async_image_of(Some(req)).size_full().object_fit(ObjectFit::Cover))
                        })
                        .child(div().absolute().inset_0().bg(linear_gradient(
                            180.,
                            linear_color_stop(black().opacity(0.), 0.42),
                            linear_color_stop(black().opacity(0.96), 1.),
                        )))
                        .child(
                            div()
                                .absolute()
                                .bottom_3()
                                .left_2()
                                .right_2()
                                .text_sm()
                                .text_color(white())
                                .line_clamp(2)
                                .child(clip.title.clone()),
                        ),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.emit(Play {
                        shorts: true,
                        item: target.clone(),
                        queue: Some(view.shorts.clone()),
                        shuffle: false,
                        playlist: None,
                        playlist_total: None,
                    })
                }));
            row = row.child(div().flex_shrink_0().child(tile));
        }
        v_flex()
            .px_5()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(Icon::new(MaterialIcon::PlayArrow).text_color(rgb(0xff3851)))
                    .items_center()
                    .child(heading("shorts-label", 2, "Shorts").text_lg().font_bold())
                    .child(div().flex_1())
                    .children(
                        [
                            ("shorts-back", MaterialIcon::ArrowBack, 1., "Previous Shorts"),
                            ("shorts-more", MaterialIcon::KeyboardArrowRight, -1., "More Shorts"),
                        ]
                        .map(|(id, icon, step, label)| {
                            Button::new(id)
                                .rounded_full()
                                .ghost()
                                .icon(icon)
                                .tooltip(label)
                                .accessibility_label(label)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    let scroll = view.shorts_drag.scroll();
                                    let x = (scroll.offset().x + px(344. * step)).clamp(-scroll.max_offset().x, px(0.));
                                    scroll.set_offset(point(x, px(0.)));
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(self.shorts_drag.wrap(row))
    }
}

impl Render for FeedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.source, FeedSource::Home | FeedSource::Subscriptions) {
            let accounts = crate::account::AccountController::global(cx);
            let account = accounts.read(cx);
            if !account.profile_ready {
                return centered(Spinner::new().large()).into_any_element();
            }
            if let Some(message) = &account.profile_error {
                return crate::account_view::profile_failure(message);
            }
            if self.source == FeedSource::Subscriptions && !account.signed_in {
                return centered(
                    Button::new("subscriptions-sign-in")
                        .primary()
                        .label(t(Str::SigninPrefaceTitle))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::shortcuts::OpenSignIn), cx)),
                )
                .into_any_element();
            }
        }
        crate::shell::track_scroll(&self.scroll, cx);
        if let Some(code) = self.error_code.take() {
            let message = error_text(&EngineError::site(&code, "partial page failure"));
            window.defer(cx, move |window, cx| window.push_notification(message, cx));
        }
        match &self.phase {
            Phase::Loading => return centered(Spinner::new().large()).into_any_element(),
            Phase::Failed(error) => {
                let message = error_text(error);
                return centered(
                    v_flex()
                        .gap_3()
                        .items_center()
                        .max_w(px(420.))
                        .p_6()
                        .child(alert("feed-error", message).text_center())
                        .child(
                            self.failure.button(
                                1,
                                Button::new("retry")
                                    .label(t(Str::Retry))
                                    .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                                cx,
                            ),
                        ),
                )
                .into_any_element();
            }
            Phase::Ready => {}
        }
        let viewport = f32::from(window.viewport_size().width);
        let available = viewport - cx.global::<crate::shell::ScrollHost>().rail.get();
        let mut bands = Bands::for_width(available);
        if self.is_music_page() {
            bands.columns = ((available / 183.) as usize).clamp(1, 7);
        }
        if self.source == FeedSource::Home && available >= 780. {
            bands.columns = 3;
        }
        self.settle_more_focus(bands, window, cx);
        let theme = cx.theme().clone();
        let mut column = v_flex().w_full().pb_4().children(self.top.clone());
        let tabs = self.page.page_tabs.clone();
        let selected_tab = tabs.iter().position(|tab| tab.selected).unwrap_or(0);
        let on_home_tab = tabs.get(selected_tab).is_none_or(|tab| tab.home);
        let category = self.header_kind() == HeaderKind::Category;
        if on_home_tab
            && self.top.is_none()
            && let Some(header) = self.page.page_header.clone()
        {
            column = column.child(self.render_header(&header, cx));
        } else if category {
            column = column.child(self.render_category_bar(cx));
        }
        if let FeedSource::MusicBrowse(url) = &self.source
            && (url.contains("id=VL") || url.contains("id=MPRE") || self.is_playlist_page())
        {
            let tracks = self.videos();
            if !tracks.is_empty() {
                let saved = tracks.iter().filter(|i| self.downloaded(i, cx)).count();
                column = column.child(
                    h_flex()
                        .w_full()
                        .px_5()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .child(
                            Button::new("music-save-list")
                                .rounded_full()
                                .icon(MaterialIcon::FileDownloadOutlined)
                                .label("Download playlist")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.open_playlist_dialog(false, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(format!("{saved} of {} loaded songs saved", tracks.len())),
                        ),
                );
            }
        }
        let tab_row = (!tabs.is_empty()).then(|| {
            let urls: Vec<Option<String>> = tabs.iter().map(|tab| tab.url.clone()).collect();
            let entity = cx.entity().downgrade();
            div().px_3().border_b_1().border_color(theme.border).child(tab_row(
                "page-tabs",
                tabs.iter().map(|tab| SharedString::from(tab.title.clone())).collect(),
                selected_tab,
                &self.tabs,
                &self.tabs_drag,
                move |index, _, cx| {
                    if let Some(Some(url)) = urls.get(index).cloned() {
                        entity.update(cx, |view, cx| view.open_tab(url, cx)).ok();
                    }
                },
                cx,
            ))
        });
        if !self.page.chips.is_empty() || !self.page.sort.is_empty() {
            let wrap = self.page.chips_wrap;
            let mut chips =
                h_flex().id("chips").gap_2().px_4().py_2().when(wrap, |row| row.flex_wrap()).when(!wrap, |row| {
                    row.track_scroll(self.chips_drag.scroll()).overflow_x_scroll().restrict_scroll_to_axis()
                });
            for (index, chip) in self.page.chips.clone().into_iter().enumerate() {
                let loading = self.refiltering == Some(Refilter::Chip(index));
                let mut button = crate::action_icon::chip(Button::new(("chip", index))).label(chip.title.clone());
                button = if chip.selected { button.primary() } else { button.outline() };
                let button = button
                    .selected(chip.selected)
                    .when(loading, |button| button.child(Spinner::new().small()))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.select_chip(index, window, cx);
                    }));
                let row = (!wrap).then(|| self.chips_drag.scroll().clone());
                chips = chips.child(self.chips.button_in(index, button, row, cx));
            }
            if let Some(sort) = self.render_sort_menu(cx) {
                chips = chips.child(sort);
            }
            column = column.child(if wrap { div().child(chips) } else { self.chips_drag.wrap(chips) });
        } else if self.page.page_header.is_none() && !category {
            column = column.child(div().h(px(6.)));
        }

        if self.source == FeedSource::Home {
            if self.page.chips.is_empty() && !self.page.sections.is_empty() {
                let mut topics = h_flex()
                    .id("home-topics")
                    .gap_2()
                    .w_full()
                    .overflow_x_scroll()
                    .track_scroll(self.chips_drag.scroll())
                    .restrict_scroll_to_axis();
                for (idx, topic) in [
                    "Music",
                    "Gaming",
                    "Technology",
                    "Films",
                    "Science",
                    "Sports",
                    "Travel",
                    "Podcasts",
                    "Comedy",
                    "Design",
                    "Cooking",
                ]
                .into_iter()
                .enumerate()
                {
                    let button = Button::new(("home-topic", idx)).rounded_full().outline().label(topic).on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(Navigate {
                                source: FeedSource::Search(topic.to_owned(), None),
                                title: Some(topic.into()),
                            })
                        }),
                    );
                    topics =
                        topics.child(self.chips.button_in(idx, button, Some(self.chips_drag.scroll().clone()), cx));
                }
                column = column.child(div().px(px(bands.margin)).pb_3().child(self.chips_drag.wrap(topics)));
            }
            if available >= 580.
                && let Some(hero) = self.spotlight(available - 2. * bands.margin, window, cx)
            {
                column = column.child(div().px(px(bands.margin)).pt_1().child(hero));
            }
        }
        if self.source == FeedSource::MusicHome
            && let Some(hero) = self.music_spotlight(available, cx)
        {
            column = column.child(hero);
        }
        if self.source == FeedSource::Home && !self.shorts.is_empty() {
            column = column.child(self.shorts_shelf(cx).pt_4().pb_2());
        }
        let item_total: usize = self.page.sections.iter().map(|section| section.items.len()).sum();
        if item_total == 0 {
            column = column.min_h_full().child(self.render_empty(cx));
        }
        let mut first_item = 0;
        for (section_index, section) in self.page.sections.clone().iter().enumerate() {
            column = column.child(self.render_section(section, section_index, first_item, bands, window, cx));
            first_item += section.items.len();
        }
        if self.loading_more {
            column = column.child(h_flex().justify_center().p_3().child(self.more_focus.indicator(
                "more-loading",
                t(Str::A11yLoading),
                Spinner::new(),
                cx,
            )));
        } else if let Some(error) = &self.more_failed {
            column = column.child(
                v_flex().items_center().gap_2().py_4().child(alert("more-error", error_text(error)).text_sm()).child(
                    self.actions.button(
                        ACTION_RETRY_MORE,
                        Button::new("retry-more").small().label(t(Str::Retry)).on_click(cx.listener(
                            |view, _, window, cx| {
                                view.more_failed = None;
                                view.load_more(window, cx);
                            },
                        )),
                        cx,
                    ),
                ),
            );
        } else if self.page.continuation.is_some() {
            column = column.child(
                div().px(px(bands.margin)).pt_2().child(
                    self.chips
                        .button(
                            CHIPS_SHOW_MORE,
                            Button::new("show-more")
                                .outline()
                                .rounded_full()
                                .w_full()
                                .label(t(Str::ShowMore))
                                .on_click(cx.listener(|view, _, window, cx| view.load_more(window, cx))),
                            cx,
                        )
                        .w_full(),
                ),
            );
        }
        v_flex()
            .size_full()
            .relative()
            .children(tab_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("feed-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(column),
                    )
                    .when(self.refreshing, |content| {
                        content.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .child(LoadingLine::new("feed-refreshing", t(Str::A11yRefreshing))),
                        )
                    }),
            )
            .into_any_element()
    }
}
