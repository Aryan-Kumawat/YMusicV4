//! The keyboard shortcuts help (F1): every Shell binding with what it does.

use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use ym_i18n::{Str, t};

use crate::a11y::{FocusList, list_item};
use crate::elevated_dialog::{
    DEFAULT_WIDTH, ROW_HORIZONTAL, ROW_VERTICAL, button_bar, chrome, press, scroll_body, text_button, title_bar,
};
use crate::shortcuts::HELP;

pub struct ShortcutsHelp {
    focus: FocusList,
    scroll: ScrollHandle,
    focused_first: bool,
}

impl ShortcutsHelp {
    /// Opens the help unless a dialog is already up; F1 again closes it.
    pub fn open(window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) {
            return;
        }
        let view = cx.new(|cx| {
            let scroll = ScrollHandle::new();
            Self { focus: FocusList::modal(Some(scroll.clone()), cx), scroll, focused_first: false }
        });
        window.open_dialog(cx, move |dialog, window, _| chrome(dialog, DEFAULT_WIDTH, window).child(view.clone()));
    }
}

/// The platform's label for `stroke`; Esc spelled out, as its ⎋ glyph is little known.
fn key_label(stroke: &Keystroke) -> String {
    Kbd::format(stroke).replace('⎋', "Esc")
}

/// Arrow glyphs are spoken inconsistently (or not at all) across screen readers.
fn spoken(keys: &str) -> String {
    [
        ("←", Str::A11yKeyArrowLeft),
        ("→", Str::A11yKeyArrowRight),
        ("↑", Str::A11yKeyArrowUp),
        ("↓", Str::A11yKeyArrowDown),
    ]
    .iter()
    .fold(keys.to_owned(), |text, (glyph, name)| text.replace(glyph, &format!(" {} ", t(*name))))
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ")
}

impl Render for ShortcutsHelp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused_first {
            self.focused_first = true;
            let first = self.focus.handle(0, cx);
            window.defer(cx, move |window, cx| window.focus(&first, cx));
        }
        let theme = cx.theme().clone();
        let watch: &[(&[&str], &str)] = &[
            (&["space"], "Watch · Play / pause"),
            (&["m"], "Mute / restore volume"),
            (&["up", "down"], "Player volume ±5%"),
            (&["left", "right"], "Seek 5 seconds"),
            (&["0", "9"], "Jump to 0–90%"),
            (&["c"], "Toggle captions"),
            (&["d"], "Watch · Discussion   /   Music · Queue or lyrics"),
            (&["f"], "Toggle fullscreen"),
            (&["t"], "Watch · Theatre   /   Music · Lyrics, then Focus"),
            (&["w"], "Music · Karaoke / full lines"),
            (&["i"], "Minimize player"),
            (&["r"], "Set A, B or clear loop"),
            (&["h"], "Watch · YMusic Home"),
            (&["q"], "Show or hide queue"),
            (&["n"], "Playback stats"),
            (&["s"], "Cycle speed up to 2×"),
            (&["shift-,", "shift-."], "Speed down / up by 0.25×"),
            (&["shift-p", "shift-n"], "Previous / next video"),
            (&["home", "end"], "Start / end"),
            (&[",", "."], "Paused · Fine seek (~1 frame)"),
            (&["ctrl-left", "ctrl-right"], "Previous / next chapter"),
            (&["up", "down"], "Shorts · Previous / next"),
            (&["v"], "Speed and pitch"),
            (&["e"], "Equalizer"),
            (&["z"], "Sleep timer"),
            (&["p"], "Picture-in-picture"),
            (&["b"], "Toggle marker for this video session"),
            (&["g"], "Jump to next marker"),
            (&["y"], "Copy timestamp link"),
            (&["[", "]"], "Previous / next chapter"),
        ];
        let count = watch.len() + HELP.len();
        let stops = self.focus.list_stops(0..count, window, cx);
        let mut rows = v_flex().id("shortcut-list").w_full().py_2();
        let entries = watch
            .iter()
            .map(|&(keys, label)| (keys, label, keys[0] == "0"))
            .chain(HELP.iter().map(|row| (row.keys, t(row.label), row.range)));
        for (index, (bindings, label, range)) in entries.enumerate() {
            let mut keys = h_flex().w(px(200.)).flex_shrink_0().flex_wrap().gap_1().items_center();
            let mut spoken_keys = Vec::new();
            for (position, combo) in bindings.iter().enumerate() {
                if position > 0 {
                    keys = keys.child(div().text_xs().text_color(theme.muted_foreground).child(if range {
                        "…"
                    } else {
                        ","
                    }));
                }
                let strokes: Vec<Keystroke> =
                    combo.split(' ').filter_map(|stroke| Keystroke::parse(stroke).ok()).collect();
                spoken_keys.push(strokes.iter().map(|stroke| spoken(&key_label(stroke))).collect::<Vec<_>>().join(" "));
                for stroke in &strokes {
                    keys = keys.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .min_w(px(22.))
                            .text_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(key_label(stroke)),
                    );
                }
            }
            let line = list_item(h_flex().id(("shortcut", index)), index)
                .aria_label(format!("{label}, {}", spoken_keys.join(if range { " … " } else { ", " })))
                .w_full()
                .gap_4()
                .px(px(ROW_HORIZONTAL))
                .py(px(ROW_VERTICAL))
                .items_center()
                .child(keys)
                .child(div().flex_1().min_w_0().text_size(px(14.)).child(label));
            rows = rows.child(self.focus.item(index, line, cx));
        }
        let close = count;
        let footer = press(
            &self.focus,
            close,
            text_button("shortcuts-close", t(Str::CdClose), true, true, cx),
            true,
            |_, window, cx| window.close_dialog(cx),
            cx,
        );
        self.focus
            .container(
                v_flex().w_full().on_key_down(|event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "f1" {
                        window.close_dialog(cx);
                        cx.stop_propagation();
                    }
                }),
                0..close + 1,
                cx,
            )
            .child(title_bar(t(Str::ShortcutsTitle), cx))
            .child(scroll_body(
                "shortcuts",
                &self.scroll,
                stops.wrap(rows, Some(t(Str::ShortcutsTitle).into()), cx),
                window,
                cx,
            ))
            .child(button_bar(footer, cx))
    }
}
