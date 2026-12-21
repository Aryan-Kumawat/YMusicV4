//! Now Playing, laid out like the JVM desktop app. Landscape (W > H and W >= 640): the video on the left
//! with overlay controls, the queue pane on the right (`clamp(0.3W, 320, 480)`) under its top bar, or
//! with the queue hidden the video alone. Narrow: top bar, video full width, title, then the queue.
//! Player full screen hides the queue. Window full screen by itself (F11) keeps the layout above.
//! The video box is painted by `video_layer`: a native view behind the window on macOS, CPU pictures elsewhere.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ym_i18n::{Str, t, tf};
use ym_image_loader::async_image::async_image_of;

use crate::a11y::{FocusList, LoadMoreFocus, SliderStop, alert, announced, heading, list_item};
use crate::action_icon::{HIT, auto_mirrored, sized_action_icon};
use crate::assets::MaterialIcon;
use crate::audio_only::AudioOnlyArt;
use crate::download_dialog::DownloadTarget;
use crate::graph::{AppGraph, on_core};
use crate::item_menu::{ItemMenu, on_right_click};
use crate::lazy_rows::LazyRows;
use crate::mini_player::{PlayClock, clock, locked_alpha};
use crate::playback::{
    AUTO_TRANSLATE_KIND, CaptionTrack, Playback, PlaybackState, QUALITY_AUDIO_ONLY, QUALITY_AUTO, QueueItem, Source,
};
use crate::queue_nav::LoopMode;
use crate::recent_captions::{in_recent_languages, recent_caption_languages, record_caption_language};
use crate::reorder::{Reorder, ReorderEvent};
use crate::settings_view::accent_choice_menu;
use crate::spinner::Spinner;
use crate::sponsor_block::SponsorBlock;
use crate::timed_lyrics::Lyrics;
#[cfg(not(target_os = "windows"))]
use crate::video_layer::VideoLayer;
#[cfg(target_os = "windows")]
use crate::win_video_layer::VideoLayer;
use crate::ymix_services::YmixServicesHandle;
use crate::ymix_view::LiveRoomView;
use crate::ymusic_account_dialog::follow;
use crate::youtube_thumbnails::art_request_sources;

const CONTROLS_HIDE_AFTER: Duration = Duration::from_secs(3);
const SKIP_MS: i64 = 10_000;
const QUEUE_ROW_ESTIMATE: f32 = 64.;
/// One arrow press on the seek bar (the JVM `SEEK_KEY_STEP_MS`).
const SEEK_KEY_STEP_MS: i64 = 5_000;

const STOP_CLOSE: usize = 0;
const STOP_DOWNLOAD: usize = 1;
const STOP_SPONSOR_BLOCK: usize = 2;
const STOP_SLEEP: usize = 3;
const STOP_QUALITY: usize = 4;
const STOP_MORE: usize = 5;
const STOP_REPEAT: usize = 6;
const STOP_SHUFFLE: usize = 7;
const STOP_CHANNEL: usize = 8;
const STOP_CHANNEL_OVERLAY: usize = 9;
const STOP_QUEUE_MORE: usize = 10;
const STOP_LOCATE: usize = 11;
const STOP_SEARCH: usize = 12;
const STOP_DETAILS: usize = 13;
const STOP_SHARE: usize = 14;
const STOP_AUDIO: usize = 15;
const STOP_RANGE: usize = 16;
/// The video controls, as arrow stops of their own list, in their rows' order: transport, the time row,
/// the seek bar, video-only full screen's actions row, the failure's actions.
const OVERLAY_REWIND: usize = 0;
const OVERLAY_PREVIOUS: usize = 1;
const OVERLAY_PLAY: usize = 2;
const OVERLAY_NEXT: usize = 3;
const OVERLAY_FORWARD: usize = 4;
const OVERLAY_LIVE: usize = 5;
const OVERLAY_QUALITY: usize = 6;
const OVERLAY_CAPTIONS: usize = 7;
const OVERLAY_QUEUE: usize = 8;
const OVERLAY_FILL: usize = 9;
const OVERLAY_FULLSCREEN: usize = 10;
const OVERLAY_SEEK: usize = 11;
const OVERLAY_DETAILS: usize = 12;
const OVERLAY_SPEED: usize = 13;
const OVERLAY_EQUALIZER: usize = 14;
const OVERLAY_SPONSOR_BLOCK: usize = 15;
const OVERLAY_DOWNLOAD: usize = 16;
const OVERLAY_SLEEP: usize = 17;
const OVERLAY_SHARE: usize = 18;
const OVERLAY_SIGN_IN: usize = 19;
const OVERLAY_RETRY: usize = 20;
const OVERLAY_CLOSE: usize = 21;
const OVERLAY_MUTE: usize = 22;
const OVERLAY_VOLUME: usize = 23;
const MENU_CAPTIONS: u8 = 1;
const MENU_QUALITY: u8 = 2;
const MENU_MORE: u8 = 4;
/// The overlay's light ink for its time, chip and labels, and the artist line's.
const OVERLAY_INK: u32 = 0xEEEEEE;
const OVERLAY_ARTIST: u32 = 0xDADADA;
/// `ActionIcon`'s glyph and hit target.
const ICON: f32 = 24.;
const PLAY_BUTTON: f32 = 58.;
const PLAY_ICON: f32 = 26.;
const QUEUE_HANDLE_ICON: f32 = 18.;
/// Fixed: the top bar is a cached view, laid out without measuring its content.
const TOP_BAR: f32 = 40.;

pub enum NowPlayingEvent {
    Home,
    Menu,
    Close,
    Search,
    FloatVideo,
    Download(DownloadTarget),
    OpenSpeedPitch,
    OpenEqualizer,
    /// A playback failure wants a signed-in viewer.
    SignIn,
    /// Open the video's details and comments.
    Details(String),
    DiscussionChannel(crate::feed::Navigate),
    /// Open a channel page (an app link).
    OpenChannel {
        url: String,
        title: String,
    },
    /// Open the Library's artist (or album) `name`; its tab when the file names none.
    LibraryGroup {
        album: bool,
        name: Option<String>,
    },
}

struct Discussion {
    video_id: String,
    view: Entity<crate::video_details::VideoDetailsView>,
    _navigate: Subscription,
    _metadata: Subscription,
}

pub struct NowPlaying {
    discussion: Option<Discussion>,
    watch_page: bool,
    pub short_ids: Vec<String>,
    short_scroll: Option<Instant>,
    music_tab: usize,
    lyrics: Lyrics,
    lyric_source: Option<crate::playback::Source>,
    lyric_request: u64,
    lyric_shift: i64,
    lyric_focus: bool,
    karaoke: bool,
    verse_start: Cell<Option<(usize, Instant, bool)>>,
    clip_start: Option<(usize, Instant)>,
    timing_open: bool,
    theatre: bool,
    watch_scroll: ScrollHandle,
    stage_height: f32,
    marks: Vec<i64>,
    compact_queue: bool,
    show_stats: bool,
    picture_click: Option<Task<()>>,
    playback: Entity<Playback>,
    /// Queue items' Library rows by media id, as the JVM Up next menu looks them up: `None` while
    /// the lookup runs, `Some(false)` when the row is gone.
    live_rows: std::cell::RefCell<std::collections::HashMap<i64, Option<bool>>>,
    sponsor_block: Entity<SponsorBlock>,
    queue_scroll: ScrollHandle,
    queue_focus: FocusList,
    queue_more_focus: LoadMoreFocus,
    /// The top bar's and queue header's buttons, for the arrow keys.
    bar_focus: FocusList,
    reorder: Reorder,
    queue_rows: LazyRows,
    /// The queue header drew its scroll-to-playing button: the playing row was off screen.
    locate_shown: Rc<Cell<bool>>,
    video_layer: Option<Rc<VideoLayer>>,
    /// The video box as last painted, to report viewport changes to the player.
    video_box: Rc<Cell<(i32, i32)>>,
    audio_only_art: Entity<AudioOnlyArt>,
    /// The top bar and the queue, made at the first render (which can observe this view).
    parts: [Option<Entity<CachedPart>>; 2],
    /// Audio only as last drawn: it holds between items until the next one's tracks are known.
    audio_only: Cell<bool>,
    caption_strip: std::cell::RefCell<CaptionStrip>,
    reported_box: (i32, i32),
    seek: Entity<SliderState>,
    dragging_seek: bool,
    /// Where a seek-bar drag points; the clock shows it while dragging (the JVM scrubMs).
    scrub_ms: Option<i64>,
    hover_seek: Option<f32>,
    preview_video: Option<String>,
    storyboard: Option<crate::seek_preview::Storyboard>,
    preview_sheets: std::collections::VecDeque<(u32, Option<image::RgbaImage>)>,
    preview_task: Option<Task<()>>,
    preview_tile: Option<((u32, u32), Arc<RenderImage>)>,
    seek_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    chapter_video: Option<String>,
    chapters: Vec<(i64, String)>,
    chapters_open: bool,
    description: Option<String>,
    /// The video controls are up: a click on the picture toggles them, a key, the seek bar or a
    /// pause shows them, and they hide `CONTROLS_HIDE_AFTER` past `shown_at` while playing.
    controls_shown: bool,
    /// [`Playback::is_playing`] at the last playback change, to catch the step into paused.
    was_playing: bool,
    shown_at: Rc<Cell<Instant>>,
    /// The overlay's open menus, a bit each: hiding the controls would close them.
    held_menus: Rc<Cell<u8>>,
    /// A press on the bare picture, toggling the controls on its release.
    picture_pressed: bool,
    caption_focus: FocusHandle,
    /// Auto-translate languages last picked, most recent first: language codes.
    play_focus: FocusHandle,
    overlay_focus: FocusList,
    /// A video control held keyboard focus at the last render: the controls stay up meanwhile.
    keyboard_in_controls: Cell<bool>,
    /// Now Playing's full screen, in a full-screen window; the window alone (F11) leaves this off.
    fullscreen: bool,
    /// The JVM `nowPlayingQueueShown`: landscape shows the queue beside the video, in full screen too.
    queue_shown: bool,
    volume: Entity<SliderState>,
    /// The window was landscape at the last render: wider than tall, and at least 640 wide.
    landscape: bool,
    /// The window has been seen full screen since Now Playing's full screen began: every OS confirms
    /// it a frame or more after the request, and only a window that left it ends this mode.
    fullscreen_confirmed: bool,
    /// The JVM `videoFillScreen`: the video alone takes its whole box as the picture; never saved, off
    /// whenever another layout shows.
    video_fill: bool,
    pub floating: bool,
    video_window: Option<WindowId>,
    /// The shell shows Now Playing.
    shown: bool,
    /// The window is in sight: the followed room's chart is viewed only then ([`LiveRoomView::set_started`]).
    ymix_started: bool,
    /// The followed room while shown and the player follows one (the JVM `rememberLiveRoomView`).
    live_room: Option<LiveRoomView>,
    _subscriptions: Vec<Subscription>,
    _controls_timer: Task<()>,
}

impl EventEmitter<NowPlayingEvent> for NowPlaying {}

#[derive(Clone, Copy, PartialEq)]
enum PanePart {
    TopBar,
    /// The queue header and list.
    Queue {
        large: bool,
    },
}

/// A part of Now Playing as a cached view: it redraws when Now Playing changes, not with every
/// frame of the audio-only bars.
struct CachedPart {
    now_playing: WeakEntity<NowPlaying>,
    part: PanePart,
    _observe: Subscription,
}

