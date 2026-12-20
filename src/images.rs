//! Inline images. Only the explicit CLI command opens a file. The PTY
//! accepts bytes, never paths, terminal-supplied names or URLs.
mod protocol;
use crate::events::{EventProxy, PaneEvent};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
pub(crate) use protocol::Stream;
use std::{
    collections::VecDeque,
    hash::{BuildHasher, RandomState},
    io::{self, Cursor, Read, Write},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
};

pub(crate) const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_777_216;
const MAX_EDGE: u32 = 8192;
const MAX_TEXTURE: u32 = 2048;
const MAX_PREVIEWS: usize = 32;
const PANE_BYTES: usize = 24 * 1024 * 1024;
const SCHEME: &str = "ridge-preview:";

fn reader(bytes: &[u8]) -> Option<ImageReader<Cursor<&[u8]>>> {
    let format = image::guess_format(bytes).ok()?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return None;
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    Some(reader)
}

pub(crate) fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = reader(bytes)?.into_dimensions().ok()?;
    (w > 0 && h > 0 && w.max(h) <= MAX_EDGE && u64::from(w) * u64::from(h) <= MAX_PIXELS)
        .then_some((w, h))
}

pub(super) fn command(args: &[String]) -> i32 {
    let (width, path) = match args {
        [path] if path != "--width" && path != "--help" => ("auto", path),
        [flag, width, path] if flag == "--width" && protocol::valid_size(width) => {
            (width.as_str(), path)
        }
        _ => {
            eprintln!(
                "usage: ridge imgcat [--width <size>] <file|->\nUse 40 for 40 columns, 640px, 60%, or auto (default)."
            );
            return if args == ["--help"] { 0 } else { 2 };
        }
    };
    let emit = || -> io::Result<()> {
        let input: Box<dyn Read> = if path == "-" {
            Box::new(io::stdin().lock())
        } else {
            Box::new(std::fs::File::open(path)?)
        };
        let mut bytes = Vec::new();
        input.take(MAX_FILE as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_FILE {
            return Err(io::Error::other("file exceeds 8 MiB"));
        }
        if dimensions(&bytes).is_none() {
            return Err(io::Error::other(
                "expected a PNG, JPEG, WebP or GIF within 8192 pixels per side and 16 megapixels",
            ));
        }
        writeln!(
            io::stdout().lock(),
            "\x1b]1337;File=inline=1;width={width}:{}\x07",
            STANDARD.encode(bytes)
        )
    };
    match emit() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ridge imgcat: {e}");
            1
        }
    }
}

#[derive(Debug)]
pub(crate) struct Bitmap {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub(crate) struct Preview {
    id: u64,
    pub rows: u32,
    pub size: [u32; 2],
    pub cell_height: u32,
    pub pixels: OnceLock<Option<Arc<Bitmap>>>,
    texture: [u32; 2],
}

impl Preview {
    fn bytes(&self) -> usize {
        self.texture[0] as usize * self.texture[1] as usize * 4
    }
}

struct Job {
    target: Weak<Preview>,
    data: Vec<u8>,
    proxy: EventProxy,
}

impl Job {
    fn decode(self) {
        let Some(preview) = self.target.upgrade() else {
            return;
        };
        let [width, height] = preview.texture;
        let decoded = decode(&self.data, preview.id, width, height);
        let _ = preview.pixels.set(decoded);
        self.proxy.send(PaneEvent::Wakeup);
    }
}

fn decode(data: &[u8], id: u64, width: u32, height: u32) -> Option<Arc<Bitmap>> {
    let image = reader(data)?.decode().ok()?;
    let rgba = if image.width() == width && image.height() == height {
        image.into_rgba8()
    } else {
        image.thumbnail_exact(width, height).into_rgba8()
    };
    Some(Arc::new(Bitmap {
        id,
        width,
        height,
        rgba: rgba.into_raw(),
    }))
}

pub(crate) fn full_preview(data: &[u8]) -> Option<Arc<Bitmap>> {
    let (w, h) = dimensions(data)?;
    let scale = (MAX_TEXTURE as f64 / w.max(h) as f64).min(1.);
    let [width, height] = [w, h].map(|x| ((x as f64 * scale).round() as u32).max(1));
    decode(data, RandomState::new().hash_one((w, h)), width, height)
}

// One lazy, bounded worker for all tabs. A flood of images mustn't make
// unbounded jobs or stall the UI waiting for a decoder.
fn submit(job: Job) -> Option<()> {
    static WORKER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(4);
            std::thread::Builder::new()
                .name("ridge-images".into())
                .spawn(move || {
                    for job in rx {
                        job.decode();
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()?
        .try_send(job)
        .ok()
}

#[derive(Clone, Default)]
pub(crate) struct Store(Arc<Mutex<VecDeque<Arc<Preview>>>>);

impl Store {
    fn insert(
        &self,
        size: [u32; 2],
        cell_height: u32,
        (w, h): (u32, u32),
        data: Vec<u8>,
        proxy: &EventProxy,
    ) -> Option<Arc<Preview>> {
        // Preserve some detail for zoom, without charging a tiny thumbnail
        // for a full-resolution screenshot.
        let edge = MAX_TEXTURE.min(size[0].max(size[1]).saturating_mul(2)) as f32;
        let factor = (edge / w.max(h) as f32).min(1.0);
        let texture = [w, h].map(|n| ((n as f32 * factor).round() as u32).clamp(1, MAX_TEXTURE));
        let preview = Arc::new(Preview {
            id: RandomState::new().hash_one((w, h)),
            size,
            texture,
            cell_height,
            rows: size[1].div_ceil(cell_height),
            pixels: OnceLock::new(),
        });
        submit(Job {
            target: Arc::downgrade(&preview),
            data,
            proxy: proxy.clone(),
        })?;
        let mut entries = self.0.lock().ok()?;
        let mut bytes = preview.bytes() + entries.iter().map(|p| p.bytes()).sum::<usize>();
        while entries.len() >= MAX_PREVIEWS || bytes > PANE_BYTES {
            bytes -= entries.pop_front()?.bytes();
        }
        entries.push_back(preview.clone());
        Some(preview)
    }

    pub fn lookup(&self, uri: &str) -> Option<(Arc<Preview>, u32)> {
        let (id, row) = uri.strip_prefix(SCHEME)?.split_once('/')?;
        let id = u64::from_str_radix(id, 16).ok()?;
        let row = row.parse().ok()?;
        let entries = self.0.lock().ok()?;
        let p = entries.iter().find(|p| p.id == id && row < p.rows)?;
        Some((p.clone(), row))
    }
}

#[cfg(test)]
mod tests;
