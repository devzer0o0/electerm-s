use super::{Size, Terminal};
use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::TermMode,
};
use rune::{
    Drag, Ime, Key, KeyEvent, Mods, Phase, PointerEvent, PopupItem, PopupMenu, Tx, WheelEvent,
};
use std::sync::{Arc, Weak};

impl Terminal {
    pub fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Command('c') => {
                if let Some(value) = self
                    .grid
                    .lock()
                    .selection_to_string()
                    .filter(|s| !s.is_empty())
                {
                    tx.copy(value);
                }
            }
            Key::Command('v') => self.read_clipboard(tx),
            Key::Command('a') => {
                let mut term = self.grid.lock();
                let mut selection = Selection::new(
                    SelectionType::Simple,
                    Point::new(term.topmost_line(), Column(0)),
                    Side::Left,
                );
                selection.update(
                    Point::new(term.bottommost_line(), term.last_column()),
                    Side::Right,
                );
                term.selection = Some(selection);
            }
            Key::PageUp | Key::PageDown | Key::Home | Key::End if event.mods.shift => {
                self.grid.lock().scroll_display(match event.key {
                    Key::Home => Scroll::Top,
                    Key::End => Scroll::Bottom,
                    Key::PageUp => Scroll::PageUp,
                    _ => Scroll::PageDown,
                });
            }
            _ => {
                let mode = *self.grid.lock().mode();
                let bytes = match event.key {
                    Key::Enter if event.mods.shift && !event.mods.cmd => {
                        shift_enter(&self.settings.shift_enter)
                    }
                    Key::Backspace if !event.mods.cmd && !event.mods.ctrl && !event.mods.alt => {
                        vec![if self.settings.backspace ^ event.mods.shift {
                            8
                        } else {
                            127
                        }]
                    }
                    _ => match sequence(event, mode) {
                        Some(data) => data,
                        None => return false,
                    },
                };
                self.blink_hidden = false;
                self.blink_deadline = 0.;
                self.send(bytes);
            }
        }
        true
    }

    pub fn ime(&mut self, event: &Ime) -> bool {
        match event {
            Ime::Preedit(value, ..) => self.preedit.clone_from(value),
            Ime::Commit(value) => {
                self.preedit.clear();
                self.send(value.as_bytes().to_vec());
            }
            Ime::Disabled => self.preedit.clear(),
            _ => return false,
        }
        true
    }

    pub(super) fn read_clipboard(&self, tx: &mut Tx) {
        // Clipboard reads are asynchronous. Never paste into a different tab.
        let owner = Arc::downgrade(&self.events);
        tx.read_clipboard(move |s: &mut crate::State, content, _| {
            if let Some(t) = s.terminal_mut()
                && Weak::ptr_eq(&owner, &Arc::downgrade(&t.events))
                && !content.text().is_empty()
            {
                let bracketed = t.grid.lock().mode().contains(TermMode::BRACKETED_PASTE);
                t.send(paste(content.text(), bracketed));
            }
        });
    }

    pub(super) fn secondary(&mut self, event: PointerEvent, tx: &mut Tx) {
        match self.settings.secondary.as_str() {
            "paste" => self.read_clipboard(tx),
            "passthrough" => {
                let mode = *self.grid.lock().mode();
                if mode.intersects(TermMode::MOUSE_MODE) {
                    let (point, _) = self.size.point(event.x, event.y);
                    self.events.write(mouse(mode, point, 2, false, Mods::NONE));
                    self.events.write(mouse(mode, point, 2, true, Mods::NONE));
                }
            }
            _ => {
                let selected = self
                    .grid
                    .lock()
                    .selection
                    .as_ref()
                    .is_some_and(|s| !s.is_empty());
                let menu = PopupMenu::new()
                    .item(PopupItem::new("c", "复制").enabled(selected))
                    .item(PopupItem::new("v", "粘贴").enabled(!self.exited()))
                    .separator()
                    .item(PopupItem::new("a", "全选"));
                let owner = Arc::downgrade(&self.events);
                tx.popup_menu(
                    menu,
                    event.window(),
                    move |s: &mut crate::State, value, tx| {
                        if let Some(t) = s.terminal_mut()
                            && Weak::ptr_eq(&owner, &Arc::downgrade(&t.events))
                            && let Some(action) = value.and_then(|v| v.chars().next())
                        {
                            t.key(&Key::Command(action).into(), tx);
                        }
                    },
                );
            }
        }
    }

    pub(super) fn drag(&mut self, drag: &Drag, tx: &mut Tx) {
        let mut term = self.grid.lock();
        let (mut position, side) = self.size.point(drag.x, drag.y);
        let mode = *term.mode();
        let mods = drag.press_mods();
        if mode.intersects(TermMode::MOUSE_MODE) && !mods.shift {
            let button = match drag.phase {
                Phase::Move if !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                    return;
                }
                Phase::Move => 32,
                Phase::Down | Phase::Up => 0,
            };
            self.events.write(mouse(
                mode,
                position,
                button,
                matches!(drag.phase, Phase::Up),
                mods,
            ));
            return;
        }
        if matches!(drag.phase, Phase::Move) {
            if drag.y < 0. {
                term.scroll_display(Scroll::Delta(1));
            }
            if drag.y > drag.h {
                term.scroll_display(Scroll::Delta(-1));
            }
        }
        position.line.0 -= term.grid().display_offset() as i32;
        if drag.cancelled() {
            term.selection = None;
        } else if matches!(drag.phase, Phase::Down) {
            let kind = match drag.clicks {
                2 => SelectionType::Semantic,
                3.. => SelectionType::Lines,
                _ if drag.press_mods().alt => SelectionType::Block,
                _ => SelectionType::Simple,
            };
            term.selection = Some(Selection::new(kind, position, side));
        } else if let Some(selection) = &mut term.selection {
            selection.update(position, side);
            if matches!(drag.phase, Phase::Up)
                && self.settings.copy_selection
                && let Some(value) = term.selection_to_string().filter(|s| !s.is_empty())
            {
                tx.copy(value);
            }
        }
    }

    pub(super) fn motion(&mut self, event: PointerEvent) {
        let mode = *self.grid.lock().mode();
        if !event.pressing && mode.contains(TermMode::MOUSE_MOTION) {
            let (point, _) = self.size.point(event.x, event.y);
            if self.last_motion != Some(point) {
                self.events.write(mouse(mode, point, 35, false, Mods::NONE));
                self.last_motion = Some(point);
            }
        }
    }

    pub(super) fn wheel(&mut self, e: WheelEvent) {
        self.scroll += e.dy / self.size.height;
        let delta = self.scroll.trunc() as i32;
        self.scroll = self.scroll.fract();
        if delta == 0 {
            return;
        }
        let mut term = self.grid.lock();
        let mode = *term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !e.mods.shift {
            let (point, _) = self.size.point(e.x, e.y);
            let code = if delta > 0 { 64 } else { 65 };
            let data = mouse(mode, point, code, false, e.mods);
            self.events
                .write(data.repeat(delta.unsigned_abs().min(100) as usize));
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !e.mods.shift
        {
            let key = if delta > 0 { Key::Up } else { Key::Down };
            let bytes = sequence(&key.into(), mode).unwrap();
            self.events
                .write(bytes.repeat(delta.unsigned_abs().min(100) as usize));
        } else {
            term.scroll_display(Scroll::Delta(delta));
        }
    }
}

