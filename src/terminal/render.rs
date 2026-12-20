use super::Terminal;
use crate::preferences::terminal_color;
use alacritty_terminal::{
    term::{
        cell::Flags,
        color::{COUNT, Colors},
    },
    vte::ansi::{Color as Ansi, CursorShape, NamedColor},
};
use rune::{Color, Cursor, El, TextStyle, el, text};

const FOREGROUND: u32 = 0xbbbbbb;
const BACKGROUND: u32 = 0x121214;
const CURSOR: u32 = 0xb5bd68;

// Electerm's default dark ANSI palette.
const BASE: [u32; 16] = [
    0x575757, 0xff2c6d, 0x19f9d8, 0xffb86c, 0x45a9f9, 0xff75b5, 0xb084eb, 0xcdcdcd, 0x757575,
    0xff2c6d, 0x19f9d8, 0xffcc95, 0x6fc1ff, 0xff9ac1, 0xbcaafe, 0xe6e6e6,
];

fn palette(index: usize) -> u32 {
    match index {
        0..=15 => BASE[index],
        16..=231 => {
            let i = index as u32 - 16;
            let level = |v: u32| {
                if v.is_multiple_of(6) {
                    0
                } else {
                    55 + 40 * (v % 6)
                }
            };
            (level(i / 36) << 16) | (level(i / 6) << 8) | level(i)
        }
        232..=255 => (8 + (index as u32 - 232) * 10) * 0x010101,
        257 => BACKGROUND,
        258 => CURSOR,
        259..=266 => (BASE[index - 259] >> 1) & 0x7f7f7f,
        267 => 0xffffff,
        268 => 0x777777,
        _ => FOREGROUND,
    }
}

pub(super) fn theme() -> [u32; COUNT] {
    let mut colors = std::array::from_fn(palette);
    for (i, key) in [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "magenta",
        "cyan",
        "white",
        "brightBlack",
        "brightRed",
        "brightGreen",
        "brightYellow",
        "brightBlue",
        "brightMagenta",
        "brightCyan",
        "brightWhite",
    ]
    .into_iter()
    .enumerate()
    {
        colors[i] = terminal_color(key, colors[i]);
    }
    colors[256] = terminal_color("foreground", FOREGROUND);
    colors[257] = terminal_color("background", BACKGROUND);
    colors[258] = terminal_color("cursor", CURSOR);
    colors
}

fn resolve(color: Ansi, overrides: &Colors, theme: &[u32; COUNT]) -> u32 {
    let index = match color {
        Ansi::Spec(rgb) => return u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
        Ansi::Named(n) => n as usize,
        Ansi::Indexed(i) => i as usize,
    };
    overrides[index].map_or_else(
        || theme[index],
        |rgb| u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
    )
}

#[derive(PartialEq)]
struct Style {
    fg: u32,
    bg: Option<u32>,
    flags: Flags,
}

struct Run {
    line: i32,
    col: usize,
    cells: usize,
    style: Style,
    text: String,
}

