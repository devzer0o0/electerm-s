//! One PTY, VT parser and scrollback buffer per tab. The PTY thread updates the
//! grid directly. Rune only needs one wakeup per pending frame, even under load.
mod codec;
mod find;
mod input;
mod render;
pub use render::view;

use crate::preferences::Config as Preferences;
use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    sync::FairMutex,
    term::{Config, Osc52},
    tty,
    vte::ansi::{CursorShape, CursorStyle, Rgb},
};
use rune::{Family, Tx};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct Listener(Arc<Events>);

struct Events {
    image: Mutex<Option<rune::Pixels>>,
    log_error: AtomicBool,
    wake: Wake,
    output: std::sync::atomic::AtomicU64,
    dirty: AtomicBool,
    exited: AtomicBool,
    channel: OnceLock<EventLoopSender>,
    size: Mutex<WindowSize>,
    palette: Mutex<[u32; alacritty_terminal::term::color::COUNT]>,
}

impl Events {
    fn redraw(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    fn write(&self, data: Vec<u8>) {
        if !data.is_empty()
            && let Some(tx) = self.channel.get()
        {
            let _ = tx.send(Msg::Input(data.into()));
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let events = &self.0;
        match event {
            Event::Exit => {
                events.exited.store(true, Ordering::Release);
                events.redraw();
            }
            Event::Wakeup => {
                events.output.fetch_add(1, Ordering::Release);
                events.redraw();
            }
            // These are terminal protocol replies, independent of which tab has focus.
            Event::PtyWrite(data) => events.write(data.into_bytes()),
            Event::TextAreaSizeRequest(reply) => {
                events.write(reply(*events.size.lock().unwrap()).into_bytes());
            }
            Event::ColorRequest(index, reply) => {
                let Some(rgb) = events.palette.lock().unwrap().get(index).copied() else {
                    return;
                };
                let [_, r, g, b] = rgb.to_be_bytes();
                events.write(reply(Rgb { r, g, b }).into_bytes());
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    cols: u16,
    rows: u16,
    width: f32,
    height: f32,
}

impl Size {
    fn new(width: f32, height: f32, font: f32) -> Self {
        let cw = (font * 0.625).round().max(1.);
        let ch = (font * 1.25).round().max(1.);
        Self {
            cols: ((width / cw) as u16).max(2),
            rows: ((height / ch) as u16).max(1),
            width: cw,
            height: ch,
        }
    }

    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.width as u16,
            cell_height: self.height as u16,
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

pub struct Terminal {
    background: Option<u32>,
    pub encoding: &'static encoding_rs::Encoding,
    pub find: Option<find::Find>,
    typed: AtomicBool,
    grid: Arc<FairMutex<Term<Listener>>>,
    events: Arc<Events>,
    size: Size,
    preedit: String,
    scroll: f32,
    last_motion: Option<alacritty_terminal::index::Point>,
    settings: Settings,
    blink_deadline: f64,
    blink_hidden: bool,
}

#[derive(Default)]
struct Settings {
    history: usize,
    cursor: CursorStyle,
    family: String,
    font: Family,
    backspace: bool,
    shift_enter: String,
    secondary: String,
    copy_selection: bool,
    screen_reader: bool,
}

#[cfg(test)]
fn spawn_with_config(
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: HashMap<String, String>,
    wake: Wake,
    config: &Preferences,
) -> Result<Terminal, String> {
    spawn_profile(program, args, cwd, env, wake, config, &Default::default())
}
pub fn spawn_profile(
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    mut env: HashMap<String, String>,
    wake: Wake,
    config: &Preferences,
    profile: &crate::model::Options,
) -> Result<Terminal, String> {
    if !config.terminal_type.trim().is_empty() {
        env.entry("TERM".into())
            .or_insert_with(|| config.terminal_type.clone());
    }
    let mut terminal = start(program, args, cwd, env, wake, profile)?;
    terminal.configure(config);
    Ok(terminal)
}

#[cfg(test)]
pub fn spawn(
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: HashMap<String, String>,
    wake: Wake,
) -> Result<Terminal, String> {
    start(program, args, cwd, env, wake, &Default::default())
}
fn start(
    program: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    mut env: HashMap<String, String>,
    wake: Wake,
    profile: &crate::model::Options,
) -> Result<Terminal, String> {
    if let Some(path) = &cwd
        && !path.is_dir()
    {
        return Err(format!("工作目录不可用 · {}", path.display()));
    }
    env.entry("TERM".into())
        .or_insert_with(|| "xterm-256color".into());
    env.entry("COLORTERM".into())
        .or_insert_with(|| "truecolor".into());
    if std::env::var_os("LANG").is_none() {
        env.entry("LANG".into())
            .or_insert_with(|| "en_US.UTF-8".into());
    }
    let options = tty::Options {
        shell: Some(tty::Shell::new(program, args)),
        working_directory: cwd,
        drain_on_exit: true,
        env,
    };
    // Conventional size until the first layout pass gives us the viewport.
    let size = Size::new(800., 480., 16.);
    let encoding = crate::advanced::codec(&profile.encoding)?;
    let log = if profile.raw {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = crate::model::store_path()
            .ok_or("未设置工作区")?
            .with_file_name("logs");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Some(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dir.join(format!("{}.raw", crate::workspace::unique_id())))
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let pty = tty::new(&options, size.window(), 0).map_err(|e| e.to_string())?;
    let mut terminal = Terminal::new(size, wake);
    terminal.background = crate::advanced::background(&profile.background);
    terminal.encoding = encoding;
    let pty = codec::Stream {
        inner: pty,
        decoder: (encoding != encoding_rs::UTF_8)
            .then(|| encoding.new_decoder_without_bom_handling()),
        log,
        images: profile.images.then(Default::default),
        events: terminal.events.clone(),
    };
    let reader = EventLoop::new(
        terminal.grid.clone(),
        Listener(terminal.events.clone()),
        pty,
        options.drain_on_exit,
        false,
    )
    .map_err(|e| e.to_string())?;
    terminal.events.channel.get_or_init(|| reader.channel());
    // Dropping the join handle lets the reader release its PTY and reap the
    // process on its own thread, including when a tab closes during a read.
    drop(reader.spawn());
    Ok(terminal)
}

impl Terminal {
    fn new(size: Size, wake: Wake) -> Self {
        let events = Arc::new(Events {
            image: Mutex::default(),
            log_error: AtomicBool::new(false),
            wake,
            output: Default::default(),
            dirty: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            channel: OnceLock::new(),
            size: Mutex::new(size.window()),
            palette: Mutex::new(render::theme()),
        });
        let listener = Listener(events.clone());
        let config = Config {
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        let grid = Arc::new(FairMutex::new(Term::new(config, &size, listener)));
        Self {
            background: None,
            encoding: encoding_rs::UTF_8,
            find: None,
            typed: AtomicBool::new(false),
            grid,
            events,
            size,
            preedit: String::new(),
            scroll: 0.,
            last_motion: None,
            settings: Settings {
                font: Family::Named("Maple Mono, Menlo"),
                history: Config::default().scrolling_history,
                ..Default::default()
            },
            blink_deadline: 0.,
            blink_hidden: false,
        }
    }

    #[cfg(any(test, feature = "snapshots"))]
    pub fn fixture(data: &str) -> Self {
        let terminal = Self::new(Size::new(800., 480., 16.), Arc::new(|| {}));
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        parser.advance(&mut *terminal.grid.lock(), data.as_bytes());
        terminal
    }

    pub fn configure(&mut self, config: &Preferences) {
        self.configure_family(config, "")
    }
    pub fn configure_family(&mut self, config: &Preferences, family: &str) {
        let family = if family.is_empty() {
            &config.font_family
        } else {
            family
        };
        let s = &mut self.settings;
        let history = config.scrollback.min(100_000) as usize;
        let cursor = CursorStyle {
            shape: match config.cursor_style.as_str() {
                "bar" => CursorShape::Beam,
                "underline" => CursorShape::Underline,
                _ => CursorShape::Block,
            },
            blinking: config.cursor_blink,
        };
        if history != s.history || cursor != s.cursor {
            s.history = history;
            s.cursor = cursor;
            self.grid.lock().set_options(Config {
                scrolling_history: history,
                default_cursor_style: cursor,
                osc52: Osc52::Disabled,
                ..Config::default()
            });
            self.events.redraw();
        }
        if family != s.family {
            s.family = family.to_owned();
            s.font = if s.family.trim().is_empty() {
                Family::SystemMono
            } else {
                // Resolve the original CSS generic mono alias before Courier.
                let mut families: Vec<_> = s
                    .family
                    .split(',')
                    .map(|family| match family.trim() {
                        "mono" | "monospace" => "Menlo",
                        name => name,
                    })
                    .collect();
                families.push("Menlo");
                Family::try_intern(&families.join(", ")).unwrap_or(Family::SystemMono)
            };
            self.events.redraw();
        }
        s.backspace = config.backspace_mode == "^H";
        s.shift_enter.clone_from(&config.shift_enter_mode);
        s.secondary.clone_from(&config.right_click_behavior);
        s.copy_selection = config.copy_when_select;
        s.screen_reader = config.screen_reader_mode;
    }

    pub fn blink(&mut self, tx: &mut Tx) -> bool {
        let hidden = self.blink_hidden;
        if self.exited() || !self.grid.lock().cursor_style().blinking {
            self.blink_hidden = false;
            self.blink_deadline = 0.;
        } else {
            let now = tx.clock();
            if now >= self.blink_deadline {
                self.blink_hidden = self.blink_deadline > 0. && !hidden;
                self.blink_deadline = now + 0.55;
            }
            tx.wake_at(self.blink_deadline);
        }
        self.blink_hidden != hidden
    }

    #[cfg(test)]
    pub fn screen_text(&self) -> String {
        use alacritty_terminal::index::{Column, Line, Point};
        let term = self.grid.lock();
        let top = -(term.grid().display_offset() as i32);
        term.bounds_to_string(
            Point::new(Line(top), Column(0)),
            Point::new(Line(top + term.bottommost_line().0), term.last_column()),
        )
    }

    pub fn poll(&mut self) -> bool {
        self.events.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn exited(&self) -> bool {
        self.events.exited.load(Ordering::Acquire)
    }

    pub fn login_state(&self) -> (u64, bool, Option<(i32, String)>) {
        use alacritty_terminal::{
            index::{Column, Point},
            term::{TermMode, cell::Flags},
        };
        let t = self.grid.lock();
        let grid = t.grid();
        let cursor = grid.cursor.point;
        let row = cursor.line;
        let mut start = row;
        while start.0 > 0
            && (row.0 - start.0) < 16
            && grid[start - 1i32][t.last_column()]
                .flags
                .contains(Flags::WRAPLINE)
        {
            start -= 1i32;
        }
        let line = (!t.mode().contains(TermMode::ALT_SCREEN)).then(|| {
            let value = if cursor.column.0 == 0 && row == start {
                String::new()
            } else {
                let end = if cursor.column.0 == 0 {
                    Point::new(row - 1i32, t.last_column())
                } else {
                    Point::new(row, cursor.column - 1)
                };
                t.bounds_to_string(Point::new(start, Column(0)), end)
            };
            (row.0, value)
        });
        (
            self.events.output.load(Ordering::Acquire),
            self.typed.load(Ordering::Relaxed),
            line,
        )
    }
    pub fn log_error(&self) -> bool {
        self.events.log_error.load(Ordering::Acquire)
    }
    pub fn image(&self) -> Option<rune::Pixels> {
        self.events.image.lock().unwrap().clone()
    }
    pub fn clear_image(&self) {
        self.events.image.lock().unwrap().take();
    }
    fn write_text(&self, bytes: Vec<u8>) {
        if self.encoding != encoding_rs::UTF_8
            && !bytes.is_ascii()
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            self.events.write(self.encoding.encode(text).0.into_owned());
        } else {
            self.events.write(bytes)
        }
    }
    pub fn login_write(&self, bytes: Vec<u8>) {
        if !self.exited() {
            self.write_text(bytes);
        }
    }
    pub fn send_transfer(&self, bytes: Vec<u8>) {
        self.typed.store(true, Ordering::Release);
        self.events.write(bytes);
    }
    pub fn send(&self, bytes: Vec<u8>) {
        self.typed.store(true, Ordering::Relaxed);
        if self.exited() || bytes.is_empty() {
            return;
        }
        {
            let mut term = self.grid.lock();
            term.selection = None;
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
        }
        self.write_text(bytes);
    }

    pub fn resize(&mut self, width: f32, height: f32, font_size: f32) {
        if width < 1. || height < 1. {
            return;
        }
        let size = Size::new(width, height, font_size);
        if self.size == size {
            return;
        }
        self.size = size;
        self.grid.lock().resize(size);
        *self.events.size.lock().unwrap() = size.window();
        if let Some(tx) = self.events.channel.get() {
            let _ = tx.send(Msg::Resize(size.window()));
        }
        self.events.redraw();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(tx) = self.events.channel.get() {
            let _ = tx.send(Msg::Shutdown);
        }
    }
}

#[cfg(test)]
mod tests;