fn mouse(mode: TermMode, point: Point, button: u8, release: bool, mods: Mods) -> Vec<u8> {
    let flags = u8::from(mods.shift) * 4 + u8::from(mods.alt) * 8 + u8::from(mods.ctrl) * 16;
    let x = point.column.0 + 1;
    let y = point.line.0 as usize + 1;
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if release { 'm' } else { 'M' };
        return format!("\x1b[<{};{x};{y}{suffix}", button + flags).into_bytes();
    }
    let button = (if release { 3 } else { button }) + flags;
    let mut data = vec![27, b'[', b'M', button + 32];
    if mode.contains(TermMode::UTF8_MOUSE) && x <= 2015 && y <= 2015 {
        for coord in [x, y] {
            let c = char::from_u32(coord as u32 + 32).unwrap();
            data.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
    } else if x <= 223 && y <= 223 {
        data.extend_from_slice(&[x as u8 + 32, y as u8 + 32]);
    } else {
        return Vec::new();
    }
    data
}

fn shift_enter(raw: &str) -> Vec<u8> {
    if raw.is_empty() {
        return vec![b'\n'];
    }
    let mut text = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some('\\') | None => text.push('\\'),
            Some(other) => {
                text.push('\\');
                text.push(other);
            }
        }
    }
    text.into_bytes()
}

impl Size {
    fn point(self, x: f32, y: f32) -> (Point, Side) {
        let col = x / self.width;
        let line = ((y / self.height) as i32).clamp(0, self.rows as i32 - 1);
        let index = (col as usize).min(self.cols as usize - 1);
        let side = if col - index as f32 >= 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        (Point::new(Line(line), Column(index)), side)
    }
}

fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    // A paste cannot close its own bracket or inject a terminal escape.
    let clean = text
        .replace(['\x1b', '\x03', '\0'], "")
        .replace("\r\n", "\n");
    if bracketed {
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        clean.replace('\n', "\r").into_bytes()
    }
}