pub fn view(t: &Terminal, font_size: f32, id: u64, selected: bool) -> El {
    let mut surface = el()
        .key(if selected {
            "terminal-screen"
        } else {
            "secondary-screen"
        })
        .instant_changes()
        .w_full()
        .grow(1.)
        .min_h(0.)
        .clip_soft(0.)
        .cursor(Cursor::Text)
        .on_drop_files(move |s: &mut crate::State, paths, tx| {
            s.focus_pane(id);
            if let Err(error) = s.drop_terminal_files(id, paths, tx) {
                s.notice = error
            }
        })
        .on_secondary_press_local(move |s: &mut crate::State, event, tx| {
            s.focus_pane(id);
            if let Some(t) = s.terminal_mut() {
                t.secondary(event, tx);
            }
        })
        .on_drag(move |s: &mut crate::State, ev, tx| {
            s.focus_pane(id);
            tx.blur();
            if let Some(t) = s.terminal_mut() {
                t.drag(ev, tx);
            }
        })
        .on_wheel(move |s: &mut crate::State, ev, _| {
            s.focus_pane(id);
            if let Some(t) = s.terminal_mut() {
                t.wheel(ev);
                true
            } else {
                false
            }
        });

    let cw = t.size.width;
    let ch = t.size.height;
    let mut runs: Vec<Run> = Vec::new();
    let mut theme = theme();
    if let Some(color) = t.background {
        theme[257] = color;
    }
    *t.events.palette.lock().unwrap() = theme;
    let cursor_accent = terminal_color("cursorAccent", 0x1d1f21);
    let selection = terminal_color("selectionBackground", 0x808081);
    let term = t.grid.lock();
    let content = term.renderable_content();
    if content
        .mode
        .contains(alacritty_terminal::term::TermMode::MOUSE_MOTION)
    {
        surface = surface.on_pointer_move_local(move |s: &mut crate::State, event, tx| {
            if selected && let Some(t) = s.terminal_mut() {
                t.motion(event);
            }
            tx.live_only();
        });
    }
    let cursor = content.cursor;
    let shape = if !selected || t.exited() || t.blink_hidden {
        CursorShape::Hidden
    } else {
        cursor.shape
    };
    let color = |c| resolve(c, content.colors, &theme);
    let accent = color(Ansi::Named(NamedColor::Cursor));
    let background = color(Ansi::Named(NamedColor::Background));
    let mut cursor_width = cw;

    for cell in content.display_iter {
        let flags = cell.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let selected = content
            .selection
            .is_some_and(|selection| selection.contains_cell(&cell, cursor.point, shape));
        let at_cursor = cell.point == cursor.point;
        let line = cell.point.line.0 + content.display_offset as i32;
        let col = cell.point.column.0;
        let width = if flags.contains(Flags::WIDE_CHAR) {
            2
        } else {
            1
        };
        if at_cursor {
            cursor_width = cw * width as f32;
        }
        let mut fg = color(cell.fg);
        let mut bg = if cell.bg == Ansi::Named(NamedColor::Background)
            && content.colors[NamedColor::Background].is_none()
        {
            None
        } else {
            Some(color(cell.bg))
        };
        if flags.contains(Flags::INVERSE) {
            fg = bg.replace(fg).unwrap_or(background);
        }
        if selected {
            bg = Some(selection);
            fg = 0xffffff;
        }
        if at_cursor && shape == CursorShape::Block {
            fg = cursor_accent;
            bg = Some(accent);
        }
        let style = Style {
            fg,
            bg,
            flags: flags
                & (Flags::BOLD_ITALIC | Flags::DIM | Flags::STRIKEOUT | Flags::ALL_UNDERLINES),
        };
        let c = if flags.contains(Flags::HIDDEN) || cell.c == '\t' {
            ' '
        } else {
            cell.c
        };
        let combining = cell.zerowidth().filter(|_| !flags.contains(Flags::HIDDEN));
        // Only group single-cell ASCII. A fallback font may use a different
        // advance for emoji and CJK; the next glyph always starts on the grid.
        if let Some(last) = runs.last_mut()
            && last.line == line
            && last.col + last.cells == col
            && last.style == style
            && last.text.is_ascii()
            && c.is_ascii()
            && combining.is_none()
        {
            last.cells += 1;
            last.text.push(c);
            continue;
        }
        if c == ' '
            && bg.is_none()
            && combining.is_none()
            && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        {
            continue;
        }
        let mut value = c.to_string();
        if let Some(extra) = combining {
            value.extend(extra);
        }
        runs.push(Run {
            line,
            col,
            cells: width,
            style,
            text: value,
        });
    }
    let x = cursor.point.column.0 as f32 * cw;
    let y = (cursor.point.line.0 + content.display_offset as i32) as f32 * ch;
    drop(term);

    let font = TextStyle::new(font_size, 500.)
        .family(t.settings.font)
        .lh(ch)
        .features("'liga' 0, 'calt' 0, 'kern' 0");
    let advance = rune::text::measure("MMMMMMMM", &[], font, None).0 / 8.;
    let font = font.tracking(cw - advance);
    if t.settings.screen_reader {
        let mut visible = String::new();
        let mut previous = -1;
        for run in &runs {
            if previous != run.line && previous >= 0 {
                visible.push('\n');
            }
            visible.push_str(run.text.trim_end_matches(' '));
            previous = run.line;
        }
        surface = surface.role("log").label(visible);
    }
    for run in runs {
        let x = run.col as f32 * cw;
        let y = run.line as f32 * ch;
        let width = run.cells as f32 * cw;
        let flags = run.style.flags;
        if let Some(bg) = run.style.bg {
            surface = surface.child(el().absolute(x, y).size(width, ch).fill(Color::srgb(bg)));
        }
        let fg =
            Color::srgb(run.style.fg).alpha(if flags.contains(Flags::DIM) { 0.55 } else { 1. });
        let visible = run.text.trim_end_matches(' ');
        if !visible.is_empty() {
            let mut style = font;
            if flags.contains(Flags::BOLD) {
                style.weight = 700.;
            }
            if flags.contains(Flags::ITALIC) {
                style.italic = true;
            }
            surface = surface.child(
                text(visible.to_owned())
                    .absolute(x, y)
                    .font(style)
                    .color(fg),
            );
        }
        if flags.intersects(Flags::ALL_UNDERLINES) {
            surface = surface.child(el().absolute(x, y + ch - 2.).size(width, 1.).fill(fg));
        }
        if flags.contains(Flags::STRIKEOUT) {
            surface = surface.child(el().absolute(x, y + ch * 0.5).size(width, 1.).fill(fg));
        }
    }
    if !t.exited() {
        let color = Color::srgb(accent);
        let caret = match shape {
            CursorShape::HollowBlock => {
                el().absolute(x, y).size(cursor_width, ch).border(1., color)
            }
            CursorShape::Underline => el()
                .absolute(x, y + ch - 2.)
                .size(cursor_width, 2.)
                .fill(color),
            CursorShape::Beam => el().absolute(x, y).size(2., ch).fill(color),
            _ => el().absolute(x, y).size(1., ch),
        };
        surface = surface.child(caret.ime_cursor().ime_option_as_alt(true));
        if !t.preedit.is_empty() {
            let width = rune::text::measure(&t.preedit, &[], font, None).0 + 3.;
            let x = x.min(t.size.cols as f32 * cw - width).max(0.);
            surface = surface.child(
                el().absolute(x, y)
                    .size(width, ch)
                    .fill(Color::srgb(background))
                    .child(text(t.preedit.clone()).font(font).color(Color::WHITE))
                    .child(el().absolute(0., ch - 1.).size(width, 1.).fill(color)),
            );
        }
    }
    surface
}