impl Render for CachedPart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part = self.part;
        self.now_playing
            .update(cx, |view, cx| match part {
                PanePart::TopBar => match view.playback.read(cx).current().cloned() {
                    Some(current) => view.render_top_bar(&current, cx),
                    None => div().into_any_element(),
                },
                PanePart::Queue { large } => v_flex()
                    .size_full()
                    .child(view.render_queue_header(window, cx))
                    .child(view.render_queue(large, window, cx))
                    .into_any_element(),
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

/// A caption text row.
const CAPTION_LINE: f32 = 24.;
/// A one-row cue: its row, the box's padding and the gap under it.
const CAPTION_ROW: f32 = CAPTION_LINE + 4. + CAPTION_GAP;
const CAPTION_GAP: f32 = 4.;
/// A cue joining the window scrolls in over this long, as in the JVM overlay.
const CAPTION_SCROLL: Duration = Duration::from_millis(280);
/// Average advance of the 16 px caption font, for estimating where rows wrap.
const CAPTION_CHAR_WIDTH: f32 = 8.5;

/// A cue's height at `width`: its hard rows, each wrapped.
fn cue_height(text: &str, width: f32) -> f32 {
    let per_row = (width / CAPTION_CHAR_WIDTH).max(1.);
    let rows: f32 = text.split('\n').map(|row| (row.chars().count() as f32 / per_row).ceil().max(1.)).sum();
    rows * CAPTION_LINE + 4. + CAPTION_GAP
}

/// The cues to draw: the bundle's window plus a cue that just left it, kept long enough to scroll
/// out above the box. `tail_count` cues joined in the last change.
struct CaptionStrip {
    held: std::collections::HashMap<i64, String>,
    last_ids: Vec<i64>,
    entry_ids: Vec<i64>,
    tail_count: usize,
    changed_at: std::time::Instant,
}

impl CaptionStrip {
    fn new() -> Self {
        Self {
            held: Default::default(),
            last_ids: Vec::new(),
            entry_ids: Vec::new(),
            tail_count: 0,
            changed_at: std::time::Instant::now(),
        }
    }

    /// Same input, same output: only a change of the window's cue ids moves the strip.
    fn advance(&mut self, lines: &[(i64, String)]) -> Vec<(i64, String)> {
        let ids: Vec<i64> = lines.iter().map(|(id, _)| *id).collect();
        if ids != self.last_ids {
            let sequential = !self.last_ids.is_empty() && ids.iter().any(|id| self.last_ids.contains(id));
            if sequential {
                let tail: Vec<i64> = ids.iter().copied().filter(|id| !self.entry_ids.contains(id)).collect();
                let mut entries: Vec<i64> = self.entry_ids.iter().copied().filter(|id| !tail.contains(id)).collect();
                entries.extend(&tail);
                let keep = ids.len() + 1;
                self.entry_ids = entries.split_off(entries.len().saturating_sub(keep));
                self.tail_count = tail.len();
            } else {
                self.entry_ids = ids.clone();
                self.tail_count = 0;
            }
            self.last_ids = ids;
            self.changed_at = std::time::Instant::now();
        }
        let entries: Vec<(i64, String)> = self
            .entry_ids
            .iter()
            .filter_map(|id| {
                lines
                    .iter()
                    .find(|(line, _)| line == id)
                    .map(|(_, text)| text.clone())
                    .or_else(|| self.held.get(id).cloned())
                    .map(|text| (*id, text))
            })
            .collect();
        self.held = entries.iter().cloned().collect();
        entries
    }
}
/// The video controls' bottom strip at 1× overlay scale; captions and errors stay above it while it shows.
const CONTROLS_STRIP: f32 = 72.;
/// Full screen's strip: the time row, the seek bar and its actions row.
const FULLSCREEN_CONTROLS_STRIP: f32 = CONTROLS_STRIP + HIT;
/// Two caption rows: 24 line height plus the box's 2 + 2 padding, each.
const CAPTION_TWO_ROWS: f32 = 56.;
/// The picture's shape until the stream reports its own.
const VIDEO_RATIO: f32 = 16. / 9.;

/// A control drawn over the video: white whatever the theme, since the picture is behind it. A
/// press on it never reaches the picture under it, which toggles the controls.
fn on_video(button: Button, cx: &App) -> Button {
    on_video_menu(button, cx).block_mouse_except_scroll()
}

/// [`on_video`] for a dropdown's trigger, which must not block the mouse: the menu opens from a
/// press handler behind the trigger, and that handler already stops the press from reaching the
/// picture.
fn on_video_menu(button: Button, cx: &App) -> Button {
    button.custom(
        ButtonCustomVariant::new(cx)
            .color(transparent_black())
            .foreground(white())
            .hover(white().opacity(0.15))
            .active(white().opacity(0.25)),
    )
}

/// The ⋮ menu's fixed width (the JVM `MoreMenuWidth`), so labels wrap instead of widening it.
const MORE_MENU_WIDTH: f32 = 280.;

/// [`on_video`] when `over_video`, else the button as it is.
fn video_chrome(button: Button, over_video: bool, cx: &App) -> Button {
    if over_video { on_video(button, cx) } else { button }
}

/// The current item's download, None unless it is a YouTube video that is not live.
fn download_target(current: &QueueItem) -> Option<DownloadTarget> {
    current.downloadable().map(|video_id| DownloadTarget {
        video_id: video_id.to_owned(),
        title: current.title.clone(),
        thumbnail_url: current.thumb(640).map(|url| url.to_string()),
    })
}

/// The link Share copies: for any item with a YouTube id, a downloaded file's too.
fn share_link(current: &QueueItem) -> Option<String> {
    let video_id = current.video_id().map(str::to_owned).or_else(|| current.youtube_vid.clone())?;
    crate::feed::youtube_share_link("video", &video_id)
}

fn copy_share_link(link: &str, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(link.to_owned()));
    window.push_notification(t(Str::LinkCopied), cx);
}

/// The quality chip's text, its menu's choices (token, label) and the preferred token.
struct QualityChoices {
    label: String,
    options: Vec<(String, String)>,
    selected: String,
}

/// How much the video overlay's chrome grows with the video box: 1× up to a 400 px short side, then
/// up to 1.3×.
fn overlay_scale((width, height): (i32, i32)) -> f32 {
    (width.min(height) as f32 / 400.).clamp(1., 1.3)
}

/// Rounds to an even pixel count, so centered boxes split their difference exactly.
fn even(size: f32) -> f32 {
    (size / 2.).round() * 2.
}

impl NowPlaying {
    pub fn new(
        playback: Entity<Playback>,
        sponsor_block: Entity<SponsorBlock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let was_playing = playback.read(cx).is_playing();
        let initial_volume = playback.read(cx).volume;
        let volume = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.01).default_value(initial_volume));
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let subscriptions = vec![
            cx.observe(&sponsor_block, |_, _, cx| cx.notify()),
            cx.observe_in(&playback, window, |view, playback, window, cx| {
                let playing = playback.read(cx).is_playing();
                if view.was_playing && !playing {
                    view.show_controls(cx);
                }
                view.was_playing = playing;
                let player = playback.read(cx);
                if playing
                    && !player.video
                    && view.live_room.is_none()
                    && let Some(track) = player.current()
                    && !track.live
                    && view.lyric_source.as_ref() != Some(&track.source)
                {
                    view.fetch_lyrics(track.clone(), false, cx);
                }
                let level = playback.read(cx).volume;
                if view.volume.read(cx).value().end() != level {
                    view.volume.update(cx, |slider, cx| slider.set_value(level, window, cx));
                }
                if !view.dragging_seek {
                    let playback = playback.read(cx);
                    let fraction = if playback.duration_ms > 0 {
                        (playback.position_ms as f32 / playback.duration_ms as f32).clamp(0., 1.)
                    } else {
                        0.
                    };
                    view.seek.update(cx, |slider, cx| slider.set_value(fraction, window, cx));
                }
                cx.notify();
            }),
            cx.subscribe(&volume, |view, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                view.show_controls(cx);
                if view.playback.read(cx).volume != value.end() {
                    view.playback.update(cx, |player, cx| player.set_volume(value.end(), cx));
                }
            }),
            cx.subscribe(&seek, |view, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    view.dragging_seek = true;
                    view.scrub_ms = Some((view.playback.read(cx).duration_ms as f32 * value.end()) as i64);
                    view.show_controls(cx);
                }
                SliderEvent::Release(value) => {
                    view.dragging_seek = false;
                    view.scrub_ms = None;
                    let fraction = value.end();
                    view.playback.update(cx, |playback, cx| {
                        let target = (playback.duration_ms as f32 * fraction) as i64;
                        playback.seek(target, cx);
                    });
                }
            }),
        ];
        let executor = cx.background_executor().clone();
        let controls_timer = cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(500)).await;
                if this.update(cx, |view, cx| view.auto_hide(cx)).is_err() {
                    return;
                }
            }
        });
        Self::dev_hook(window, cx);
        let mut subscriptions = subscriptions;
        subscriptions.push(crate::ymix_live::observe_live(cx, |view: &mut Self, cx| {
            view.sync_live_room(cx);
            cx.notify();
        }));
        Self::follow_ymix_room(cx);
        subscriptions.push(cx.observe_global::<YmixServicesHandle>(|_, cx| Self::follow_ymix_room(cx)));
        let queue_scroll = ScrollHandle::new();
        let video_box = Rc::new(Cell::new((0, 0)));
        let audio_only_art = cx.new(|_| AudioOnlyArt::new(playback.clone(), video_box.clone()));
        Self {
            playback,
            sponsor_block,
            queue_scroll: queue_scroll.clone(),
            queue_focus: FocusList::new(Some(queue_scroll.clone())),
            queue_more_focus: LoadMoreFocus::new(cx),
            bar_focus: FocusList::new(None),
            reorder: Reorder::new(queue_scroll.clone()),
            queue_rows: LazyRows::new(queue_scroll, QUEUE_ROW_ESTIMATE),
            locate_shown: Rc::default(),
            video_layer: None,
            video_box,
            audio_only_art,
            parts: [None, None],
            audio_only: Cell::new(false),
            caption_strip: std::cell::RefCell::new(CaptionStrip::new()),
            reported_box: (0, 0),
            seek,
            dragging_seek: false,
            scrub_ms: None,
            hover_seek: None,
            preview_video: None,
            storyboard: None,
            preview_sheets: Default::default(),
            preview_task: None,
            preview_tile: None,
            seek_bounds: Rc::default(),
            chapter_video: None,
            chapters: Vec::new(),
            chapters_open: false,
            description: None,
            controls_shown: true,
            was_playing,
            shown_at: Rc::new(Cell::new(Instant::now())),
            held_menus: Rc::default(),
            picture_pressed: false,
            caption_focus: cx.focus_handle(),
            play_focus: cx.focus_handle(),
            overlay_focus: FocusList::new(None),
            keyboard_in_controls: Cell::new(false),
            fullscreen: false,
            queue_shown: true,
            discussion: None,
            watch_page: false,
            short_ids: Vec::new(),
            short_scroll: None,
            music_tab: 0,
            lyrics: Lyrics::Idle,
            lyric_source: None,
            lyric_request: 0,
            lyric_shift: 0,
            lyric_focus: false,
            karaoke: cx.global::<AppGraph>().settings.get_raw("music.karaoke").ok().flatten().as_deref()
                != Some("false"),
            verse_start: Cell::new(None),
            clip_start: None,
            timing_open: false,
            theatre: false,
            watch_scroll: ScrollHandle::new(),
            stage_height: 0.,
            marks: Vec::new(),
            compact_queue: false,
            show_stats: false,
            picture_click: None,
            volume,
            landscape: false,
            fullscreen_confirmed: false,
            video_fill: false,
            floating: false,
            video_window: None,
            live_rows: Default::default(),
            shown: false,
            ymix_started: true,
            live_room: None,
            _subscriptions: subscriptions,
            _controls_timer: controls_timer,
        }
    }

    /// Debug: `YMUSIC_DEV_NOWPLAYING=captions[:key,key*n,…]` opens the caption picker once the video's
    /// tracks are known. `watch[:…]` waits for progress, `fullscreen[:…]` also enters full screen. Keys are
    /// pressed (`*n`: n times) through the window's key dispatch.
    fn dev_hook(window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = std::env::var("YMUSIC_DEV_NOWPLAYING").ok().filter(|_| cfg!(debug_assertions)) else {
            return;
        };
        let (surface, keys) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
        let surface_full = surface == "fullscreen";
        let floating = surface == "pip";
        let preview = match surface {
            "preview-hover" => Some(false),
            "preview-drag" => Some(true),
            _ => None,
        };
        let restore_floating = !keys.is_empty();
        let captions = match surface {
            "captions" => true,
            "shorts" | "fullscreen" | "watch" | "pip" | "preview-hover" | "preview-drag" => false,
            _ => return,
        };
        let mut presses: Vec<&'static str> = if captions { vec!["enter"] } else { Vec::new() };
        for key in keys.split(',').filter(|key| !key.is_empty()) {
            let (key, times) = key.split_once('*').unwrap_or((key, "1"));
            let key: &'static str = Box::leak(key.trim().to_owned().into_boxed_str());
            presses.extend(std::iter::repeat_n(key, times.parse().unwrap_or(1)));
        }
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(500)).await;
                let ready = this.update(cx, |view, cx| {
                    view.show_controls(cx);
                    let playback = view.playback.read(cx);
                    if captions {
                        !playback.caption_tracks.is_empty()
                    } else {
                        playback.is_playing() && playback.position_ms > 0 && !playback.is_buffering_or_loading()
                    }
                });
                match ready {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
            if let Some(drag) = preview {
                this.update(cx, |view, cx| {
                    view.hover_seek = Some(0.32);
                    if drag {
                        view.seek.update(cx, |_, cx| cx.emit(SliderEvent::Change(0.58.into())));
                    }
                    view.show_controls(cx);
                })
                .ok();
                return;
            }
            if floating {
                this.update(cx, |_, cx| cx.emit(NowPlayingEvent::FloatVideo)).ok();
                if restore_floating {
                    executor.timer(Duration::from_secs(6)).await;
                    this.update(cx, |_, cx| cx.emit(NowPlayingEvent::Close)).ok();
                }
                return;
            }
            if surface_full && this.update_in(cx, |view, window, cx| view.toggle_fullscreen(window, cx)).is_err() {
                return;
            }
            executor.timer(Duration::from_millis(500)).await;
            let focused = this.update_in(cx, |view, window, cx| {
                window.focus(if captions { &view.caption_focus } else { &view.play_focus }, cx)
            });
            if focused.is_err() {
                return;
            }
            for key in presses {
                executor.timer(Duration::from_millis(400)).await;
                let pressed = cx.update(|window, cx| match Keystroke::parse(key) {
                    Ok(keystroke) => {
                        window.dispatch_keystroke(keystroke.clone(), cx);
                        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                    }
                    Err(error) => eprintln!("YMUSIC_DEV_NOWPLAYING: {key}: {error}"),
                });
                if pressed.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The shell shows or hides Now Playing.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if !shown {
            self.picture_click = None;
        }
        if !shown && !self.floating {
            self.hover_seek = None;
        }
        self.sync_live_room(cx);
    }

    /// The shell's window came into sight or went out of it.
    pub fn set_ymix_started(&mut self, started: bool, cx: &mut Context<Self>) {
        self.ymix_started = started;
        if let Some(live_room) = &mut self.live_room {
            live_room.set_started(started, cx);
        }
    }

    /// Holds the followed room's view while shown and following; dropping it stops viewing the chart.
    fn sync_live_room(&mut self, cx: &mut Context<Self>) {
        let wanted = self.shown && crate::ymix_live::live_locked(cx);
        let room = crate::ymix_services::current(cx).map(|ymix| ymix.room.clone()).filter(|_| wanted);
        let held = self.live_room.as_ref().map(LiveRoomView::room);
        if room.as_ref().map(Arc::as_ptr) == held.map(Arc::as_ptr) {
            return;
        }
        self.live_room = room.map(|room| LiveRoomView::new(room, self.ymix_started, cx));
    }

    /// Redraws the followed room's view with its room's state, for the room of ymix's current service.
    fn follow_ymix_room(cx: &mut Context<Self>) {
        let Some(ymix) = crate::ymix_services::current(cx) else { return };
        follow(ymix.room.subscribe(), cx, |view: &mut Self, _, cx| {
            if view.live_room.is_some() {
                cx.notify();
            }
        });
    }

    pub fn hide_video(&self) {
        if let Some(layer) = &self.video_layer {
            layer.hide();
        }
    }

    fn ensure_video_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.video_layer.is_some() && self.video_window == Some(window.window_handle().window_id()) {
            return;
        }
        if let Some(layer) = self.video_layer.take() {
            layer.hide();
        }
        let Some(layer) = VideoLayer::attach(window) else { return };
        let layer = Rc::new(layer);
        #[cfg(target_os = "macos")]
        {
            let pointer = layer.as_ptr();
            // SAFETY: the layer lives in this view for the app's lifetime, past Playback's use of it.
            self.playback.update(cx, |playback, _| unsafe { playback.attach_video_layer(pointer) });
        }
        #[cfg(not(target_os = "macos"))]
        {
            use futures::StreamExt;
            let (sender, mut pictures) = futures::channel::mpsc::unbounded::<()>();
            if let Some(presenter) = layer.presenter(move || {
                let _ = sender.unbounded_send(());
            }) {
                cx.spawn(async move |view, cx| {
                    while pictures.next().await.is_some() {
                        if view.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                })
                .detach();
                self.playback.update(cx, |playback, _| playback.attach_presenter(presenter));
            }
        }
        self.video_window = Some(window.window_handle().window_id());
        self.video_layer = Some(layer);
    }

    /// Shows the video controls and restarts their hide delay.
    fn show_controls(&mut self, cx: &mut Context<Self>) {
        self.controls_shown = true;
        self.shown_at.set(Instant::now());
        cx.notify();
    }

    /// Shows the controls and puts keyboard focus on Play, as Now Playing opens.
    pub fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_controls(cx);
        window.focus(&self.play_focus, cx);
    }

    /// A click on the bare picture: hides the controls when they show, else shows them.
    fn toggle_controls(&mut self, cx: &mut Context<Self>) {
        if self.controls_shown {
            self.controls_shown = false;
            cx.notify();
        } else {
            self.show_controls(cx);
        }
    }

    /// Hides the controls once they have shown for `CONTROLS_HIDE_AFTER` while playing, unless the
    /// seek bar is held or a menu of theirs is open.
    fn auto_hide(&mut self, cx: &mut Context<Self>) {
        if self.controls_shown
            && self.playback.read(cx).is_playing()
            && !self.dragging_seek
            && self.hover_seek.is_none()
            && self.held_menus.get() == 0
            && !self.keyboard_in_controls.get()
            && self.shown_at.get().elapsed() >= CONTROLS_HIDE_AFTER
        {
            self.controls_shown = false;
            cx.notify();
        }
    }

    pub fn transport_focused(&self, window: &Window) -> bool {
        self.play_focus.is_focused(window)
    }

    fn set_discussion(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.discussion.is_some() {
            return;
        }
        self.discussion = if open {
            let Some(video_id) = self.playback.read(cx).current().and_then(|item| item.video_id()).map(str::to_owned)
            else {
                return;
            };
            let view = crate::video_details::VideoDetailsView::discussion(
                video_id.clone(),
                self.watch_page.then(|| self.watch_scroll.clone()),
                window,
                cx,
            );
            let metadata = cx.subscribe(&view, |player, _, event: &crate::video_details::WatchDescription, cx| {
                player.chapters = event.0.as_deref().map(parse_chapters).unwrap_or_default();
                player.description = event.0.clone();
                cx.notify();
            });
            let navigate = cx.subscribe(&view, |_, _, event: &crate::feed::Navigate, cx| {
                cx.emit(NowPlayingEvent::DiscussionChannel(crate::feed::Navigate {
                    source: event.source.clone(),
                    title: event.title.clone(),
                }));
            });
            Some(Discussion { video_id, view, _navigate: navigate, _metadata: metadata })
        } else {
            None
        };
        cx.notify();
    }

    fn discussion_tabs(&self, cx: &mut Context<Self>) -> Div {
        let open = self.discussion.is_some();
        let tab = |id: &'static str, label: &'static str, active: bool| {
            let button = Button::new(id).rounded_full().small().label(label);
            if active { button.primary() } else { button.outline() }.toggled(active)
        };
        h_flex()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .child(
                tab("watch-up-next", t(Str::UpNext), !open)
                    .on_click(cx.listener(|view, _, window, cx| view.set_discussion(false, window, cx))),
            )
            .child(
                tab("watch-comments", t(Str::VideoDetailsComments), open)
                    .tooltip("Comments (D)")
                    .on_click(cx.listener(|view, _, window, cx| view.set_discussion(true, window, cx))),
            )
    }

    /// Any key brings hidden controls back, so Tab can reach them again.
    pub fn player_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.discussion.as_ref().is_some_and(|panel| panel.view.read(cx).typing(window, cx)) {
            return;
        }
        self.show_controls(cx);
        let modifiers = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if !modifiers.platform && !modifiers.alt && self.held_menus.get() == 0 && !crate::ymix_live::live_locked(cx) {
            let p = self.playback.read(cx);
            match key {
                "." | "," | ">" | "<" | "period" | "comma"
                    if !modifiers.control
                        && (modifiers.shift || matches!(key, "<" | ">"))
                        && !p.live
                        && !p.rate_locked =>
                {
                    let mut effects = p.effects;
                    let faster = matches!(key, "." | ">" | "period");
                    effects.speed = (effects.speed + if faster { 0.25 } else { -0.25 }).clamp(0.25, 4.);
                    self.playback.update(cx, |p, cx| p.set_effects(effects, cx));
                    window.push_notification(format!("Playback speed  {:.2}×", effects.speed), cx);
                    cx.stop_propagation();
                    return;
                }
                "n" | "N" | "p" | "P" if modifiers.shift && !modifiers.control => {
                    if !event.is_held {
                        let next = key.eq_ignore_ascii_case("n");
                        if self.in_shorts(cx) {
                            self.step_short(next, cx);
                        } else {
                            self.playback.update(cx, |p, cx| if next { p.next(cx) } else { p.previous(cx) });
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" | "right" if modifiers.control && !modifiers.shift && self.watch_page => {
                    self.watch_command(if key == "left" { "[" } else { "]" }, window, cx);
                    cx.stop_propagation();
                    return;
                }
                "." | "," | "period" | "comma"
                    if !modifiers.modified() && p.video && p.seekable && !p.is_playing() && !p.live =>
                {
                    let ms = if self.quality_choices(cx).is_some_and(|q| q.label.contains("p60")) { 17 } else { 33 };
                    let step = if matches!(key, "." | "period") { ms } else { -ms };
                    self.playback.update(cx, |p, cx| p.seek_by(step, cx));
                    cx.stop_propagation();
                    return;
                }
                "home" | "end" if !modifiers.modified() && p.seekable && !p.live => {
                    self.playback.update(cx, |p, cx| p.seek(if key == "home" { 0 } else { p.duration_ms.max(0) }, cx));
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if event.is_held
            || modifiers.platform
            || modifiers.control
            || modifiers.alt
            || modifiers.shift
            || self.held_menus.get() != 0
        {
            return;
        }
        if self.watch_page && !self.fullscreen && self.watch_command(event.keystroke.key.as_str(), window, cx) {
            cx.stop_propagation();
            return;
        }
        match event.keystroke.key.as_str() {
            "w" if !self.watch_page && self.live_room.is_none() && self.shows_audio_only(cx) => {
                self.toggle_karaoke(cx);
            }
            "d" if !self.watch_page && self.live_room.is_none() && self.shows_audio_only(cx) => {
                self.music_tab = if self.music_tab == 2 { 1 } else { 2 };
                cx.notify();
            }
            "t" if !self.watch_page && self.live_room.is_none() && self.shows_audio_only(cx) => {
                if self.music_tab == 1 && matches!(self.lyrics, Lyrics::Timed(_)) {
                    self.lyric_focus = !self.lyric_focus;
                }
                self.music_tab = 1;
                cx.notify();
            }
            "r" if !crate::ymix_live::live_locked(cx) => self.playback.update(cx, |player, cx| player.mark_range(cx)),
            "i" if !self.fullscreen => cx.emit(NowPlayingEvent::Close),
            "f" => self.toggle_fullscreen(window, cx),
            "t" if (self.landscape || self.watch_page) && !self.fullscreen => self.toggle_queue(cx),
            "d" if self.watch_page && !self.video_only() => {
                self.compact_queue = false;
                let offset = if self.watch_scroll.offset().y < px(-10.) { 0. } else { -self.stage_height - 52. };
                self.watch_scroll.set_offset(point(px(0.), px(offset)));
                cx.notify();
            }
            "d" if !self.video_only() => self.set_discussion(self.discussion.is_none(), window, cx),
            "m" => self.playback.update(cx, |player, cx| player.toggle_mute(cx)),
            "c" => self.playback.update(cx, |player, cx| player.set_captions(!player.captions, cx)),
            key if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() && !crate::ymix_live::live_locked(cx) => {
                let tenth = i64::from(key.as_bytes()[0] - b'0');
                self.playback.update(cx, |player, cx| {
                    if player.seekable && !player.live && player.duration_ms > 0 {
                        player.seek(player.duration_ms * tenth / 10, cx);
                    }
                });
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Keeps the controls up while the menu `bit` is open, and for the usual delay after it closes.
    fn hold_while_open(&self, bit: u8) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let (held, shown_at) = (self.held_menus.clone(), self.shown_at.clone());
        move |open, _, _| {
            held.set(if *open { held.get() | bit } else { held.get() & !bit });
            shown_at.set(Instant::now());
        }
    }

    /// Enters full screen, or leaves it together with the window's.
    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.floating {
            return;
        }
        if self.fullscreen {
            self.end_fullscreen();
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        } else {
            self.fullscreen = true;
            if !window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.fullscreen_confirmed = window.is_fullscreen();
        }
        self.show_controls(cx);
    }

    fn end_fullscreen(&mut self) {
        self.fullscreen = false;
        self.fullscreen_confirmed = false;
    }

    fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        if self.watch_page {
            self.compact_queue = false;
            self.theatre = !self.theatre;
            self.watch_scroll.set_offset(point(px(0.), px(0.)));
        } else {
            self.queue_shown = !self.queue_shown;
        }
        self.show_controls(cx);
    }

    /// The video alone, with its own controls layout: landscape with the queue hidden, or a portrait
    /// full screen.
    pub fn leave_theatre(&mut self, cx: &mut Context<Self>) -> bool {
        if self.compact_queue {
            self.compact_queue = false;
            cx.notify();
            return true;
        }
        if !self.watch_page || !self.theatre {
            return false;
        }
        self.toggle_queue(cx);
        true
    }

    fn video_only(&self) -> bool {
        self.floating || self.fullscreen || (!self.watch_page && self.landscape && !self.queue_shown)
    }

    fn render_play_button(
        &self,
        playing: bool,
        buffering: bool,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = t(if playing { Str::CdPause } else { Str::CdPlay });
        let button = div().id("np-play").role(Role::Button).aria_label(label);
        self.overlay_focus
            .item_for(OVERLAY_PLAY, &self.play_focus, button, cx)
            .block_mouse_except_scroll()
            .size(px(even(PLAY_BUTTON * scale)))
            .flex_shrink_0()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(black().opacity(0.42))
            .text_color(white())
            .opacity(if buffering { 0.6 } else { 1. })
            .child(
                Icon::new(if playing { MaterialIcon::Pause } else { MaterialIcon::PlayArrow })
                    .with_size(px(even(PLAY_ICON * scale))),
            )
            .on_click(cx.listener(|view, _, _, cx| view.playback.update(cx, |playback, cx| playback.toggle(cx))))
    }

    /// Audio only by the user's pick or because the item has no picture.
    fn shows_audio_only(&self, cx: &App) -> bool {
        let playback = self.playback.read(cx);
        let track = playback.has_video_track();
        let shown = !playback.video || track == Some(false) || (track.is_none() && self.audio_only.get());
        self.audio_only.set(shown);
        shown
    }

    fn seek_preview_time(&self, duration: i64) -> Option<i64> {
        self.scrub_ms.or_else(|| self.hover_seek.map(|fraction| (duration as f32 * fraction) as i64))
    }

    fn reset_preview(&mut self, window: &mut Window, cx: &App) {
        self.preview_video = None;
        self.storyboard = None;
        self.preview_sheets.clear();
        self.preview_task = None;
        if let Some((_, image)) = self.preview_tile.take()
            && let Err(error) = window.drop_image(image)
        {
            cx.global::<AppGraph>().log.warn("Could not release a seek preview image", Some(error.as_ref()));
        }
    }

    fn sync_seek_preview(&mut self, video_id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_video.is_some() && self.preview_video.as_deref() != video_id {
            self.reset_preview(window, cx);
        }
        let playback = self.playback.read(cx);
        if playback.live || !playback.seekable || self.video_layer.is_none() {
            return;
        }
        let duration = playback.duration_ms;
        let Some(time) = self.seek_preview_time(duration).filter(|_| duration > 0) else { return };
        let Some(video_id) = video_id else { return };
        if self.preview_video.is_none() {
            let id = video_id.to_owned();
            self.preview_video = Some(id.clone());
            let result = crate::graph::on_core(cx, async move { crate::seek_preview::storyboard(&id).await });
            self.preview_task = Some(cx.spawn(async move |view, cx| {
                let result = result.await.flatten();
                view.update(cx, |view, cx| {
                    view.storyboard = result;
                    view.preview_task = None;
                    cx.notify();
                })
                .ok();
            }));
            return;
        }
        let Some(board) = self.storyboard.clone() else { return };
        let target = board.frame(time);
        if self.preview_tile.as_ref().is_some_and(|(frame, _)| *frame == target) {
            return;
        }
        if let Some((_, image)) = self.preview_tile.take()
            && let Err(error) = window.drop_image(image)
        {
            cx.global::<AppGraph>().log.warn("Could not release a seek preview image", Some(error.as_ref()));
        }
        if let Some((_, sheet)) = self.preview_sheets.iter().find(|(index, _)| *index == target.0) {
            self.preview_tile =
                sheet.as_ref().and_then(|image| board.tile(image, target.1)).map(|image| (target, image));
        } else if self.preview_task.is_none() {
            let result = crate::graph::on_core(cx, async move { board.sheet(target.0).await });
            self.preview_task = Some(cx.spawn(async move |view, cx| {
                let result = result.await.flatten();
                view.update(cx, |view, cx| {
                    if view.preview_sheets.len() >= 4 {
                        view.preview_sheets.pop_front();
                    }
                    view.preview_sheets.push_back((target.0, result));
                    view.preview_task = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    fn render_video(
        &mut self,
        current: &QueueItem,
        fill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_seek_preview(current.video_id(), window, cx);
        let audio_only = self.shows_audio_only(cx);
        let playback = self.playback.read(cx);
        let playing = playback.is_playing();
        let buffering = playback.is_buffering_or_loading();
        let (shown_position, shown_duration) =
            crate::ymix_live::live_shown(self.scrub_ms.unwrap_or(playback.position_ms), playback.duration_ms, cx);
        let play_clock = PlayClock::new(shown_position, shown_duration, playback.live);
        let (duration, seekable) = (playback.duration_ms, playback.seekable);
        let layer = self.video_layer.clone();
        let video_box = self.video_box.clone();
        let show_video = !audio_only && layer.is_some();
        let controls = self.controls_shown;
        let overlay = (controls && (!self.in_shorts(cx) || self.video_only()))
            .then(|| self.render_overlay(current, playing, buffering, (&play_clock, duration, seekable), cx));

        div()
            .id("video-area")
            .on_mouse_move(cx.listener(|view, _, _, cx| {
                view.shown_at.set(Instant::now());
                if !view.controls_shown {
                    view.show_controls(cx);
                }
            }))
            .relative()
            .overflow_hidden()
            .map(|frame| if fill { frame.size_full() } else { frame.w_full().aspect_ratio(16. / 9.) })
            .when_some(layer.clone().filter(|_| show_video), |frame, layer| layer.underlay(frame))
            .when(!show_video, |frame| frame.bg(black()).child(self.audio_only_art.clone()))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        if let Some(layer) = &layer {
                            layer.place(bounds, show_video);
                        }
                        let width = f32::from(bounds.size.width) as i32;
                        let height = f32::from(bounds.size.height) as i32;
                        video_box.set((width, height));
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when_some(self.caption_overlay(controls, audio_only, cx), |frame, captions| frame.child(captions))
            .when(!audio_only, |frame| frame.children(crate::fps_badge::badge(&self.playback, cx)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(MouseButton::Left, cx.listener(|view, _, _, _| view.picture_pressed = true))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|view, _, _, _| view.picture_pressed = false))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, window, cx| {
                            if std::mem::take(&mut view.picture_pressed) {
                                if event.click_count == 2 {
                                    view.picture_click = None;
                                    view.toggle_fullscreen(window, cx);
                                } else if view.watch_page {
                                    let executor = cx.background_executor().clone();
                                    view.picture_click = Some(cx.spawn(async move |weak, cx| {
                                        executor.timer(Duration::from_millis(260)).await;
                                        weak.update(cx, |player, cx| {
                                            player.playback.update(cx, |playback, cx| playback.toggle(cx));
                                            player.show_controls(cx);
                                        })
                                        .ok();
                                    }));
                                } else {
                                    view.toggle_controls(cx);
                                }
                            }
                        }),
                    ),
            )
            .children(overlay)
            .children(
                self.live_room
                    .as_ref()
                    .and_then(|live| live.listeners_badge(cx))
                    .map(|badge| div().absolute().top(px(8.)).right(px(8.)).child(badge)),
            )
            .when_some(self.failure_panel(controls, cx), |frame, panel| frame.child(panel))
            .into_any_element()
    }

    /// `VideoOverlayControls`: a scrim, the title top left, the transport centered, and along the bottom
    /// the time row and the seek bar, with video-only full screen's actions row under them, all growing
    /// with the video box.
    fn render_overlay(
        &self,
        current: &QueueItem,
        playing: bool,
        buffering: bool,
        (play_clock, duration, seekable): (&PlayClock, i64, bool),
        cx: &mut Context<Self>,
    ) -> Div {
        let fullscreen = self.fullscreen;
        let scale = overlay_scale(self.video_box.get());
        let (glyph, hit) = (ICON * scale, HIT * scale);
        let live_locked = crate::ymix_live::live_locked(cx);
        let transport_icon = |id: &'static str, icon: MaterialIcon, label: &'static str, cx: &App| {
            on_video(sized_action_icon(id, icon, label, even(glyph), even(hit)), cx)
        };
        let locked_icon = |id: &'static str, icon: MaterialIcon, label: &'static str, cx: &App| {
            transport_icon(id, icon, label, cx).disabled(live_locked)
        };
        let transport =
            h_flex()
                .w_full()
                .layout_direction(LayoutDirection::Ltr)
                .max_w(px(480. * scale))
                .px(px(20.))
                .py(px(14.))
                .justify_evenly()
                .items_center()
                .child(self.overlay_focus.button(
                    OVERLAY_REWIND,
                    locked_icon("np-rewind", MaterialIcon::FastRewind, t(Str::CdRewind10), cx).on_click(cx.listener(
                        |view, _, _, cx| view.playback.update(cx, |playback, cx| playback.seek_by(-SKIP_MS, cx)),
                    )),
                    cx,
                ))
                .child(self.overlay_focus.button(
                    OVERLAY_PREVIOUS,
                    locked_icon("np-previous", MaterialIcon::SkipPrevious, t(Str::CdPrevious), cx).on_click(
                        cx.listener(|view, _, _, cx| view.playback.update(cx, |playback, cx| playback.previous(cx))),
                    ),
                    cx,
                ))
                .child(self.render_play_button(playing, buffering, scale, cx))
                .child(self.overlay_focus.button(
                    OVERLAY_NEXT,
                    locked_icon("np-next", MaterialIcon::SkipNext, t(Str::CdNext), cx).on_click(
                        cx.listener(|view, _, _, cx| view.playback.update(cx, |playback, cx| playback.next(cx))),
                    ),
                    cx,
                ))
                .child(self.overlay_focus.button(
                    OVERLAY_FORWARD,
                    locked_icon("np-forward", MaterialIcon::FastForward, t(Str::CdForward10), cx).on_click(
                        cx.listener(|view, _, _, cx| {
                            view.playback.update(cx, |playback, cx| playback.seek_by(SKIP_MS, cx))
                        }),
                    ),
                    cx,
                ));

        let time_size = px(11. * scale);
        let elapsed = play_clock.elapsed.as_ref().map(|elapsed| format!("{elapsed} / "));
        let total_color = play_clock.total_color(cx.theme().primary, rgb(OVERLAY_INK).into());
        let total = match play_clock.live_button("np-live", seekable, &self.playback) {
            _ if live_locked => crate::ymix_view::live_tag(10. * scale, cx).into_any_element(),
            Some(button) => self
                .overlay_focus
                .button(
                    OVERLAY_LIVE,
                    button
                        .h(px(20. * scale))
                        .px(px(4. * scale))
                        .text_size(time_size)
                        .font_bold()
                        .text_color(total_color),
                    cx,
                )
                .into_any_element(),
            None => div().text_color(total_color).child(play_clock.total.clone()).into_any_element(),
        };
        let time = h_flex()
            .items_center()
            .layout_direction(LayoutDirection::Ltr)
            .text_size(time_size)
            .font_bold()
            .text_color(rgb(OVERLAY_INK))
            .when_some(elapsed, |row, elapsed| row.child(elapsed))
            .child(total);
        let video_only = self.video_only();
        let quality = video_only
            .then(|| self.quality_chip(Some(self.overlay_focus.handle(OVERLAY_QUALITY, cx)), Some(scale), cx))
            .flatten()
            .map(|chip| self.overlay_focus.wrap(OVERLAY_QUALITY, chip, cx));
        let volume = self.playback.read(cx).volume;
        let percent = (volume * 100.).round() as i32;
        let speaker = if volume <= 0. {
            MaterialIcon::VolumeOff
        } else if volume < 0.5 {
            MaterialIcon::VolumeDown
        } else {
            MaterialIcon::VolumeUp
        };
        let mute = transport_icon("watch-mute", speaker, if volume > 0. { "Mute (M)" } else { "Unmute (M)" }, cx)
            .on_click(cx.listener(|view, _, _, cx| {
                view.show_controls(cx);
                view.playback.update(cx, |player, cx| player.toggle_mute(cx));
            }));
        let sound = h_flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .bg(rgba(0x00000080))
            .child(self.overlay_focus.button(OVERLAY_MUTE, mute, cx))
            .when(self.video_box.get().0 >= (if self.watch_page { 555 } else { 460 }), |row| {
                let label = tf(Str::SoundVolume, &[&percent]);
                let stop = SliderStop { step: Some(0.05), ..SliderStop::new("watch-volume", label.clone()) };
                let slider = Slider::new(&self.volume).bg(white()).text_color(white()).accessibility_label(label);
                let width = if self.video_box.get().0 < 590 { 54. } else { 84. };
                row.child(self.overlay_focus.slider(OVERLAY_VOLUME, &self.volume, stop, slider, cx).w(px(width)))
                    .child(div().text_xs().w(px(42.)).text_color(white()).child(format!("{percent}%")))
            })
            .on_scroll(cx.listener(|view, event: &ScrollEvent, window, cx| {
                let dy = f32::from(event.delta.pixel_delta(window.line_height()).y);
                if dy != 0. {
                    view.show_controls(cx);
                    view.playback.update(cx, |p, cx| p.set_volume(p.volume + dy.signum() * 0.05, cx));
                    cx.stop_propagation();
                }
            }));
        let compact = self.video_box.get().0 < 710;
        let time_row = h_flex()
            .gap(px(4.))
            .items_center()
            .when(self.watch_page, |bar| {
                bar.child(self.render_play_button(playing, buffering, 0.68, cx)).when(!compact, |bar| {
                    bar.child(self.overlay_focus.button(
                        OVERLAY_NEXT,
                        locked_icon("watch-next", MaterialIcon::SkipNext, t(Str::CdNext), cx).on_click(
                            cx.listener(|view, _, _, cx| view.playback.update(cx, |player, cx| player.next(cx))),
                        ),
                        cx,
                    ))
                })
            })
            .child(sound)
            .child(time)
            .child(div().flex_1())
            .children(quality)
            .when_some(self.caption_button(glyph, hit, cx), |row, button| {
                row.child(self.overlay_focus.wrap_for(OVERLAY_CAPTIONS, &self.caption_focus, button, cx))
            })
            .when(self.watch_page && !compact && !video_only, |row| {
                let speed = crate::speed_pitch::trimmed(self.playback.read(cx).effects.speed);
                row.child(
                    Button::new("watch-speed")
                        .small()
                        .rounded_full()
                        .label(format!("{speed}×"))
                        .tooltip("Speed and pitch (V)")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::OpenSpeedPitch))),
                )
            })
            .when(self.watch_page && !video_only, |row| {
                let label = if self.theatre { "Exit Theatre (T)" } else { "Theatre mode (T)" };
                let toggle = sized_action_icon("watch-theatre", MaterialIcon::FitScreen, label, glyph, hit);
                row.child(
                    self.overlay_focus.button(
                        OVERLAY_QUEUE,
                        on_video(toggle, cx)
                            .toggled(self.theatre)
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_queue(cx))),
                        cx,
                    ),
                )
            })
            .when(self.landscape && !self.watch_page, |row| {
                let queue = self.queue_shown;
                let toggle = sized_action_icon(
                    "np-queue-toggle",
                    auto_mirrored(MaterialIcon::QueueMusicOutlined),
                    t(if queue { Str::CdHideQueue } else { Str::CdShowQueue }),
                    glyph,
                    hit,
                );
                row.child(
                    self.overlay_focus.button(
                        OVERLAY_QUEUE,
                        on_video(toggle, cx)
                            .when(queue, |button| button.text_color(cx.theme().primary))
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_queue(cx))),
                        cx,
                    ),
                )
            })
            .when(video_only && !self.shows_audio_only(cx), |row| {
                let fill = self.video_fill;
                let toggle = sized_action_icon(
                    "np-fill",
                    if fill { MaterialIcon::FitScreen } else { MaterialIcon::CropFree },
                    t(if fill { Str::CdFitVideo } else { Str::CdFillVideo }),
                    glyph,
                    hit,
                );
                row.child(self.overlay_focus.button(
                    OVERLAY_FILL,
                    on_video(toggle, cx).on_click(cx.listener(|view, _, _, cx| {
                        view.video_fill = !view.video_fill;
                        cx.notify();
                    })),
                    cx,
                ))
            })
            .child(
                self.overlay_focus.button(
                    OVERLAY_FULLSCREEN,
                    on_video(
                        sized_action_icon(
                            "np-fullscreen",
                            if fullscreen { MaterialIcon::FullscreenExit } else { MaterialIcon::Fullscreen },
                            t(if fullscreen { Str::CdExitFullscreen } else { Str::CdFullscreen }),
                            glyph,
                            hit,
                        ),
                        cx,
                    )
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_fullscreen(window, cx))),
                    cx,
                ),
            );
        let actions_row = video_only
            .then(|| h_flex().gap(px(4.)).items_center().children(self.overlay_player_actions(current, scale, cx)));
        let playback = self.playback.clone();
        let seek_stop = SliderStop {
            value_text: Some(play_clock.spoken.clone().into()),
            on_step: Some(Rc::new(move |delta, _, cx| {
                if !live_locked {
                    playback.update(cx, |playback, cx| playback.seek_by(delta as i64 * SEEK_KEY_STEP_MS, cx))
                }
            })),
            ..SliderStop::new("np-seek", t(Str::A11yPlaybackPosition))
        };
        let live_fraction = {
            let playback = self.playback.read(cx);
            let (position, duration) = crate::ymix_live::live_shown(playback.position_ms, playback.duration_ms, cx);
            position as f32 / duration.max(1) as f32
        };
        let bounds_capture = self.seek_bounds.clone();
        let marks: Vec<_> = self
            .marks
            .iter()
            .filter(|time| **time < duration)
            .map(|time| *time as f32 / duration.max(1) as f32)
            .collect();
        let chapter_ticks: Vec<_> = self
            .chapters
            .iter()
            .skip(1)
            .filter(|(time, _)| *time < duration)
            .map(|(time, _)| *time as f32 / duration.max(1) as f32)
            .collect();
        let preview =
            self.seek_preview_time(duration).filter(|_| seekable && duration > 0 && !live_locked).map(|time| {
                let fraction = time as f32 / duration as f32;
                let image = self.preview_tile.as_ref().map(|(_, image)| image.clone());
                let chapter = self.chapters.iter().rev().find(|(start, _)| *start <= time);
                div()
                    .absolute()
                    .bottom(px(if self.watch_page { 26. } else { 29. + hit }))
                    .left(relative(fraction.clamp(0., 1.)))
                    .ml(px(-176. * fraction.clamp(0., 1.)))
                    .w(px(176.))
                    .overflow_hidden()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(black().opacity(0.9))
                    .text_color(white())
                    .text_xs()
                    .when_some(image, |bubble, image| {
                        bubble.child(img(image).w_full().h(px(90.)).rounded_sm().object_fit(ObjectFit::Contain))
                    })
                    .child(div().font_semibold().child(crate::mini_player::clock(time)))
                    .when_some(chapter, |bubble, (_, label)| bubble.child(div().truncate().child(label.clone())))
            });
        let seek = self
            .overlay_focus
            .slider(
                OVERLAY_SEEK,
                &self.seek,
                seek_stop,
                if live_locked {
                    crate::ymix_view::live_progress(live_fraction, white().opacity(0.32), cx)
                } else {
                    div()
                        .relative()
                        .child(crate::playback::buffered_band(
                            self.playback.read(cx).buffered_fraction(),
                            cx.theme().primary,
                        ))
                        .child(
                            Slider::new(&self.seek)
                                .when(self.watch_page, |slider| slider.bg(rgb(0xff2049)).text_color(rgb(0xff2049)))
                                .h(px(20.))
                                .accessibility_label(t(Str::A11yPlaybackPosition))
                                .disabled(!seekable || duration <= 0 || live_locked),
                        )
                        .child(crate::sponsor_block::skip_marks(
                            self.playback.read(cx).skip_segments(),
                            duration,
                            self.seek.read(cx).percentage().end,
                        ))
                },
                cx,
            )
            .relative()
            .child(canvas(|_, _, _| {}, move |bounds, _, _, _| bounds_capture.set(Some(bounds))).absolute().inset_0())
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if let Some(bounds) = view.seek_bounds.get() {
                    let fraction = (f32::from(event.position.x - bounds.origin.x)
                        / f32::from(bounds.size.width).max(1.))
                    .clamp(0., 1.);
                    if view.hover_seek.is_none_or(|old| (old - fraction).abs() > 0.001) {
                        view.hover_seek = Some(fraction);
                        cx.notify();
                    }
                }
            }))
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if !hovered && view.hover_seek.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for fraction in marks {
                            let x = bounds.left() + bounds.size.width * fraction;
                            window.paint_quad(fill(
                                Bounds::new(point(x, bounds.top() + px(2.)), size(px(3.), px(15.))),
                                rgb(0xff3054),
                            ));
                        }
                        for fraction in chapter_ticks {
                            let x = bounds.left() + bounds.size.width * fraction;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(x, bounds.top() + (bounds.size.height - px(7.)) / 2.),
                                    size(px(1.), px(7.)),
                                ),
                                white().opacity(0.75),
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(preview)
            .block_mouse_except_scroll();

        let artist = self.artist_line(STOP_CHANNEL_OVERLAY, current, cx);
        let closes = video_only && !fullscreen;
        let close = closes.then(|| {
            self.overlay_focus.button(
                OVERLAY_CLOSE,
                on_video(
                    sized_action_icon(
                        "np-overlay-close",
                        MaterialIcon::KeyboardArrowDown,
                        t(Str::CdMinimize),
                        glyph,
                        hit,
                    ),
                    cx,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Close))),
                cx,
            )
        });
        let title = h_flex()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .items_center()
            .pl(px(if closes { 4. } else { 16. } * scale))
            .pr(px(16. * scale))
            .pt(px(11. * scale))
            .children(close)
            .child(
                v_flex()
                    .min_w_0()
                    .items_start()
                    .child(
                        div()
                            .max_w_full()
                            .text_size(px(13.5 * scale))
                            .font_bold()
                            .truncate()
                            .child(current.title.clone()),
                    )
                    .when_some(artist, |column, artist| {
                        column.child(
                            artist
                                .max_w_full()
                                .pt(px(3. * scale))
                                .text_size(px(11. * scale))
                                .text_color(rgb(OVERLAY_ARTIST)),
                        )
                    }),
            );

        div()
            .absolute()
            .inset_0()
            .bg(black().opacity(if self.watch_page { 0.02 } else { 0.24 }))
            .text_color(white())
            .when(!self.watch_page || video_only, |layer| layer.child(title))
            .when(self.watch_page && self.show_stats, |layer| {
                let playback = self.playback.read(cx);
                let (width, height) = self.video_box.get();
                layer.child(
                    div().absolute().top_3().left_3().px_3().py_2().rounded_md().bg(rgba(0x090a0fdd)).text_xs().child(
                        format!(
                            "{} × {} view   •   {:.1}s buffered   •   {}×",
                            width,
                            height,
                            (playback.buffered_ms - playback.position_ms).max(0) as f32 / 1000.,
                            crate::speed_pitch::trimmed(playback.effects.speed)
                        ),
                    ),
                )
            })
            .when(self.watch_page && !self.marks.is_empty(), |layer| {
                layer.child(
                    div()
                        .absolute()
                        .top_3()
                        .right_3()
                        .rounded_full()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .bg(rgba(0x16070dd9))
                        .child(format!(
                            "{}  •  {}",
                            self.marks.len(),
                            crate::mini_player::clock(*self.marks.last().unwrap_or(&0))
                        )),
                )
            })
            .when(!self.watch_page, |layer| {
                layer.child(div().absolute().inset_0().flex().items_center().justify_center().child(transport))
            })
            .child(
                v_flex()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .px(px(11. * scale))
                    .pb(px(8. * scale))
                    .when(self.watch_page, |bar| {
                        bar.pt_5().bg(linear_gradient(
                            180.,
                            linear_color_stop(rgba(0x00000000), 0.),
                            linear_color_stop(rgba(0x000000cf), 1.),
                        ))
                    })
                    .map(|bar| {
                        if self.watch_page { bar.child(seek).child(time_row) } else { bar.child(time_row).child(seek) }
                    })
                    .children(actions_row),
            )
    }

    /// The CC control, absent when the video has no caption tracks: Off, each track, and YouTube's
    /// auto-translations in a submenu; a pick turns captions on.
    fn caption_button(&self, glyph: f32, hit: f32, cx: &App) -> Option<AnyElement> {
        let playback = self.playback.read(cx);
        if playback.caption_tracks.is_empty() {
            return None;
        }
        let (visible, selected) = (playback.captions, playback.caption_selected.clone());
        let is_on = move |track: &CaptionTrack| {
            visible && selected.as_deref().is_some_and(|id| id == track.vss_id || id == track.language_code)
        };
        let (translations, tracks): (Vec<CaptionTrack>, Vec<CaptionTrack>) =
            playback.caption_tracks.iter().cloned().partition(|track| track.kind == AUTO_TRANSLATE_KIND);
        let on_track =
            tracks.iter().chain(&translations).find(|track| is_on(track)).map(|track| track.display_name.clone());
        let state = on_track.unwrap_or_else(|| t(Str::CaptionsOff).to_owned());
        let label = format!("{}, {state}", t(Str::CdCaptions));
        let caption_glyph = if visible { MaterialIcon::ClosedCaption } else { MaterialIcon::ClosedCaptionOffOutlined };
        let target = self.playback.clone();
        Some(
            on_video_menu(sized_action_icon("np-captions", caption_glyph, label, glyph, hit), cx)
                .track_focus(&self.caption_focus)
                .when(visible, |button| button.text_color(cx.theme().primary))
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, window, cx| {
                    let off = target.clone();
                    menu = menu.item(
                        PopupMenuItem::new(t(Str::CaptionsOff))
                            .checked(!visible)
                            .on_click(move |_, _, cx| off.update(cx, |playback, cx| playback.set_captions(false, cx))),
                    );
                    let pick = |track: &CaptionTrack| {
                        let (playback, id) = (target.clone(), track.vss_id.clone());
                        let code = track.language_code.clone();
                        PopupMenuItem::new(track.display_name.clone()).checked(is_on(track)).on_click(
                            move |_, _, cx| {
                                playback.update(cx, |playback, cx| playback.select_caption(id.clone(), cx));
                                record_caption_language(code.clone(), cx);
                            },
                        )
                    };
                    for track in &tracks {
                        menu = menu.item(pick(track));
                    }
                    if !translations.is_empty() {
                        let current =
                            translations.iter().find(|track| is_on(track)).map(|track| track.display_name.clone());
                        let title = match current {
                            Some(name) => format!("{} · {name}", t(Str::CaptionsAutoTranslate)),
                            None => t(Str::CaptionsAutoTranslate).to_owned(),
                        };
                        let mut items = Vec::new();
                        let recent: Vec<&CaptionTrack> =
                            in_recent_languages(&translations, &recent_caption_languages(cx), |track| {
                                &track.language_code
                            })
                            .into_iter()
                            .map(|index| &translations[index])
                            .collect();
                        if !recent.is_empty() {
                            items.extend(recent.into_iter().map(&pick));
                            items.push(PopupMenuItem::separator());
                        }
                        items.extend(translations.iter().map(&pick));
                        let items = std::rc::Rc::new(std::cell::RefCell::new(Some(items)));
                        menu = menu.submenu(title, window, cx, move |mut submenu, _, _| {
                            for item in items.borrow_mut().take().into_iter().flatten() {
                                submenu = submenu.item(item);
                            }
                            submenu.min_w(px(240.)).max_w(px(240.)).max_h(px(360.)).scrollable(true)
                        });
                    }
                    menu.scrollable(true)
                })
                .on_open_change(self.hold_while_open(MENU_CAPTIONS))
                .into_any_element(),
        )
    }

    /// The failure on a dark panel at the picture's bottom, above the controls strip while it shows:
    /// the message, then Sign in and Retry when they apply.
    fn failure_panel(&self, controls: bool, cx: &mut Context<Self>) -> Option<Div> {
        let PlaybackState::Error(failure) = &self.playback.read(cx).state else { return None };
        let failure = failure.clone();
        let accent = cx.theme().primary;
        let action = |id: &'static str, label: &'static str| {
            Button::new(id).ghost().small().label(label).text_color(accent).font_semibold().block_mouse_except_scroll()
        };
        let strip = self.controls_strip();
        let mut actions = h_flex().gap_1().items_center();
        if failure.needs_sign_in() {
            actions = actions.child(
                self.overlay_focus.button(
                    OVERLAY_SIGN_IN,
                    action("np-error-signin", t(Str::SigninButton))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::SignIn))),
                    cx,
                ),
            );
        }
        if failure.retry {
            actions = actions.child(self.overlay_focus.button(
                OVERLAY_RETRY,
                action("np-error-retry", t(Str::Retry)).on_click(
                    cx.listener(|view, _, _, cx| view.playback.update(cx, |playback, cx| playback.retry(cx))),
                ),
                cx,
            ));
        }
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(if controls { strip } else { 44. }))
                .flex()
                .justify_center()
                .px_4()
                .child(
                    v_flex()
                        .items_center()
                        .max_w(px(560.))
                        .px(px(14.))
                        .py_2()
                        .rounded(px(8.))
                        .bg(black().opacity(0.8))
                        .child(
                            alert("np-error", failure.text())
                                .text_color(white())
                                .text_size(px(13.))
                                .text_center()
                                .line_clamp(2),
                        )
                        .child(actions),
                ),
        )
    }

    /// The cues on the picture's bottom, left-aligned at YouTube's inset, newest at the bottom;
    /// above the controls strip while it shows.
    fn caption_overlay(&self, controls: bool, audio_only: bool, cx: &App) -> Option<Div> {
        let playback = self.playback.read(cx);
        if !playback.captions || playback.caption_lines.is_empty() {
            return None;
        }
        let look = crate::caption_style::CaptionLook::load(cx.global::<AppGraph>().settings.as_ref());
        let row = CAPTION_ROW * look.scale;
        let (width, height) = self.video_box.get();
        let (width, height) = (width as f32, height as f32);
        let inset = if width.min(height) < 600. {
            if height > width { 0.03 } else { 0.05 }
        } else {
            0.1 + 0.1 * ((width - 600.) / (1920. - 600.)).clamp(0., 1.)
        };
        // The picture is contain-fit (the whole box when it fills): captions go in the bar under it when
        // two rows fit there clear of the controls, else over its bottom.
        let (picture_width, picture_height) = if audio_only || self.video_fill {
            (width, height)
        } else if width / height.max(1.) <= VIDEO_RATIO {
            (width, width / VIDEO_RATIO)
        } else {
            (height * VIDEO_RATIO, height)
        };
        let bar = (height - picture_height) / 2.;
        let controls_strip = self.controls_strip();
        let under_picture = bar >= CAPTION_TWO_ROWS * look.scale + controls_strip + 8.;
        let side = (width - picture_width) / 2. + picture_width * inset;
        let cue_width = (width - side * 2.).max(1.);
        let mut strip = self.caption_strip.borrow_mut();
        let entries = strip.advance(&playback.caption_lines);
        // Cue heights are estimated from the text (gpui lays text out later), with a box per cue.
        let heights: Vec<f32> =
            entries.iter().map(|(_, text)| cue_height(text, cue_width / look.scale) * look.scale).collect();
        let total: f32 = heights.iter().sum();
        let newest = heights.last().copied().unwrap_or(0.);
        let box_height = total.min((row * 2.).max(newest));
        let tail: f32 = heights.iter().rev().take(strip.tail_count).sum();
        // A single row joining the window scrolls in; anything taller swaps.
        let roll_up = if tail < row * 1.5 { tail } else { 0. };
        let progress = (strip.changed_at.elapsed().as_secs_f32() / CAPTION_SCROLL.as_secs_f32()).min(1.);
        let eased = 1. - (1. - progress).powi(3);
        let offset = (1. - eased) * roll_up;
        let animating = roll_up > 0. && progress < 1.;
        let mut column = v_flex().items_start().absolute().left_0().right_0().bottom(px(-offset));
        for (_, text) in &entries {
            column = column.child(div().pb(px(CAPTION_GAP)).child(crate::caption_style::cue(text.clone(), look)));
        }
        let frames = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if animating {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .size_0();
        let window_box = div().relative().h(px(box_height)).overflow_hidden().child(column).child(frames);
        let placed = div().absolute().left_0().right_0().px(px(side));
        Some(if under_picture {
            placed.top(px(bar + picture_height + 8.)).child(window_box)
        } else {
            let bottom = (bar + 12.).max(if controls { controls_strip } else { 12. });
            placed.bottom(px(bottom)).child(window_box)
        })
    }

    /// The artist line; a YouTube video's opens its channel once the player names it.
    fn artist_line(&self, stop: usize, current: &QueueItem, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let details = self.playback.read(cx).current_details().cloned();
        let text =
            current.artist.clone().or_else(|| details.as_ref().and_then(|details| details.channel_title.clone()))?;
        let line = div().id(("np-channel", stop)).truncate().child(text.clone());
        let Some(url) = details.and_then(|details| details.channel_url) else { return Some(line) };
        Some(
            self.bar_focus
                .item(stop, line.role(Role::Link).aria_label(text.clone()), cx)
                .cursor_pointer()
                .block_mouse_except_scroll()
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(NowPlayingEvent::OpenChannel { url: url.clone(), title: text.clone() })
                })),
        )
    }

    /// The JVM `qualityChoices`: None while the item offers no choice.
    fn quality_choices(&self, cx: &App) -> Option<QualityChoices> {
        let quality = self.playback.read(cx).video_quality();
        if quality.options.is_empty() {
            return None;
        }
        let label = |token: &str, fallback: &str| match token {
            QUALITY_AUTO => t(Str::VideoQualityAuto).to_owned(),
            QUALITY_AUDIO_ONLY => t(Str::AudioOnly).to_owned(),
            _ => fallback.to_owned(),
        };
        let choices: Vec<(String, String)> =
            quality.options.iter().map(|(token, text)| (token.clone(), label(token, text))).collect();
        let current = choices
            .iter()
            .find(|(token, _)| *token == quality.actual)
            .map(|(_, text)| text.clone())
            .unwrap_or_else(|| label(&quality.actual, &quality.actual));
        Some(QualityChoices { label: current, options: choices, selected: quality.preferred })
    }

    /// The quality chip and its menu, None while there is no choice; over the video (`Some(scale)`) it is
    /// drawn in the overlay's ink at the overlay's scale.
    fn quality_chip(&self, focus: Option<FocusHandle>, over_video: Option<f32>, cx: &App) -> Option<AnyElement> {
        let QualityChoices { label: current, options: choices, selected } = self.quality_choices(cx)?;
        let playback = self.playback.clone();
        let ink: Hsla = rgb(OVERLAY_INK).into();
        let chip = Button::new(if over_video.is_some() { "np-quality-overlay" } else { "np-quality" })
            .when_some(focus, |chip, focus| chip.track_focus(&focus))
            .outline()
            .xsmall()
            .rounded(px(6.))
            .h_auto()
            .px(px(8.))
            .py(px(2.))
            .when(over_video.is_some(), |chip| on_video_menu(chip, cx).border_color(ink.opacity(0.6)).text_color(ink))
            .child(div().text_size(px(11. * over_video.unwrap_or(1.))).font_bold().child(current.clone()))
            .accessibility_label(format!("{}, {current}", t(Str::DownloadQuality)))
            .dropdown_menu_with_anchor(
                if over_video.is_some() { Anchor::BottomRight } else { Anchor::TopRight },
                move |menu, _, cx| {
                    let mut menu = accent_choice_menu(menu, cx);
                    for (quality, text) in &choices {
                        let (playback, pick) = (playback.clone(), quality.clone());
                        menu = menu.item(PopupMenuItem::new(text.clone()).checked(*quality == selected).on_click(
                            move |_, _, cx| playback.update(cx, |playback, cx| playback.set_quality(pick.clone(), cx)),
                        ));
                    }
                    menu
                },
            )
            .on_open_change(self.hold_while_open(MENU_QUALITY));
        Some(chip.into_any_element())
    }

    /// The bottom strip the video controls take while they show, at the overlay's scale.
    fn controls_strip(&self) -> f32 {
        let strip = if self.video_only() { FULLSCREEN_CONTROLS_STRIP } else { CONTROLS_STRIP };
        strip * overlay_scale(self.video_box.get())
    }

    /// Full screen without the queue has no top bar, so its actions come onto the controls' bottom row:
    /// details, speed, equalizer, SponsorBlock, download, sleep timer and share, opening what the top bar
    /// and ⋮ do.
    fn overlay_player_actions(&self, current: &QueueItem, scale: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (glyph, hit) = (ICON * scale, HIT * scale);
        let mut actions: Vec<AnyElement> = Vec::new();
        if let Some(video_id) = current.video_id().map(str::to_owned) {
            let details = on_video(
                sized_action_icon("np-details", MaterialIcon::InfoOutlined, t(Str::MenuDetailsComments), glyph, hit),
                cx,
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(NowPlayingEvent::Details(video_id.clone()))));
            actions.push(self.overlay_focus.button(OVERLAY_DETAILS, details, cx).into_any_element());
        }
        if !crate::ymix_live::live_locked(cx) {
            let speed = self.playback.read(cx).effects.speed;
            let speed_value = (speed != 1.).then(|| format!("{}×", (speed * 100.).round() / 100.));
            let label = match &speed_value {
                Some(value) => format!("{}, {value}", t(Str::MenuSpeedPitch)),
                None => t(Str::MenuSpeedPitch).to_owned(),
            };
            let speed = on_video(sized_action_icon("np-speed", MaterialIcon::SpeedOutlined, label, glyph, hit), cx)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::OpenSpeedPitch)));
            actions.push(self.overlay_focus.button(OVERLAY_SPEED, speed, cx).into_any_element());
            if let Some(value) = speed_value {
                actions.push(
                    div()
                        .text_size(px(10. * scale))
                        .font_bold()
                        .text_color(rgb(OVERLAY_INK))
                        .child(value)
                        .into_any_element(),
                );
            }
        }
        let equalizer = on_video(
            sized_action_icon("np-equalizer", MaterialIcon::EqualizerOutlined, t(Str::SoundEq), glyph, hit),
            cx,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::OpenEqualizer)));
        actions.push(self.overlay_focus.button(OVERLAY_EQUALIZER, equalizer, cx).into_any_element());
        if let Some(sponsor_block) =
            self.sponsor_block_button("np-sponsorblock-overlay", glyph, hit, rgb(OVERLAY_INK).into(), true, cx)
        {
            actions.push(self.overlay_focus.button(OVERLAY_SPONSOR_BLOCK, sponsor_block, cx).into_any_element());
        }
        if let Some(target) = download_target(current) {
            let download = self.download_button("np-download-overlay", target, glyph, hit, true, cx);
            actions.push(self.overlay_focus.button(OVERLAY_DOWNLOAD, download, cx).into_any_element());
        }
        let sleep = self.sleep_button("np-sleep-overlay", glyph, hit, true, cx);
        actions.push(self.overlay_focus.button(OVERLAY_SLEEP, sleep, cx).into_any_element());
        if let Some(link) = share_link(current) {
            let share =
                on_video(sized_action_icon("np-share", MaterialIcon::ShareOutlined, t(Str::CdShare), glyph, hit), cx)
                    .on_click(move |_, window, cx| copy_share_link(&link, window, cx));
            actions.push(self.overlay_focus.button(OVERLAY_SHARE, share, cx).into_any_element());
        }
        actions
    }

    /// The download action for `target`.
    fn download_button(
        &self,
        id: &'static str,
        target: DownloadTarget,
        glyph: f32,
        hit: f32,
        over_video: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        video_chrome(
            sized_action_icon(id, MaterialIcon::FileDownloadOutlined, t(Str::CdDownload), glyph, hit),
            over_video,
            cx,
        )
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(NowPlayingEvent::Download(target.clone()))))
    }

    /// SponsorBlock's toggle for the current video, None while SponsorBlock has nothing for it or a
    /// room plays: the mark in the accent while its segments are skipped, in `excluded_ink` while it
    /// is whitelisted.
    fn sponsor_block_button(
        &self,
        id: &'static str,
        glyph: f32,
        hit: f32,
        excluded_ink: Hsla,
        over_video: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        if crate::ymix_live::live_locked(cx) {
            return None;
        }
        let whitelisted = self.sponsor_block.read(cx).current.as_ref().map(|(_, whitelisted)| *whitelisted)?;
        let state = t(if whitelisted { Str::SponsorBlockExcluded } else { Str::SponsorBlockIncluded });
        let mark = Icon::empty().path(crate::assets::SPONSOR_BLOCK_ICON).text_color(if whitelisted {
            excluded_ink
        } else {
            cx.theme().primary
        });
        Some(
            video_chrome(sized_action_icon(id, mark, t(Str::SettingsSponsorBlock), glyph, hit), over_video, cx)
                .tooltip(state)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.sponsor_block.update(cx, |sponsor, cx| sponsor.set_whitelisted(!whitelisted, cx))
                })),
        )
    }

    /// The sleep timer's action, toggled and in the accent while a timer is armed, opening its dialog.
    fn sleep_button(&self, id: &'static str, glyph: f32, hit: f32, over_video: bool, cx: &mut Context<Self>) -> Button {
        let playback = self.playback.read(cx);
        let sleep_remaining = playback.sleep_remaining();
        let sleep_after_current = playback.sleep_after_current;
        let sleep_armed = sleep_remaining.is_some() || sleep_after_current;
        let sleep_tooltip = match sleep_remaining {
            Some(left) => tf(Str::SleepPausingIn, &[&clock(left.as_millis() as i64)]),
            None if sleep_after_current => t(Str::SleepPausingAfterTrack).to_owned(),
            None => t(Str::CdSleepTimer).to_owned(),
        };
        let accent = cx.theme().primary;
        video_chrome(sized_action_icon(id, MaterialIcon::SleepTimer, t(Str::CdSleepTimer), glyph, hit), over_video, cx)
            .toggled(sleep_armed)
            .when(sleep_armed, |button| button.text_color(accent))
            .tooltip(sleep_tooltip)
            .on_click(cx.listener(|view, _, window, cx| {
                crate::sleep_timer::SleepTimerDialog::open(view.playback.clone(), window, cx)
            }))
    }

    fn update_chapters(&mut self, video_id: Option<&str>, cx: &mut Context<Self>) {
        if self.chapter_video.as_deref() == video_id {
            return;
        }
        self.chapter_video = video_id.map(str::to_owned);
        self.description = None;
        self.chapters.clear();
        self.chapters_open = false;
        self.hover_seek = None;
        if self.watch_page {
            return;
        }
        let Some(video_id) = self.chapter_video.clone() else { return };
        let graph = cx.global::<AppGraph>();
        let (engine, log) = (graph.engine(), graph.log.fork("watch-chapters"));
        let request_id = video_id.clone();
        let request = crate::graph::on_core(cx, async move { engine.video_details(&request_id, &log).await });
        cx.spawn(async move |view, cx| {
            let result = request.await;
            view.update(cx, |view, cx| {
                if view.chapter_video.as_deref() != Some(video_id.as_str()) {
                    return;
                }
                match result {
                    Some(Ok(details)) => {
                        view.chapters = details.description.as_deref().map(parse_chapters).unwrap_or_default();
                        view.description = details.description;
                        cx.notify();
                    }
                    Some(Err(error)) => cx.global::<AppGraph>().log.warn("Watch chapters unavailable", Some(&error)),
                    None => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn watch_command(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let playback = self.playback.read(cx);
        let position = playback.position_ms.max(0);
        let seekable = playback.seekable && !playback.live && !crate::ymix_live::live_locked(cx);
        match key {
            "h" => cx.emit(NowPlayingEvent::Home),
            "n" => self.show_stats = !self.show_stats,
            "q" if !self.fullscreen => {
                if f32::from(window.viewport_size().width) < 860. {
                    self.compact_queue = !self.compact_queue;
                    if self.compact_queue {
                        self.watch_scroll.set_offset(point(px(0.), px(0.)));
                    }
                } else {
                    self.queue_shown = self.theatre || !self.queue_shown;
                }
                self.theatre = false;
            }
            "s" if !playback.live => {
                let mut effects = playback.effects;
                effects.speed =
                    [1., 1.25, 1.5, 1.75, 2.].into_iter().find(|speed| *speed > effects.speed + 0.001).unwrap_or(1.);
                self.playback.update(cx, |player, cx| player.set_effects(effects, cx));
            }
            "b" if seekable => {
                if let Some(index) = self.marks.iter().position(|mark| (*mark - position).abs() < 1000) {
                    self.marks.remove(index);
                } else {
                    self.marks.push(position);
                    self.marks.sort_unstable();
                }
            }
            "g" if seekable => {
                if let Some(mark) = self
                    .marks
                    .iter()
                    .copied()
                    .find(|mark| *mark > position + 500)
                    .or_else(|| self.marks.first().copied())
                {
                    self.playback.update(cx, |player, cx| player.seek(mark, cx));
                }
            }
            "[" | "]" if seekable && !self.chapters.is_empty() => {
                let times = self.chapters.iter().map(|(time, _)| *time);
                let target = if key == "[" {
                    Some(times.rev().find(|time| *time < position - 2000).unwrap_or(0))
                } else {
                    times.into_iter().find(|time| *time > position + 250)
                };
                if let Some(time) = target {
                    self.playback.update(cx, |player, cx| player.seek(time, cx));
                }
            }
            "y" if seekable => {
                if let Some(id) = playback.current().and_then(|item| item.video_id()) {
                    copy_share_link(&format!("https://youtu.be/{id}?t={}", position / 1000), window, cx);
                }
            }
            "p" if cfg!(target_os = "windows") && !self.fullscreen => cx.emit(NowPlayingEvent::FloatVideo),
            "v" => cx.emit(NowPlayingEvent::OpenSpeedPitch),
            "e" => cx.emit(NowPlayingEvent::OpenEqualizer),
            "z" => crate::sleep_timer::SleepTimerDialog::open(self.playback.clone(), window, cx),
            _ => return false,
        }
        self.show_controls(cx);
        cx.notify();
        true
    }

    fn watch_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.playback.read(cx);
        let seekable = player.seekable && !player.live && !crate::ymix_live::live_locked(cx);
        let mut commands = vec![("v", "Speed and pitch"), ("e", "Equalizer"), ("z", "Sleep timer")];
        commands.push(("n", "Playback stats"));
        if !player.live {
            commands.insert(0, ("s", "Cycle playback speed"));
        }
        if seekable {
            commands.push(("y", "Copy link at current time"));
            commands.push(("b", "Toggle time marker"));
            if !self.marks.is_empty() {
                commands.push(("g", "Jump to next marker"));
            }
            if !self.chapters.is_empty() {
                commands.push(("[", "Previous chapter"));
                commands.push(("]", "Next chapter"));
            }
        }
        let view = cx.entity().downgrade();
        let marks = self.marks.clone();
        Button::new("watch-tools").small().rounded_full().label("Tools").dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |mut menu, _, _| {
                for &(key, title) in &commands {
                    let target = view.clone();
                    menu = menu.item(PopupMenuItem::new(format!("{}    {}", title, key.to_uppercase())).on_click(
                        move |_, window, cx| {
                            target.update(cx, |player, cx| player.watch_command(key, window, cx)).ok();
                        },
                    ));
                }
                if !marks.is_empty() {
                    menu = menu.separator();
                }
                for &mark in &marks {
                    let target = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("Marker   {}", crate::mini_player::clock(mark))).on_click(
                            move |_, _, cx| {
                                target
                                    .update(cx, |view, cx| view.playback.update(cx, |player, cx| player.seek(mark, cx)))
                                    .ok();
                            },
                        ),
                    );
                }
                menu
            },
        )
    }

    fn fetch_lyrics(&mut self, item: QueueItem, online: bool, cx: &mut Context<Self>) {
        let source = item.source.clone();
        self.lyric_source = Some(source.clone());
        self.verse_start.set(None);
        self.lyrics = Lyrics::Loading;
        self.lyric_shift = 0;
        self.lyric_request += 1;
        let request = self.lyric_request;
        let load = crate::graph::on_core(cx, async move {
            if !online {
                let local = crate::timed_lyrics::sidecar(item.clone()).await;
                if matches!(local, Lyrics::Timed(_)) || item.live {
                    return local;
                }
            }
            crate::timed_lyrics::online(item).await
        });
        cx.spawn(async move |weak, cx| {
            let result = load.await.unwrap_or(Lyrics::Failed);
            weak.update(cx, |view, cx| {
                if request == view.lyric_request && view.lyric_source.as_ref() == Some(&source) {
                    view.lyrics = result;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_karaoke(&mut self, cx: &mut Context<Self>) {
        self.karaoke = !self.karaoke;
        crate::shell::persist_setting(cx, "music.karaoke", self.karaoke.to_string());
        cx.notify();
    }

    fn lyric_panel(
        &self,
        item: &QueueItem,
        height: f32,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let player = self.playback.read(cx);
        let position = self.scrub_ms.unwrap_or(player.position_ms);
        let mut column = v_flex().flex_1().min_h_0().justify_center().px_4().gap_2().text_color(white());
        match &self.lyrics {
            Lyrics::Loading => column = column.child("Looking for lyrics…"),
            Lyrics::Timed(lines) => {
                let now = position + self.lyric_shift;
                let cursor = lines.partition_point(|line| line.at <= now);
                let focus = cursor.saturating_sub(1);
                let reduced = crate::reorder::reduce_motion(cx);
                let font =
                    (width * 0.055).clamp(22., if self.lyric_focus { 46. } else { 36. }).min((height * 0.072).max(21.));
                let anchor = (height * 0.42).max(45.);
                let measure = |line: &crate::timed_lyrics::Cue| {
                    let units: f32 = line.text.chars().map(|ch| if ch.is_ascii() { 0.55 } else { 0.93 }).sum();
                    let rows = (units * font / (width - 76.).max(120.)).ceil().clamp(1., 6.);
                    (font * 1.27 * rows + font * 0.82, rows)
                };
                let start = focus.saturating_sub(9);
                let mut y = anchor
                    - measure(&lines[focus]).0 / 2.
                    - lines[start..focus].iter().map(|line| measure(line).0).sum::<f32>();
                let travel =
                    if focus > 0 { (measure(&lines[focus - 1]).0 + measure(&lines[focus]).0) * 0.5 } else { 0. };
                let last = self.verse_start.get();
                if last.is_none_or(|(old, _, _)| old != cursor) {
                    let advance =
                        cursor > 1 && last.is_some_and(|(old, _, _)| old + 1 == cursor) && self.scrub_ms.is_none();
                    self.verse_start.set(Some((cursor, Instant::now(), advance)));
                }
                let lift = match self.verse_start.get() {
                    Some((_, start, true)) if !reduced && player.is_playing() && self.scrub_ms.is_none() => {
                        let t = (start.elapsed().as_secs_f32() / 0.48).min(1.);
                        if t < 1. {
                            window.request_animation_frame();
                        }
                        (1. - t).powi(3)
                    }
                    _ => 0.,
                };
                y += travel * lift;
                let mut verse = div().flex_1().min_h_0().w_full().relative().overflow_hidden();
                for (index, line) in lines.iter().enumerate().skip(start).take(21) {
                    let (size, rows) = measure(line);
                    let offset = y;
                    y += size;
                    if y + travel < 0. || offset > height + 70. {
                        continue;
                    }
                    let active = cursor == index + 1;
                    let target = (line.at - self.lyric_shift).max(0);
                    let label = if line.text.is_empty() { "•  •  •".to_string() } else { line.text.clone() };
                    let mut marks = Vec::new();
                    if active && self.karaoke {
                        let end_at = lines.get(index + 1).map_or_else(
                            || if player.duration_ms > line.at { player.duration_ms } else { line.at + 4000 },
                            |cue| cue.at,
                        );
                        let end = line.lit_end(now, end_at);
                        if end > 0 {
                            marks.push((0..end, HighlightStyle { color: Some(white()), ..Default::default() }));
                        }
                    }
                    let d = index.abs_diff(focus);
                    let alpha = if active {
                        if !self.karaoke || line.text.is_empty() { 1. } else { 0.42 }
                    } else {
                        match d {
                            0 | 1 => 0.56,
                            2 => 0.36,
                            3 => 0.23,
                            _ => 0.14,
                        }
                    };
                    let alpha = if !active && index + 2 == cursor {
                        alpha + (1. - alpha) * lift
                    } else if active && !self.karaoke {
                        1. - 0.44 * lift
                    } else {
                        alpha
                    };
                    let edge = ((height - offset - size * 0.6) / 40.)
                        .clamp(0., 1.)
                        .min(((offset + size * 0.6) / 40.).clamp(0., 1.));
                    let row = div()
                        .id(("lyric", index))
                        .opacity(if active { 1. } else { edge })
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .cursor_pointer()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(offset))
                        .h(px(size))
                        .flex()
                        .items_center()
                        .px_3()
                        .text_size(px(font))
                        .line_height(px(font * 1.24))
                        .font_bold()
                        .text_color(white().opacity(alpha))
                        .hover(|r| r.text_color(white()))
                        .child(
                            div()
                                .w_full()
                                .line_clamp(rows as usize)
                                .child(StyledText::new(label).with_highlights(marks)),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.playback.update(cx, |player, cx| player.seek(target, cx))
                        }));
                    verse = verse.child(row);
                }
                let moving = verse;
                column = column.child(moving).child(
                    h_flex()
                        .justify_center()
                        .gap_2()
                        .child(
                            Button::new("verse-format")
                                .small()
                                .rounded_full()
                                .ghost()
                                .bg(rgba(0xffffff13))
                                .label(if !self.karaoke {
                                    "Line"
                                } else if lines[focus].words.is_empty() {
                                    "Karaoke ≈"
                                } else {
                                    "Karaoke"
                                })
                                .tooltip(if self.karaoke {
                                    "Switch to full lines · W. ≈ means estimated word timing."
                                } else {
                                    "Light up each word · W"
                                })
                                .on_click(cx.listener(|v, _, _, cx| v.toggle_karaoke(cx))),
                        )
                        .child(
                            Button::new("verse-focus")
                                .ghost()
                                .rounded_full()
                                .small()
                                .label(if self.lyric_focus { "Exit focus" } else { "Focus" })
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.lyric_focus = !view.lyric_focus;
                                    view.music_tab = 1;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("verse-sync")
                                .ghost()
                                .rounded_full()
                                .small()
                                .label(if self.timing_open { "Done" } else { "Timing" })
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.timing_open = !view.timing_open;
                                    cx.notify();
                                })),
                        ),
                );
                if self.timing_open {
                    column = column.child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .justify_center()
                            .child(Button::new("slower-words").small().rounded_full().label("− 0.25s").on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.lyric_shift = (view.lyric_shift - 250).max(-15000);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("reset-words")
                                    .small()
                                    .ghost()
                                    .label(format!("{:+.2}s", self.lyric_shift as f32 / 1000.))
                                    .tooltip("Reset sync")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.lyric_shift = 0;
                                        cx.notify();
                                    })),
                            )
                            .child(Button::new("faster-words").small().rounded_full().label("+ 0.25s").on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.lyric_shift = (view.lyric_shift + 250).min(15000);
                                    cx.notify();
                                }),
                            )),
                    );
                }
            }
            Lyrics::Plain(text) => {
                column = column.child(div().text_xs().child("Plain lyrics · Timing unavailable")).child(
                    div()
                        .id("plain-lyrics")
                        .flex_1()
                        .overflow_y_scroll()
                        .text_size(px(26.))
                        .line_height(px(40.))
                        .font_bold()
                        .child(text.clone()),
                )
            }
            state => {
                let message = match state {
                    Lyrics::Missing => "No matching lyrics found",
                    Lyrics::Failed => "Lyrics service unavailable",
                    _ => "Find lyrics for this track",
                };
                let (title, artist) = crate::timed_lyrics::query(item);
                let track = item.clone();
                column = column
                    .child(Icon::new(MaterialIcon::LyricsOutlined).with_size(px(38.)).text_color(rgb(0xff5873)))
                    .child(div().font_bold().text_xl().child(message))
                    .child(div().text_sm().text_color(rgb(0xcfc3cc)).child(format!("{title}   ·   {artist}")))
                    .when(!artist.is_empty(), |panel| {
                        panel.child(
                            h_flex().child(
                                Button::new("fetch-words")
                                    .rounded_full()
                                    .label("Retry LRCLIB")
                                    .tooltip("Send this title and artist to LRCLIB")
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.fetch_lyrics(track.clone(), true, cx);
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .when(matches!(item.source, crate::playback::Source::Local(_)), |panel| {
                        panel
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0xc5bbc1))
                                    .child("Offline lyrics • Place a matching .lrc beside your song, then reload."),
                            )
                            .child(h_flex().child(
                                Button::new("reload-lrc").small().ghost().label("Reload local lyrics").on_click(
                                    cx.listener(|view, _, _, cx| {
                                        view.lyric_source = None;
                                        cx.notify();
                                    }),
                                ),
                            ))
                    });
            }
        }
        column.into_any_element()
    }

    fn listening_room(
        &mut self,
        item: &QueueItem,
        top: AnyElement,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.lyric_source.as_ref() != Some(&item.source) {
            self.fetch_lyrics(item.clone(), false, cx);
        }
        let split = width >= 770.
            && height >= 500.
            && !(self.lyric_focus && self.music_tab == 1 && matches!(self.lyrics, Lyrics::Timed(_)));
        let expanded = split || self.music_tab == 0;
        let controls_height = if split { 205. } else { 165. };
        let side = if split { (width * 0.49).clamp(350., 780.) } else { width };
        let space =
            (height - controls_height - 100.).min(width - side * if split { 1. } else { 0. } - 70.).clamp(80., 460.);
        let player = self.playback.read(cx);
        let (duration, position) = (player.duration_ms, self.scrub_ms.unwrap_or(player.position_ms));
        let (shuffle, repeat) = (player.nav.shuffle, player.nav.loop_mode);
        let (playing, waiting, volume) = (player.is_playing(), player.is_buffering_or_loading(), player.volume);
        let volume_label = format!("Volume {}%", (volume * 100.).round() as i32);
        let queue_len = player.queue.len();
        let video = item.video_id().is_some();
        let seek = Slider::new(&self.seek)
            .h(px(22.))
            .bg(rgb(0xff2049))
            .text_color(rgb(0xff2049))
            .disabled(!player.seekable || duration <= 0)
            .accessibility_label(t(Str::A11yPlaybackPosition));
        let sound = Slider::new(&self.volume).bg(white()).text_color(white()).accessibility_label(volume_label.clone());
        let cover = div()
            .size(px(space))
            .rounded(px(24.))
            .overflow_hidden()
            .bg(linear_gradient(130., linear_color_stop(rgb(0xea123e), 0.), linear_color_stop(rgb(0x200a18), 1.)))
            .flex()
            .justify_center()
            .items_center()
            .map(|frame| {
                if let Some(url) = item.thumb(720).or_else(|| item.display_thumbnail_url()) {
                    frame.child(
                        async_image_of(Some(art_request_sources(&url)))
                            .size_full()
                            .rounded(px(24.))
                            .object_fit(ObjectFit::Cover),
                    )
                } else {
                    frame.child(Icon::new(MaterialIcon::MusicNote).with_size(px(space * 0.37)).text_color(white()))
                }
            });
        let tabs = h_flex().items_center().justify_center().gap_2().py_2().children(
            [(0, "Cover".to_owned()), (1, "Lyrics".to_owned()), (2, format!("Queue  {queue_len}"))]
                .into_iter()
                .filter(|(index, _)| !split || *index != 0)
                .map(|(index, title)| {
                    let selected = self.music_tab == index || (split && self.music_tab == 0 && index == 1);
                    let button = Button::new(("music-panel", index))
                        .ghost()
                        .rounded_full()
                        .child(
                            div()
                                .px_3()
                                .font_semibold()
                                .text_color(if selected { white() } else { white().opacity(0.6) })
                                .child(title),
                        )
                        .when(selected, |b| b.bg(rgba(0xffffff20)));
                    button.on_click(cx.listener(move |view, _, _, cx| {
                        view.music_tab = index;
                        if index == 1 && matches!(view.lyrics, Lyrics::Failed | Lyrics::Missing | Lyrics::Idle) {
                            view.lyric_source = None;
                        }
                        cx.notify();
                    }))
                }),
        );
        let transport = h_flex()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                sized_action_icon("music-shuffle", MaterialIcon::Shuffle, "Shuffle", 21., 34.)
                    .toggled(shuffle)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.playback.update(cx, |player, cx| player.set_shuffle(!shuffle, cx))
                    })),
            )
            .child(
                sized_action_icon("music-previous", MaterialIcon::SkipPrevious, "Previous", 28., 38.)
                    .on_click(cx.listener(|view, _, _, cx| view.playback.update(cx, |player, cx| player.previous(cx)))),
            )
            .child(self.render_play_button(playing, waiting, 0.94, cx))
            .child(
                sized_action_icon("music-next-track", MaterialIcon::SkipNext, "Next", 28., 38.)
                    .on_click(cx.listener(|view, _, _, cx| view.playback.update(cx, |player, cx| player.next(cx)))),
            )
            .child(
                sized_action_icon(
                    "music-repeat",
                    if repeat == LoopMode::One { MaterialIcon::RepeatOne } else { MaterialIcon::Repeat },
                    match repeat {
                        LoopMode::None => "Repeat off",
                        LoopMode::One => "Repeat track",
                        LoopMode::All => "Repeat queue",
                    },
                    21.,
                    34.,
                )
                .toggled(repeat != LoopMode::None)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.playback.update(cx, |player, cx| player.set_loop_mode(repeat.cycled(), cx))
                })),
            );
        let footer = v_flex()
            .w_full()
            .px_5()
            .pb_3()
            .gap_1()
            .child(div().text_lg().font_bold().truncate().child(item.title.clone()))
            .child(div().text_sm().truncate().text_color(rgb(0xd7bac7)).child(item.artist.clone().unwrap_or_default()))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(crate::mini_player::clock(position))
                    .child(div().flex_1().child(seek))
                    .child(crate::mini_player::clock(duration)),
            )
            .child(transport)
            .when(height >= 545., |panel| {
                panel.child(
                    h_flex()
                        .justify_center()
                        .items_center()
                        .gap_2()
                        .child(
                            sized_action_icon(
                                "music-sound",
                                if volume > 0. { MaterialIcon::VolumeUp } else { MaterialIcon::VolumeOff },
                                volume_label,
                                19.,
                                32.,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.playback.update(cx, |player, cx| player.toggle_mute(cx))
                            })),
                        )
                        .child(div().w(px(105.)).child(sound))
                        .child(
                            sized_action_icon("music-eq", MaterialIcon::Tune, "Equalizer", 19., 32.)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::OpenEqualizer))),
                        )
                        .when(video, |row| {
                            row.child(Button::new("music-video").small().rounded_full().label("Video").on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.playback.update(cx, |player, cx| player.set_video(true, cx))
                                }),
                            ))
                        }),
                )
            });
        let content = if self.music_tab == 2 {
            self.cached_part(PanePart::Queue { large: false }, window, cx)
        } else {
            self.lyric_panel(
                item,
                (if split { height - 175. } else { height - 340. }) - if self.timing_open { 36. } else { 0. },
                if split { side } else { width.min(1000.) },
                window,
                cx,
            )
        };
        let art = v_flex().flex_1().min_h_0().items_center().justify_center().child(cover);
        let body = if split {
            h_flex()
                .flex_1()
                .min_h_0()
                .px_5()
                .pb_4()
                .gap_4()
                .child(v_flex().flex_1().min_w_0().h_full().child(art).child(footer))
                .child(
                    v_flex()
                        .w(px(side))
                        .h_full()
                        .rounded(px(24.))
                        .py_3()
                        .when(self.music_tab == 2, |panel| panel.bg(rgba(0x100c13cb)))
                        .child(tabs)
                        .child(content),
                )
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(tabs)
                .child(if expanded {
                    art.into_any_element()
                } else {
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .justify_center()
                        .child(v_flex().w_full().max_w(px(1000.)).h_full().child(content))
                        .into_any_element()
                })
                .child(footer)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .text_color(white())
            .bg(linear_gradient(132., linear_color_stop(rgb(0x831530), 0.), linear_color_stop(rgb(0x100b18), 0.88)))
            .child(top)
            .child(body)
            .into_any_element()
    }

    pub fn in_shorts(&self, cx: &App) -> bool {
        let p = self.playback.read(cx);
        p.video
            && !self.short_ids.is_empty()
            && p.queue.len() == self.short_ids.len()
            && self.short_ids.get(p.index).map(String::as_str) == p.current().and_then(|i| i.video_id())
    }

    pub fn step_short(&mut self, next: bool, cx: &mut Context<Self>) {
        self.playback.update(cx, |p, cx| {
            let len = p.queue.len();
            if len > 1 {
                p.jump_to((p.index + if next { 1 } else { len - 1 }) % len, cx);
            }
        });
        cx.notify();
    }

    fn short_view(
        &mut self,
        current: &QueueItem,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.playback.read(cx);
        let (playing, muted) = (p.is_playing(), p.volume == 0.);
        let count = format!("{} / {}", p.index + 1, p.queue.len());
        let clock = if p.duration_ms > 0 {
            format!("{} / {}", crate::mini_player::clock(p.position_ms), crate::mini_player::clock(p.duration_ms))
        } else {
            crate::mini_player::clock(p.position_ms)
        };
        let compact = height < 690.;
        let rail_w = if width < 550. { 62. } else { 86. };
        let w = ((height - if compact { 182. } else { 220. }) * 9. / 16.).min(width - rail_w - 14.).max(110.);
        let h = w * 16. / 9.;
        let seek = Slider::new(&self.seek)
            .h(px(14.))
            .bg(rgb(0xff2447))
            .text_color(rgb(0xff2447))
            .disabled(!p.seekable)
            .accessibility_label(t(Str::A11yPlaybackPosition));
        let video = self.render_video(current, true, window, cx);
        let id = current.video_id().unwrap_or_default().to_owned();
        let hit = if compact { 36. } else { 46. };
        let icon = |key, label, glyph| {
            sized_action_icon(key, glyph, label, if compact { 19. } else { 22. }, hit).bg(rgba(0xffffff13))
        };
        let rail = v_flex()
            .items_center()
            .justify_center()
            .gap_2()
            .h_full()
            .child(
                icon("short-prev", "Previous Short · ↑", MaterialIcon::KeyboardArrowUp)
                    .on_click(cx.listener(|v, _, _, cx| v.step_short(false, cx))),
            )
            .child(
                icon("short-next", "Next Short · ↓", MaterialIcon::KeyboardArrowDown)
                    .on_click(cx.listener(|v, _, _, cx| v.step_short(true, cx))),
            )
            .child(div().w(px(24.)).my_2().h(px(1.)).bg(rgba(0xffffff29)))
            .child(
                icon("short-sound", "Mute · M", if muted { MaterialIcon::VolumeOff } else { MaterialIcon::VolumeUp })
                    .on_click(cx.listener(|v, _, _, cx| v.playback.update(cx, |p, cx| p.toggle_mute(cx)))),
            )
            .child(icon("short-link", "Copy Shorts link", MaterialIcon::ShareOutlined).on_click(cx.listener(
                move |_, _, window, cx| copy_share_link(&format!("https://youtube.com/shorts/{id}"), window, cx),
            )))
            .child(icon("short-watch", "Open Watch and comments", MaterialIcon::OndemandVideoOutlined).on_click(
                cx.listener(|v, _, _, cx| {
                    v.short_ids.clear();
                    cx.notify();
                }),
            ))
            .when(!compact, |bar| bar.child(div().text_xs().text_color(rgb(0xc8bfc5)).child("Watch")));
        let bg = rgb(0x09090d);
        let by = current.artist.clone().filter(|by| !by.trim().is_empty()).unwrap_or_else(|| "YouTube Shorts".into());
        let title = current.title.clone();
        let cap = h_flex()
            .w(px(w + rail_w))
            .items_center()
            .gap_2()
            .child(
                sized_action_icon("short-home", MaterialIcon::ArrowBack, "Return home", 20., 34.)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Home))),
            )
            .child(div().font_bold().text_lg().child("Shorts"))
            .child(div().flex_1())
            .child(div().text_sm().text_color(rgb(0xd3c8cf)).child(count))
            .child(div().w(px(rail_w - 10.)));
        let footer = v_flex()
            .w(px(w))
            .gap_1()
            .child(seek)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        sized_action_icon(
                            "short-play",
                            if playing { MaterialIcon::Pause } else { MaterialIcon::PlayArrow },
                            "Play or pause",
                            18.,
                            32.,
                        )
                        .bg(rgb(0xff224a))
                        .on_click(cx.listener(|v, _, _, cx| v.playback.update(cx, |p, cx| p.toggle(cx)))),
                    )
                    .child(div().flex_1().min_w_0().text_sm().font_semibold().truncate().child(by))
                    .child(div().text_xs().text_color(rgb(0xdbcfd6)).child(clock)),
            )
            .child(
                div()
                    .w_full()
                    .font_medium()
                    .line_clamp(if compact { 1 } else { 2 })
                    .text_size(px(if compact { 13. } else { 15. }))
                    .line_height(px(19.))
                    .child(title),
            );
        let index = self.playback.read(cx).index;
        if self.clip_start.is_none_or(|(old, _)| old != index) {
            self.clip_start = Some((index, Instant::now()));
        }
        let fade = if crate::reorder::reduce_motion(cx) {
            0.
        } else {
            self.clip_start.map_or(0., |(_, start)| (1. - start.elapsed().as_secs_f32() / 0.32).max(0.))
        };
        if fade > 0. {
            window.request_animation_frame();
        }
        let footer = footer.relative().top(px(12. * fade.powi(3))).opacity(1. - 0.55 * fade);
        // Keep the native portrait surface clear of opaque GPUI backgrounds.
        v_flex()
            .size_full()
            .text_color(white())
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .h(px(if compact { 40. } else { 50. }))
                    .bg(bg)
                    .flex_shrink_0()
                    .child(cap),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(h))
                    .flex_shrink_0()
                    .child(div().flex_1().h_full().bg(bg))
                    .child(div().w(px(w)).h_full().overflow_hidden().child(video))
                    .child(h_flex().w(px(rail_w)).h_full().bg(bg).justify_center().child(rail))
                    .child(div().flex_1().h_full().bg(bg)),
            )
            .child(v_flex().w_full().flex_1().bg(bg).items_center().pr(px(rail_w)).child(footer))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, window, cx| {
                let y = f32::from(e.delta.pixel_delta(window.line_height()).y);
                if y.abs() > 3. && v.short_scroll.is_none_or(|last| last.elapsed() > Duration::from_millis(400)) {
                    v.short_scroll = Some(Instant::now());
                    v.step_short(y < 0., cx);
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    fn watch_layout(
        &mut self,
        current: &QueueItem,
        top_bar: AnyElement,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let wide = width >= 860.;
        if wide {
            self.compact_queue = false;
        }
        let rail = wide && !self.theatre && self.queue_shown;
        let pane = (width * 0.315).clamp(316., 470.);
        let gutter = if self.theatre {
            0.
        } else if wide {
            16.
        } else {
            8.
        };
        let stage_width = width - if rail { pane } else { 0. } - 2. * gutter;
        self.stage_height = (stage_width * 9. / 16.).min((height - if self.theatre { 66. } else { 170. }).max(190.));
        if self.compact_queue {
            self.stage_height = self.stage_height.min((height - 265.).max(145.));
        }
        let video = self.render_video(current, true, window, cx);
        let menu = sized_action_icon("watch-menu", MaterialIcon::Menu, t(Str::CdMenu), ICON, HIT)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Menu)));
        let home = Button::new("watch-home")
            .ghost()
            .rounded_full()
            .tooltip("YMusic Home")
            .accessibility_label("YMusic Home")
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        h_flex()
                            .w(px(32.))
                            .h(px(23.))
                            .rounded(px(7.))
                            .bg(rgb(0xfa173d))
                            .items_center()
                            .justify_center()
                            .child(Icon::new(MaterialIcon::PlayArrow).with_size(px(19.)).text_color(white())),
                    )
                    .when(width >= 690., |mark| mark.child(div().text_lg().font_bold().child("YMusic"))),
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Home)));
        let search = Button::new("watch-search")
            .rounded_full()
            .w(px((width - 610.).clamp(48., 600.)))
            .icon(MaterialIcon::Search)
            .when(width >= 780., |button| button.label(t(Str::SearchYoutube)))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Search)));
        let header = h_flex()
            .flex_shrink_0()
            .w_full()
            .h(px(56.))
            .px_2()
            .items_center()
            .bg(linear_gradient(110., linear_color_stop(rgb(0x360b16), 0.), linear_color_stop(rgb(0x0c0c10), 0.58)))
            .text_color(white())
            .child(menu)
            .child(home)
            .when(width >= 470., |bar| {
                bar.child(
                    sized_action_icon("watch-rail", MaterialIcon::QueueMusicOutlined, "Toggle queue (Q)", 19., 34.)
                        .toggled(rail || self.compact_queue)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.watch_command("q", window, cx);
                        })),
                )
            })
            .when(width >= 500., |bar| bar.child(div().flex_1()).child(self.bar_focus.button(STOP_SEARCH, search, cx)))
            .child(div().flex_1())
            .when(width >= 1020. && self.watch_scroll.offset().y < px(-60.), |bar| {
                bar.child(Button::new("back-video").small().rounded_full().label("Back to video").on_click(
                    cx.listener(|view, _, window, cx| {
                        view.watch_scroll.set_offset(point(px(0.), px(0.)));
                        view.take_focus(window, cx);
                    }),
                ))
            })
            .when(width >= 560., |bar| bar.child(self.watch_tools(cx)))
            .child(div().w(px(260f32.min((width - 140.).max(170.)))).child(top_bar));
        let stage = h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(self.stage_height))
            .child(div().w(px(gutter)).h_full().bg(theme.background))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .rounded(px(if self.theatre { 0. } else { 12. }))
                    .child(video),
            )
            .child(div().w(px(gutter)).h_full().bg(theme.background));
        if self.compact_queue {
            let queue = self.cached_part(PanePart::Queue { large: width >= 500. }, window, cx);
            return v_flex()
                .size_full()
                .child(header)
                .child(stage)
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(theme.background)
                        .child(
                            h_flex().px_3().pt_2().child(
                                Button::new("watch-close-queue")
                                    .small()
                                    .rounded_full()
                                    .label("Description and comments")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.compact_queue = false;
                                        cx.notify();
                                    })),
                            ),
                        )
                        .child(queue),
                )
                .into_any_element();
        }
        let info = self.watch_info(current, cx);
        let article = v_flex()
            .w_full()
            .flex_shrink_0()
            .bg(theme.background)
            .child(info)
            .when_some(self.discussion.as_ref(), |column, panel| column.child(panel.view.clone()));
        let main = v_flex()
            .id("watch-page")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.watch_scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(stage)
            .child(article)
            .child(div().w_full().flex_grow(1.).bg(theme.background));
        let body = h_flex().flex_1().min_h_0().w_full().child(main).when(rail, |row| {
            let queue = self.cached_part(PanePart::Queue { large: pane >= 370. }, window, cx);
            row.child(v_flex().w(px(pane)).flex_shrink_0().h_full().bg(theme.background).child(queue))
        });
        v_flex().size_full().child(header).child(body).into_any_element()
    }

    fn watch_info(&self, current: &QueueItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let artist = (!self.watch_page).then(|| self.artist_line(STOP_CHANNEL, current, cx)).flatten();
        let info = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(heading("watch-title", 1, current.title.clone()).text_lg().font_bold().line_clamp(2))
            .when_some(artist, |column, artist| column.child(artist.text_sm().text_color(theme.muted_foreground)));
        let mut row = h_flex().px_4().py_3().gap_2().items_center().flex_wrap().child(info.min_w(px(210.)));
        let player = self.playback.read(cx);
        if player.seekable && !player.live && player.duration_ms > 0 && !crate::ymix_live::live_locked(cx) {
            let label = match player.repeat_range {
                None => "A–B".to_owned(),
                Some((start, None)) => format!("A {} · B?", crate::mini_player::clock(start)),
                Some((start, Some(end))) => {
                    format!("{}–{} ×", crate::mini_player::clock(start), crate::mini_player::clock(end))
                }
            };
            row = row.child(self.bar_focus.button(
                STOP_RANGE,
                Button::new("watch-loop").small().label(label).tooltip("A–B · R").on_click(
                    cx.listener(|view, _, _, cx| view.playback.update(cx, |player, cx| player.mark_range(cx))),
                ),
                cx,
            ));
        }
        if let Some(id) = current.video_id() {
            if !self.watch_page {
                let id = id.to_owned();
                let details = self.bar_focus.button(
                    STOP_DETAILS,
                    sized_action_icon("watch-info", MaterialIcon::InfoOutlined, t(Str::MenuDetailsComments), ICON, HIT)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(NowPlayingEvent::Details(id.clone())))),
                    cx,
                );
                row = row.child(details);
                if let Some(link) = share_link(current) {
                    row = row.child(
                        self.bar_focus.button(
                            STOP_SHARE,
                            sized_action_icon("watch-copy", MaterialIcon::ShareOutlined, t(Str::CdShare), ICON, HIT)
                                .on_click(move |_, window, cx| copy_share_link(&link, window, cx)),
                            cx,
                        ),
                    );
                }
            }
            row = row.child(
                self.bar_focus.button(
                    STOP_AUDIO,
                    sized_action_icon(
                        "watch-mode",
                        MaterialIcon::OndemandVideoOutlined,
                        t(Str::A11yKindVideo),
                        ICON,
                        HIT,
                    )
                    .toggled(self.playback.read(cx).video)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.playback.update(cx, |player, cx| player.set_video(!player.video, cx));
                    })),
                    cx,
                ),
            );
        }
        if cfg!(target_os = "windows") && self.playback.read(cx).video {
            row = row.child(
                Button::new("watch-floating")
                    .small()
                    .label("PiP")
                    .tooltip("Picture-in-picture")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::FloatVideo))),
            );
        }
        if !self.chapters.is_empty() {
            row = row.child(Button::new("watch-chapters").small().label("Chapters").on_click(cx.listener(
                |view, _, _, cx| {
                    view.chapters_open = !view.chapters_open;
                    cx.notify();
                },
            )));
        }
        v_flex()
            .child(row)
            .when(!self.chapters_open && !self.watch_page, |panel| {
                panel.when_some(
                    self.description.as_deref().and_then(|description| {
                        description
                            .lines()
                            .find(|line| !line.trim().is_empty() && line.trim() != current.title.as_str())
                    }),
                    |panel, line| {
                        panel.child(
                            div()
                                .mx_4()
                                .mb_3()
                                .p_2()
                                .rounded_md()
                                .bg(theme.secondary)
                                .text_sm()
                                .truncate()
                                .child(line.to_owned()),
                        )
                    },
                )
            })
            .when(self.chapters_open, |panel| {
                panel.child(
                    v_flex().id("watch-chapter-list").max_h(px(126.)).overflow_y_scroll().px_4().pb_2().children(
                        self.chapters.iter().enumerate().map(|(index, (time, title))| {
                            let time = *time;
                            Button::new(("chapter", index))
                                .ghost()
                                .label(format!("{}  {}", crate::mini_player::clock(time), title))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.playback.update(cx, |player, cx| player.seek(time, cx))
                                }))
                        }),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_top_bar(&self, current: &QueueItem, cx: &mut Context<Self>) -> AnyElement {
        let target = download_target(current);
        let sleep = self.bar_focus.button(STOP_SLEEP, self.sleep_button("np-sleep", ICON, HIT, false, cx), cx);

        let quality = self
            .quality_chip(Some(self.bar_focus.handle(STOP_QUALITY, cx)), None, cx)
            .map(|chip| self.bar_focus.wrap(STOP_QUALITY, chip, cx));

        let view = cx.entity().downgrade();
        let more_video_id = current.video_id().map(str::to_owned);
        // Lyrics for any item, the local artist in the query (the JVM ⋮ menu; a YouTube item's artist is
        // its uploader).
        let share = share_link(current);
        let lyrics_query = match &current.source {
            crate::playback::Source::Local(_) => {
                [current.artist.clone(), Some(current.title.clone())].into_iter().flatten().collect::<Vec<_>>()
            }
            crate::playback::Source::YouTube(_) => vec![current.title.clone()],
        }
        .join(" ")
            + " lyrics";
        let queue_playback = self.playback.clone();
        let more = sized_action_icon("np-more", MaterialIcon::MoreVert, t(Str::CdMore), ICON, HIT)
            .track_focus(&self.bar_focus.handle(STOP_MORE, cx))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                let icon = |name: MaterialIcon| Icon::new(name);
                let mut menu = menu.min_w(px(MORE_MENU_WIDTH)).max_w(px(MORE_MENU_WIDTH));
                if let Some(more_video_id) = &more_video_id {
                    let (details, video_id) = (view.clone(), more_video_id.clone());
                    menu = menu.item(
                        PopupMenuItem::new(t(Str::MenuDetailsComments))
                            .icon(icon(MaterialIcon::InfoOutlined))
                            .on_click(move |_, _, cx| {
                                details.update(cx, |_, cx| cx.emit(NowPlayingEvent::Details(video_id.clone()))).ok();
                            }),
                    );
                    let video_id = more_video_id.clone();
                    menu = menu.item(
                        PopupMenuItem::new(t(Str::CdAddToPlaylist))
                            .icon(auto_mirrored(MaterialIcon::PlaylistAddOutlined))
                            .on_click(move |_, window, cx| {
                                crate::yt_playlist::AddToPlaylist::open(video_id.clone(), window, cx)
                            }),
                    );
                }
                if let Some(link) = share.clone() {
                    menu = menu.item(
                        PopupMenuItem::new(t(Str::CdShare))
                            .icon(icon(MaterialIcon::ShareOutlined))
                            .on_click(move |_, window, cx| copy_share_link(&link, window, cx)),
                    );
                }
                let queue = queue_playback.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(Str::QueueSaveAsYtPlaylist))
                        .icon(auto_mirrored(MaterialIcon::QueueMusicOutlined))
                        .on_click(move |_, window, cx| {
                            let video_ids: Vec<String> = queue
                                .read(cx)
                                .queue
                                .iter()
                                .filter_map(|item| item.video_id().map(str::to_owned))
                                .collect();
                            if video_ids.is_empty() {
                                window.push_notification(t(Str::YtPlaylistQueueEmpty), cx);
                            } else {
                                crate::yt_playlist::CreatePlaylist::open(video_ids, true, window, cx);
                            }
                        }),
                );
                let query = lyrics_query.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(Str::MenuSearchLyrics)).icon(icon(MaterialIcon::LyricsOutlined)).on_click(
                        move |_, _, cx| {
                            let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                            cx.open_url(&format!("https://www.google.com/search?q={encoded}"));
                        },
                    ),
                );
                menu = menu.separator();
                let effects = queue_playback.read(cx).effects;
                if !crate::ymix_live::live_locked(cx) {
                    let speed = format!("{}×", crate::speed_pitch::trimmed(effects.speed));
                    let speed_pitch = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(t(Str::MenuSpeedPitch))
                            .detail(speed)
                            .icon(icon(MaterialIcon::SpeedOutlined))
                            .on_click(move |_, _, cx| {
                                speed_pitch.update(cx, |_, cx| cx.emit(NowPlayingEvent::OpenSpeedPitch)).ok();
                            }),
                    );
                }
                let preset = crate::audio_effects::preset_name(&effects.tone.eq_db).to_owned();
                let equalizer = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(Str::SoundEq))
                        .detail(preset)
                        .icon(icon(MaterialIcon::EqualizerOutlined))
                        .on_click(move |_, _, cx| {
                            equalizer.update(cx, |_, cx| cx.emit(NowPlayingEvent::OpenEqualizer)).ok();
                        }),
                );
                let audio = queue_playback.read(cx).audio_tracks();
                if audio.tracks.len() > 1 {
                    let current = audio
                        .tracks
                        .iter()
                        .find(|track| audio.selected.as_ref() == Some(&track.id))
                        .map(|track| track.display_name.clone());
                    let (tracks, selected, target) = (audio.tracks, audio.selected, queue_playback.clone());
                    let submenu = PopupMenu::build(window, cx, move |submenu, _, cx| {
                        let mut submenu =
                            accent_choice_menu(submenu, cx).min_w(px(MORE_MENU_WIDTH)).max_w(px(MORE_MENU_WIDTH));
                        for track in &tracks {
                            let (playback, id) = (target.clone(), track.id.clone());
                            submenu = submenu.item(
                                PopupMenuItem::new(track.display_name.clone())
                                    .checked(selected.as_ref() == Some(&track.id))
                                    .on_click(move |_, _, cx| {
                                        playback.update(cx, |playback, cx| playback.select_audio_track(id.clone(), cx))
                                    }),
                            );
                        }
                        submenu
                    });
                    menu = menu.item(
                        PopupMenuItem::submenu(t(Str::DownloadAudioTrack), submenu)
                            .icon(icon(MaterialIcon::GraphicEqOutlined))
                            .when_some(current, |item, name| item.detail(name)),
                    );
                }
                let reload = queue_playback.clone();
                menu.separator().item(
                    PopupMenuItem::new(t(Str::MenuReloadPlayer))
                        .icon(icon(MaterialIcon::RefreshOutlined))
                        .on_click(move |_, _, cx| reload.update(cx, |playback, cx| playback.reload(cx))),
                )
            })
            .on_open_change(self.hold_while_open(MENU_MORE));

        h_flex()
            .w_full()
            .h(px(TOP_BAR))
            .px_2()
            .gap(px(5.))
            .items_center()
            .child(
                self.bar_focus.button(
                    STOP_CLOSE,
                    sized_action_icon("np-close", MaterialIcon::KeyboardArrowDown, t(Str::CdMinimize), ICON, HIT)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Close))),
                    cx,
                ),
            )
            .child(div().flex_1())
            .when_some(target, |bar, target| {
                bar.child(self.bar_focus.button(
                    STOP_DOWNLOAD,
                    self.download_button("np-download", target, ICON, HIT, false, cx),
                    cx,
                ))
            })
            .when_some(
                self.sponsor_block_button("np-sponsorblock", ICON, HIT, cx.theme().muted_foreground, false, cx),
                |bar, sponsor_block| bar.child(self.bar_focus.button(STOP_SPONSOR_BLOCK, sponsor_block, cx)),
            )
            .child(sleep)
            .children(quality)
            .child(self.bar_focus.wrap(STOP_MORE, more, cx))
            .into_any_element()
    }

    /// "Up next", n of total, scroll to the playing song while it is off screen, then repeat and
    /// shuffle.
    fn render_queue_header(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let playback = self.playback.read(cx);
        let locate = playing_row_off_screen(&self.queue_rows, playback.index, playback.queue.len(), window);
        self.locate_shown.set(locate);
        let (loop_mode, shuffle) = (playback.nav.loop_mode, playback.nav.shuffle);
        // The JVM displayTotal: the playlist's length while its queue is still loading.
        let total = playback
            .more
            .as_ref()
            .and_then(|more| more.total_count)
            .map_or(playback.queue.len(), |total| (total.max(0) as usize).max(playback.queue.len()));
        let position = tf(Str::A11yXOfY, &[&(playback.index + 1), &total]);
        let live_title = self.live_room.as_ref().map(|live| live.title(cx));
        let locked = crate::ymix_live::live_locked(cx);
        let theme = cx.theme();
        let (accent, repeating) = (theme.primary, loop_mode != LoopMode::None);
        h_flex()
            .px(px(20.))
            .py(px(6.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .map(|header| match live_title {
                Some(title) => header.child(title),
                None => header
                    .when(self.watch_page || playback.current().and_then(|item| item.video_id()).is_none(), |header| {
                        header.child(heading("np-up-next", 2, t(Str::UpNext)).font_semibold())
                    })
                    .child(div().text_sm().text_color(theme.muted_foreground).child(position)),
            })
            .when(locate && self.live_room.is_none(), |header| {
                header.child(
                    self.bar_focus.button(
                        STOP_LOCATE,
                        sized_action_icon("np-locate", MaterialIcon::GpsFixed, t(Str::CdScrollToNowPlaying), ICON, HIT)
                            .on_click(cx.listener(|view, _, window, cx| view.locate_current(window, cx))),
                        cx,
                    ),
                )
            })
            .child(div().flex_1())
            .child(
                self.bar_focus.button(
                    STOP_REPEAT,
                    sized_action_icon(
                        "np-repeat",
                        if loop_mode == LoopMode::One { MaterialIcon::RepeatOne } else { MaterialIcon::Repeat },
                        t(match loop_mode {
                            LoopMode::None => Str::CdRepeatOff,
                            LoopMode::All => Str::CdRepeatAll,
                            LoopMode::One => Str::CdRepeatOne,
                        }),
                        ICON,
                        HIT,
                    )
                    .toggled(repeating)
                    .when(repeating, |button| button.text_color(locked_alpha(accent, locked)))
                    .disabled(locked)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.playback.update(cx, |playback, cx| playback.set_loop_mode(loop_mode.cycled(), cx))
                    })),
                    cx,
                ),
            )
            .child(
                self.bar_focus.button(
                    STOP_SHUFFLE,
                    sized_action_icon("np-shuffle", MaterialIcon::Shuffle, t(Str::CdShuffle), ICON, HIT)
                        .toggled(shuffle)
                        .when(shuffle, |button| button.text_color(locked_alpha(accent, locked)))
                        .disabled(locked)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.playback.update(cx, |playback, cx| playback.set_shuffle(!shuffle, cx))
                        })),
                    cx,
                ),
            )
            .into_any_element()
    }

    /// Scrolls the queue so the playing row lands mid-viewport, as the JVM `rememberLocateCurrent`.
    fn locate_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.playback.read(cx).index;
        let Some(visible) = self.queue_rows.visible_rows(window) else { return };
        self.queue_rows.scroll_to_row(index.saturating_sub(visible.len() / 2), window);
        cx.notify();
    }

    /// A queue row's ⋮ menu: radio, play next, the video's or the local file's actions, remove.
    fn queue_item_menu(&self, position: usize, active: bool, item: &QueueItem, cx: &mut Context<Self>) -> ItemMenu {
        let (playback, view, item) = (self.playback.clone(), cx.entity().downgrade(), item.clone());
        let live_row = item.media_id.is_some_and(|media_id| self.live_row(media_id, cx));
        ItemMenu::new(move |mut menu, _, cx| {
            let video_id = item.video_id().map(str::to_owned);
            let downloadable = item.downloadable().is_some();
            if downloadable {
                let (radio, item) = (playback.clone(), item.clone());
                menu =
                    menu.item(PopupMenuItem::new(t(Str::MenuStartRadio)).on_click(move |_, _, cx| {
                        radio.update(cx, |playback, cx| playback.start_radio(item.clone(), cx))
                    }));
            }
            if !active {
                let next = playback.clone();
                menu = menu.item(
                    PopupMenuItem::new(t(Str::QueueNext))
                        .disabled(crate::ymix_live::live_locked(cx))
                        .on_click(move |_, _, cx| next.update(cx, |playback, cx| playback.move_next(position, cx))),
                );
            }
            match (&video_id, &item.source) {
                (Some(video_id), _) => {
                    let id = video_id.clone();
                    menu = menu.item(PopupMenuItem::new(t(Str::MenuAddToPlaylist)).on_click(move |_, window, cx| {
                        crate::yt_playlist::AddToPlaylist::open(id.clone(), window, cx)
                    }));
                    if downloadable {
                        let target = DownloadTarget {
                            video_id: video_id.clone(),
                            title: item.title.clone(),
                            thumbnail_url: item.thumb(640).map(|url| url.to_string()),
                        };
                        let download = view.clone();
                        menu = menu.item(PopupMenuItem::new(t(Str::CdDownload)).on_click(move |_, _, cx| {
                            download.update(cx, |_, cx| cx.emit(NowPlayingEvent::Download(target.clone()))).ok();
                        }));
                    }
                    let link = crate::feed::youtube_share_link("video", video_id).unwrap_or_default();
                    menu = menu.item(PopupMenuItem::new(t(Str::CdShare)).on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                        window.push_notification(t(Str::LinkCopied), cx);
                    }));
                }
                (None, Source::Local(path)) if live_row => {
                    if let Some(code) = item.history_code.clone().or_else(|| item.youtube_vid.clone()) {
                        menu =
                            menu.item(PopupMenuItem::new(t(Str::MenuAddToPlaylist)).on_click(move |_, window, cx| {
                                crate::library_playlist::AddToLocalPlaylist::open(vec![code.clone()], None, window, cx)
                            }));
                    }
                    let uri = path.to_string_lossy().into_owned();
                    for (album, label) in [(false, Str::MenuGoToArtist), (true, Str::MenuGoToAlbum)] {
                        let (group, uri) = (view.clone(), uri.clone());
                        menu = menu.item(PopupMenuItem::new(t(label)).on_click(move |_, window, cx| {
                            group.update(cx, |view, cx| view.go_to_group(album, uri.clone(), window, cx)).ok();
                        }));
                    }
                }
                (None, _) => {}
            }
            let remove = playback.clone();
            menu.item(
                PopupMenuItem::new(t(Str::RemoveFromQueue))
                    .on_click(move |_, _, cx| remove.update(cx, |playback, cx| playback.remove_at(position, cx))),
            )
        })
    }

    fn live_row(&self, media_id: i64, cx: &mut Context<Self>) -> bool {
        if let Some(known) = self.live_rows.borrow().get(&media_id) {
            return known.unwrap_or(false);
        }
        self.live_rows.borrow_mut().insert(media_id, None);
        let media = cx.global::<AppGraph>().media.clone();
        let lookup = on_core(cx, async move { tokio::task::spawn_blocking(move || media.item(media_id)).await });
        cx.spawn(async move |this, cx| {
            let result = lookup.await;
            this.update(cx, |view, cx| {
                let live = match result {
                    Some(Ok(Ok(row))) => row.is_some(),
                    Some(Ok(Err(error))) => {
                        cx.global::<AppGraph>()
                            .log
                            .fork("now-playing")
                            .warn("queue item row lookup failed", Some(&error));
                        false
                    }
                    Some(Err(error)) => {
                        cx.global::<AppGraph>()
                            .log
                            .fork("now-playing")
                            .warn("queue item row lookup failed", Some(&error));
                        false
                    }
                    None => return,
                };
                view.live_rows.borrow_mut().insert(media_id, Some(live));
                cx.notify();
            })
            .ok();
        })
        .detach();
        false
    }

    /// Looks up the local file at `uri` and opens its artist (or album) in the Library.
    fn go_to_group(&mut self, album: bool, uri: String, window: &mut Window, cx: &mut Context<Self>) {
        let media = cx.global::<AppGraph>().media.clone();
        let lookup =
            on_core(cx, async move { tokio::task::spawn_blocking(move || media.find_item_by_uri(&uri)).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = lookup.await;
            this.update_in(cx, |_, window, cx| {
                let error: Box<dyn std::error::Error> = match result {
                    Some(Ok(Ok(found))) => {
                        let name = found
                            .and_then(|(item, _)| if album { item.album } else { item.artist })
                            .filter(|name| !name.trim().is_empty());
                        cx.emit(NowPlayingEvent::LibraryGroup { album, name });
                        return;
                    }
                    Some(Ok(Err(error))) => Box::new(error),
                    Some(Err(error)) => Box::new(error),
                    None => return,
                };
                cx.global::<AppGraph>()
                    .log
                    .fork("now-playing")
                    .warn("R95000 queue item lookup failed", Some(error.as_ref()));
                window.push_notification(tf(Str::ErrorGeneric, &[&"R95000"]), cx);
            })
            .ok();
        })
        .detach();
    }

    fn cached_part(&mut self, part: PanePart, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let slot = match part {
            PanePart::TopBar => 0,
            PanePart::Queue { .. } => 1,
        };
        let entity = match self.parts[slot].clone() {
            Some(entity) => {
                entity.update(cx, |cached, cx| {
                    if cached.part != part {
                        cached.part = part;
                        cx.notify();
                    }
                });
                entity
            }
            None => {
                let now_playing = cx.entity();
                let entity = cx.new(|cx| CachedPart {
                    now_playing: now_playing.downgrade(),
                    part,
                    _observe: cx.observe(&now_playing, |_, _, cx| cx.notify()),
                });
                self.parts[slot] = Some(entity.clone());
                entity
            }
        };
        let mut style = StyleRefinement::default();
        style.size.width = Some(relative(1.).into());
        if slot == 0 {
            style.size.height = Some(px(TOP_BAR).into());
            style.flex_shrink = Some(0.);
        } else {
            style.flex_grow = Some(1.);
            style.flex_shrink = Some(1.);
            style.flex_basis = Some(relative(0.).into());
            style.min_size.height = Some(px(0.).into());
        }
        crate::a11y::cached_view(entity, style, window)
    }

    fn render_queue(&self, large: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(live) = &self.live_room {
            return live.render_queue(window, cx).into_any_element();
        }
        let playback = self.playback.read(cx);
        let (queue, index) = (playback.queue.clone(), playback.index);
        let theme = cx.theme().clone();
        let thumb = if self.watch_page && large {
            88.
        } else if large {
            76.
        } else {
            54.
        };
        let lifted = self.reorder.lifted();
        self.queue_focus.set_entry((index < queue.len()).then_some(index), cx);
        let stops = self.queue_focus.list_stops(0..queue.len(), window, cx);
        let kept = stops.kept().into_iter().chain(lifted);
        let list = self.queue_rows.render(queue.len(), 0., kept, window, |position| {
            let item = &queue[position];
            let active = position == index;
            let label = [Some(item.title.clone()), item.artist.clone(), item.duration_label.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
            let detail = [item.duration_label.clone(), item.artist.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            let handle = div()
                .id(("np-queue-handle", position))
                .flex_shrink_0()
                .cursor_grab()
                .text_color(if active { theme.primary } else { theme.input })
                .child(Icon::new(MaterialIcon::DragHandle).with_size(px(QUEUE_HANDLE_ICON)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        view.reorder.start(position, event.position.y, window, cx);
                    }),
                );
            let menu = self.queue_item_menu(position, active, item, cx);
            let more =
                sized_action_icon(("np-queue-more", position), MaterialIcon::MoreVert, t(Str::CdMore), ICON, HIT);
            let more = self.queue_focus.menu_button(position, more, cx).text_color(theme.muted_foreground);
            let more = menu.dropdown(more, Anchor::TopRight);
            let row =
                list_item(h_flex().id(("np-queue-item", position)), position).aria_label(label).aria_selected(active);
            let queue_len = queue.len();
            let row = self.reorder.row(
                position,
                on_right_click(
                    self.queue_focus
                        .item(position, row, cx)
                        .px_2()
                        .py(px(if large { 10. } else { 8. }))
                        .gap(px(if large { 12. } else { 8. }))
                        .items_center()
                        .cursor_pointer()
                        .when(active, |row| row.bg(theme.primary.opacity(0.1)))
                        .map(|row| {
                            if lifted == Some(position) {
                                crate::reorder::lift(row, cx)
                            } else {
                                row.hover(|style| style.bg(theme.primary.opacity(crate::settings_view::HOVER_ALPHA)))
                            }
                        })
                        .child(handle)
                        .child(
                            div()
                                .h(px(thumb))
                                .w(px(if item.video_id().is_some() { thumb * 16. / 9. } else { thumb }))
                                .flex_shrink_0()
                                .rounded(px(6.))
                                .overflow_hidden()
                                .bg(theme.secondary)
                                .when_some(item.display_thumbnail_url(), |frame, url| {
                                    frame.child(
                                        async_image_of(Some(art_request_sources(&url)))
                                            .size_full()
                                            .rounded(px(6.))
                                            .object_fit(ObjectFit::Cover),
                                    )
                                }),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .line_clamp(2)
                                        .font_semibold()
                                        .when(active, |text| text.text_color(theme.primary))
                                        .child(item.title.clone()),
                                )
                                .when(!detail.is_empty(), |column| {
                                    column.child(
                                        div().text_xs().text_color(theme.muted_foreground).truncate().child(detail),
                                    )
                                }),
                        )
                        .child(more)
                        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                            let modifiers = &event.keystroke.modifiers;
                            if !modifiers.alt || modifiers.platform || modifiers.control || modifiers.shift {
                                return;
                            }
                            let target = match event.keystroke.key.as_str() {
                                "up" => position.checked_sub(1),
                                "down" => Some(position + 1).filter(|target| *target < queue_len),
                                _ => return,
                            };
                            cx.stop_propagation();
                            let Some(target) = target else { return };
                            view.reorder.moved(position, target, cx);
                            view.playback.update(cx, |playback, cx| playback.move_item(position, target, cx));
                            window.focus(&view.queue_focus.handle(target, cx), cx);
                        }))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.playback.update(cx, |playback, cx| playback.jump_to(position, cx))
                        })),
                    Some(&menu),
                ),
            );
            row.into_any_element()
        });
        let list = stops.wrap(list.id("np-queue-list"), Some(t(Str::UpNext).into()), cx);
        let tracker = self.reorder.tracker(
            queue.len(),
            cx.listener(|view, event: &ReorderEvent, _, cx| {
                if let ReorderEvent::Moved { from, to } = *event {
                    view.playback.update(cx, |playback, cx| playback.move_item(from, to, cx));
                }
            }),
        );
        let (rows, locate_shown, queue_len) = (self.queue_rows.clone(), self.locate_shown.clone(), queue.len());
        // The header renders before the list lays out; a scroll that changes its answer redraws it.
        let locate_check = canvas(
            move |_, window, _| {
                if playing_row_off_screen(&rows, index, queue_len, window) != locate_shown.get() {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();
        div()
            .id("np-queue")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.queue_scroll)
            .child(list)
            .child(locate_check)
            .children(self.render_queue_more(cx))
            .child(tracker)
            .into_any_element()
    }

    /// Where focus goes once a queue page the user asked for settles: see [`LoadMoreFocus`].
    fn settle_queue_more_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let more = playback.more.as_ref();
        let loading = more.is_some_and(|more| more.loading);
        let control_back = more.is_some_and(|more| more.error.is_some() || more.has_more);
        let loaded = playback.queue.len();
        let Some(settled) = self.queue_more_focus.settle(loading, loaded, window) else { return };
        let control = control_back.then(|| self.bar_focus.handle(STOP_QUEUE_MORE, cx));
        if let Some(target) = settled.target(|index| Some(self.queue_focus.handle(index, cx)), control, None) {
            window.focus(&target, cx);
        }
    }

    /// The end of a growing queue: Load more, its progress, a failure with Retry, or the list's end
    /// (the JVM QueueMoreRow).
    fn render_queue_more(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let more = self.playback.read(cx).more.clone()?;
        let muted = cx.theme().muted_foreground;
        let load_more = |id: &'static str, label: &'static str, view: &Self, cx: &mut Context<Self>| {
            view.bar_focus.button(
                STOP_QUEUE_MORE,
                Button::new(id).outline().rounded_full().small().label(label).on_click(cx.listener(
                    |view, _, window, cx| {
                        let loaded = view.playback.read(cx).queue.len();
                        view.queue_more_focus.start(loaded, window, cx);
                        view.playback.update(cx, |playback, cx| playback.load_more(cx));
                    },
                )),
                cx,
            )
        };
        let content = if more.loading && self.queue_more_focus.pending() {
            let row = h_flex()
                .gap_2()
                .items_center()
                .child(Spinner::new())
                .child(div().text_size(px(13.)).text_color(muted).child(t(Str::QueueLoadingMore)));
            self.queue_more_focus.indicator("np-queue-loading", t(Str::QueueLoadingMore), row, cx).into_any_element()
        } else if more.loading {
            h_flex()
                .gap_2()
                .items_center()
                .child(Spinner::new())
                .child(announced("np-queue-loading", t(Str::QueueLoadingMore)).text_size(px(13.)).text_color(muted))
                .into_any_element()
        } else if let Some(code) = &more.error {
            v_flex()
                .items_center()
                .gap_1()
                .child(alert("np-queue-failed", t(Str::QueueLoadFailed)).text_size(px(13.)).text_color(muted))
                .child(
                    crate::a11y::label("np-queue-error", crate::queue_source::error_text(code))
                        .text_xs()
                        .text_center()
                        .text_color(muted.opacity(0.7)),
                )
                .child(div().pt_1().child(load_more("np-queue-retry", t(Str::Retry), self, cx)))
                .into_any_element()
        } else if more.has_more {
            load_more("np-queue-load-more", t(Str::QueueLoadMore), self, cx).into_any_element()
        } else {
            crate::a11y::label("np-queue-end", t(Str::QueueEnd)).text_size(px(13.)).text_color(muted).into_any_element()
        };
        Some(h_flex().w_full().justify_center().p_4().child(content).into_any_element())
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_video_layer(window, cx);
        #[cfg(not(target_os = "macos"))]
        if let Some(layer) = &self.video_layer
            && let Err(error) = layer.refresh(window)
        {
            let log = &cx.global::<AppGraph>().log;
            log.warn("video picture could not leave the atlas", Some(error.as_ref()));
        }
        self.settle_queue_more_focus(window, cx);
        let painted = self.video_box.get();
        if painted.0 > 0 && painted != self.reported_box {
            self.reported_box = painted;
            self.playback.update(cx, |playback, cx| playback.set_viewport(painted.0, painted.1, cx));
        }
        self.keyboard_in_controls.set(window.last_input_was_keyboard() && self.overlay_focus.has_focus(window));
        if self.fullscreen {
            if window.is_fullscreen() {
                self.fullscreen_confirmed = true;
            } else if self.fullscreen_confirmed {
                self.end_fullscreen();
            }
        }
        let Some(current) = self.playback.read(cx).current().cloned() else { return div().into_any_element() };
        let watch = current.video_id().is_some() && self.playback.read(cx).video && self.live_room.is_none();
        if watch != self.watch_page
            || self.discussion.as_ref().is_some_and(|panel| Some(panel.video_id.as_str()) != current.video_id())
        {
            self.marks.clear();
            self.picture_click = None;
            self.compact_queue = false;
            self.watch_scroll = ScrollHandle::new();
            self.watch_page = watch;
            self.chapter_video = None;
            self.queue_shown = true;
            self.discussion = None;
        }
        self.update_chapters(current.video_id(), cx);
        if watch && !self.in_shorts(cx) && self.discussion.is_none() {
            self.set_discussion(true, window, cx);
        }
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        self.landscape = width > height && width >= 640.;
        if !self.video_only() {
            self.video_fill = false;
        }
        if self.video_only() {
            return div().size_full().child(self.render_video(&current, true, window, cx)).into_any_element();
        }
        if watch && self.in_shorts(cx) {
            return self.short_view(&current, width, height, window, cx);
        }
        let theme = cx.theme().clone();
        let top_bar = self.cached_part(PanePart::TopBar, window, cx);
        if watch {
            return self.watch_layout(&current, top_bar, width, height, window, cx);
        }
        if self.live_room.is_none() && self.shows_audio_only(cx) {
            return self.listening_room(&current, top_bar, width, height, window, cx);
        }
        if self.landscape {
            let show_info = width >= 830. && height >= 480.;
            let pane = (0.3 * width).clamp(320., 480.).min(width / 2.);
            let queue = self.cached_part(PanePart::Queue { large: pane >= 380. }, window, cx);
            let video = self.render_video(&current, true, window, cx);
            let video_height = ((width - pane - 24.) * 9. / 16.).min((height - 186.).max(200.));
            return h_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(show_info, |column| {
                            let search = Button::new("watch-search")
                                .rounded_full()
                                .w(px((width - pane) * 0.64))
                                .icon(MaterialIcon::Search)
                                .label(t(Str::SearchYoutube))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(NowPlayingEvent::Search)));
                            column.child(
                                h_flex()
                                    .h(px(56.))
                                    .bg(theme.background)
                                    .items_center()
                                    .justify_center()
                                    .child(self.bar_focus.button(STOP_SEARCH, search, cx)),
                            )
                        })
                        .child(
                            h_flex()
                                .min_h_0()
                                .when(!show_info, |frame| frame.flex_1())
                                .when(show_info, |frame| {
                                    frame.h(px(video_height)).child(div().w(px(12.)).h_full().bg(theme.background))
                                })
                                .child(div().flex_1().min_w_0().h_full().child(video))
                                .when(show_info, |frame| frame.child(div().w(px(12.)).h_full().bg(theme.background))),
                        )
                        .when(show_info, |column| {
                            column.child(div().bg(theme.background).child(self.watch_info(&current, cx)))
                        })
                        .when(show_info, |column| column.child(div().flex_1().bg(theme.background))),
                )
                .child(
                    v_flex()
                        .w(px(pane))
                        .h_full()
                        .flex_shrink_0()
                        .bg(theme.background)
                        .border_l_1()
                        .border_color(theme.border)
                        .child(top_bar)
                        .when(current.video_id().is_some(), |panel| panel.child(self.discussion_tabs(cx)))
                        .child(
                            self.discussion
                                .as_ref()
                                .map(|panel| panel.view.clone().into_any_element())
                                .unwrap_or(queue),
                        ),
                )
                .into_any_element();
        }
        let video = self.render_video(&current, false, window, cx);
        let queue = self.cached_part(PanePart::Queue { large: false }, window, cx);
        let artist = self.artist_line(STOP_CHANNEL, &current, cx);
        v_flex()
            .size_full()
            .child(div().bg(theme.background).child(top_bar))
            .child(video)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .bg(theme.background)
                    .child(
                        v_flex()
                            .items_center()
                            .px(px(20.))
                            .pt(px(18.))
                            .pb_1()
                            .child(div().font_semibold().truncate().child(current.title.clone()))
                            .when_some(artist, |column, artist| {
                                column.child(artist.pt_1().text_sm().text_color(theme.muted_foreground))
                            }),
                    )
                    .when(current.video_id().is_some(), |panel| panel.child(self.discussion_tabs(cx)))
                    .child(
                        self.discussion.as_ref().map(|panel| panel.view.clone().into_any_element()).unwrap_or(queue),
                    ),
            )
            .into_any_element()
    }
}