fn sequence(e: &KeyEvent, mode: TermMode) -> Option<Vec<u8>> {
    use Key::*;
    let m = e.mods;
    if m.cmd {
        return match e.key {
            Left => Some(vec![1]),
            Right => Some(vec![5]),
            Backspace => Some(vec![21]),
            _ => None,
        };
    }
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let csi = |suffix: char, app: bool| {
        if modifier != 1 {
            format!("\x1b[1;{modifier}{suffix}")
        } else if app {
            format!("\x1bO{suffix}")
        } else {
            format!("\x1b[{suffix}")
        }
    };
    let tilde = |n: u8| {
        if modifier == 1 {
            format!("\x1b[{n}~")
        } else {
            format!("\x1b[{n};{modifier}~")
        }
    };
    let app = mode.contains(TermMode::APP_CURSOR);
    let mut text = match &e.key {
        Text(s) if m.ctrl => {
            let c = match s.chars().next()?.to_ascii_uppercase() {
                ' ' | '2' => 0,
                '3'..='7' => s.as_bytes()[0] - b'3' + 27,
                '?' | '8' => 127,
                c @ '@'..='_' => (c as u8) & 31,
                c if c.is_ascii_control() => c as u8,
                _ => return None,
            };
            vec![c]
        }
        Text(s) => s.as_bytes().to_vec(),
        Enter => vec![b'\r'],
        Tab if m.shift => return Some(b"\x1b[Z".to_vec()),
        Tab => vec![b'\t'],
        Escape => vec![27],
        Backspace => vec![if m.ctrl { 8 } else { 127 }],
        Left if m.alt && !m.ctrl && !m.shift => return Some(b"\x1bb".to_vec()),
        Right if m.alt && !m.ctrl && !m.shift => return Some(b"\x1bf".to_vec()),
        Left => return Some(csi('D', app).into_bytes()),
        Right => return Some(csi('C', app).into_bytes()),
        Up => return Some(csi('A', app).into_bytes()),
        Down => return Some(csi('B', app).into_bytes()),
        Home => return Some(csi('H', app).into_bytes()),
        End => return Some(csi('F', app).into_bytes()),
        Insert => return Some(tilde(2).into_bytes()),
        Delete => return Some(tilde(3).into_bytes()),
        PageUp => return Some(tilde(5).into_bytes()),
        PageDown => return Some(tilde(6).into_bytes()),
        Function(n @ 1..=4) => return Some(csi(char::from(b'P' + n - 1), true).into_bytes()),
        Function(n @ 5..=12) => {
            return Some(tilde([15, 17, 18, 19, 20, 21, 23, 24][*n as usize - 5]).into_bytes());
        }
        _ => return None,
    };
    if m.alt {
        text.insert(0, 27);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_respect_vt_mode() {
        let ctrl = KeyEvent {
            key: Key::Text("c".into()),
            mods: Mods::CTRL,
        };
        assert_eq!(sequence(&ctrl, TermMode::NONE).unwrap(), [3]);
        let up = Key::Up.into();
        assert_eq!(sequence(&up, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        assert_eq!(sequence(&up, TermMode::NONE).unwrap(), b"\x1b[A");
        assert_eq!(
            sequence(&Key::Function(12).into(), TermMode::NONE).unwrap(),
            b"\x1b[24~"
        );
    }

    #[test]
    fn paste_respects_bracketing_and_blocks_embedded_terminator() {
        assert_eq!(paste("a\r\nb\n", false), b"a\rb\r");
        assert_eq!(
            paste("a\r\n\x1b[201~b", true),
            b"\x1b[200~a\n[201~b\x1b[201~"
        );
    }
    #[test]
    fn shift_enter_literal_decoding() {
        assert_eq!(shift_enter(""), b"\n");
        assert_eq!(shift_enter(r"\r\n\t\\\a"), b"\r\n\t\\\\a");
    }

    #[test]
    fn mouse_reports_only_addressable_cells() {
        let point = Point::new(Line(1), Column(2));
        assert_eq!(
            mouse(TermMode::SGR_MOUSE, point, 2, false, Mods::NONE),
            b"\x1b[<2;3;2M"
        );
        assert_eq!(
            mouse(TermMode::SGR_MOUSE, point, 2, true, Mods::CTRL),
            b"\x1b[<18;3;2m"
        );
        let outside = Point::new(Line(0), Column(223));
        assert!(mouse(TermMode::NONE, outside, 0, false, Mods::NONE).is_empty());
        assert!(!mouse(TermMode::UTF8_MOUSE, outside, 0, false, Mods::NONE).is_empty());
    }
}
