use super::{Events, WindowSize};
use alacritty_terminal::{
    event::OnResize,
    tty::{self, EventedPty, EventedReadWrite},
};
use polling::{Event, PollMode, Poller};
use std::{
    io::{self, Read, Write},
    sync::Arc,
};

pub struct Stream {
    pub inner: tty::Pty,
    pub decoder: Option<encoding_rs::Decoder>,
    pub log: Option<std::fs::File>,
    pub images: Option<Images>,
    pub events: Arc<Events>,
}
// Only consume OSC 1337 inline PNGs. Never honor filenames, decode arbitrary
// formats or write image attachments to disk.
#[derive(Default)]
pub struct Images {
    buffer: Vec<u8>,
    discard: bool,
}
impl Images {
    fn push(&mut self, chunk: &[u8], events: &Events) {
        const MARK: &[u8] = b"\x1b]1337;File=";
        for &b in chunk {
            if self.buffer.len() < MARK.len() {
                if b == MARK[self.buffer.len()] {
                    self.buffer.push(b)
                } else {
                    self.buffer.clear()
                }
            } else if b == 7 || (b == b'\\' && self.buffer.last() == Some(&27)) {
                if !self.discard
                    && let Some(p) = self.decode()
                {
                    *events.image.lock().unwrap() = Some(p);
                }
                self.buffer.clear();
                self.discard = false;
            } else if self.buffer.len() < 4_000_000 {
                self.buffer.push(b)
            } else {
                self.discard = true;
                *self.buffer.last_mut().unwrap() = b;
            }
        }
    }
    fn decode(&self) -> Option<rune::Pixels> {
        use base64::Engine;
        let (head, data) = std::str::from_utf8(&self.buffer).ok()?.split_once(':')?;
        if !head.contains("inline=1") {
            return None;
        }
        let b = base64::engine::general_purpose::STANDARD
            .decode(data.trim_end_matches('\x1b'))
            .ok()?;
        let n = |i| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
        if n(16)? > 2048 || n(20)? > 2048 {
            return None;
        }
        let (w, h, rgba) = rune::image::png_rgba_bytes(&b)?;
        Some(rune::Pixels::from_rgba(w, h, rgba))
    }
}
impl Read for Stream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.decoder.is_none() && self.images.is_none() && self.log.is_none() {
            return self.inner.reader().read(out);
        }
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let mut buf = [0; 16384];
            let len = if self.decoder.is_some() {
                (out.len() / 4).min(buf.len())
            } else {
                out.len().min(buf.len())
            };
            if len == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let n = self.inner.reader().read(&mut buf[..len])?;
            let chunk = &buf[..n];
            if let Some(f) = &mut self.log
                && f.write_all(chunk).is_err()
            {
                self.log = None;
                self.events
                    .log_error
                    .store(true, std::sync::atomic::Ordering::Release)
            }
            if let Some(i) = &mut self.images {
                i.push(chunk, &self.events)
            }
            if let Some(d) = &mut self.decoder {
                // macOS may deliver multiple zero-byte reads when the PTY
                // closes. Finalizing on the first one would poison the decoder.
                let (_, used, written, _) = d.decode_to_utf8(chunk, out, false);
                debug_assert_eq!(used, n);
                if written != 0 || n == 0 {
                    return Ok(written);
                }
            } else {
                out[..n].copy_from_slice(chunk);
                return Ok(n);
            }
        }
    }
}
impl EventedReadWrite for Stream {
    type Reader = Self;
    type Writer = std::fs::File;
    unsafe fn register(&mut self, p: &Arc<Poller>, e: Event, m: PollMode) -> io::Result<()> {
        // The stream owns the PTY for the entire poll registration.
        unsafe { self.inner.register(p, e, m) }
    }
    fn reregister(&mut self, p: &Arc<Poller>, e: Event, m: PollMode) -> io::Result<()> {
        self.inner.reregister(p, e, m)
    }
    fn deregister(&mut self, p: &Arc<Poller>) -> io::Result<()> {
        self.inner.deregister(p)
    }
    fn reader(&mut self) -> &mut Self {
        self
    }
    fn writer(&mut self) -> &mut Self::Writer {
        self.inner.writer()
    }
}
impl EventedPty for Stream {
    fn next_child_event(&mut self) -> Option<tty::ChildEvent> {
        self.inner.next_child_event()
    }
}
impl OnResize for Stream {
    fn on_resize(&mut self, s: WindowSize) {
        self.inner.on_resize(s)
    }
}