/// No part of the playing row `index` is on screen; false while the queue has no playing row or has
/// not been laid out.
fn playing_row_off_screen(rows: &LazyRows, index: usize, queue_len: usize, window: &Window) -> bool {
    index < queue_len && rows.visible_rows(window).is_some_and(|visible| !visible.contains(&index))
}

fn parse_chapters(description: &str) -> Vec<(i64, String)> {
    let mut chapters = Vec::new();
    for line in description.lines() {
        let line = line.trim().trim_start_matches(['–', '-', '•']).trim_start();
        let Some((stamp, title)) = line.split_once(char::is_whitespace) else { continue };
        let title =
            title.trim_matches(|character: char| character.is_whitespace() || matches!(character, '-' | '–' | '—'));
        if title.is_empty() {
            continue;
        }
        let stamp = stamp.trim_matches(['(', ')', '[', ']']);
        let mut fields = stamp.split(':').rev();
        let (Some(seconds), Some(minutes)) = (
            fields.next().and_then(|field| field.parse::<i64>().ok()),
            fields.next().and_then(|field| field.parse::<i64>().ok()),
        ) else {
            continue;
        };
        let time = match fields.next() {
            None if (0..60).contains(&seconds) && (0..=999).contains(&minutes) => minutes * 60 + seconds,
            Some(hours) if fields.next().is_none() && (0..60).contains(&seconds) && (0..60).contains(&minutes) => {
                let Ok(hours) = hours.parse::<i64>() else { continue };
                if !(0..=999).contains(&hours) {
                    continue;
                }
                hours * 3600 + minutes * 60 + seconds
            }
            _ => continue,
        } * 1000;
        if chapters.last().is_none_or(|(previous, _)| time > *previous) {
            chapters.push((time, title.to_owned()));
        }
    }
    if chapters.len() < 2 || chapters.first().is_none_or(|(time, _)| *time != 0) {
        chapters.clear();
    }
    chapters
}
