// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/tui/images.rs
/*! Inline images in the journal body (v1).
 *
 * Only a line that consists *solely* of `![alt](target)` is an image; the same
 * syntax inside a fenced code block (``` or ~~~) stays text. Exactly two
 * sources are accepted, everything else degrades to a one-line
 * `[image: alt]` placeholder:
 *
 * - `cfait-media://UUID`: the `data:image/...;base64,...` payload stored under
 *   that key in the current entry's `inline_media` map.
 * - A file inside `$XDG_DATA_HOME/cfait/media` (default
 *   `~/.local/share/cfait/media`). The target is canonicalized (which resolves
 *   symlinks and `..`) and must stay below the canonicalized media directory,
 *   so `~/` is expanded but `/tmp`, `/etc` and friends are refused.
 *
 * Remote URLs are never fetched.
 *
 * Layout: an image line is replaced with as many empty rows as the scaled
 * picture needs; the text is drawn first and the picture is stamped on top of
 * the reserved rectangle, so the paragraph scroll offset and the image stay
 * aligned.
 */

use std::collections::HashMap;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine;
use image::{DynamicImage, ImageReader, Limits};
use ratatui::Frame;
use ratatui::layout::{Rect, Size};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::sliced::{SignedPosition, SlicedImage, SlicedProtocol};
use ratatui_image::{FontSize, Resize};

use crate::model::media::{MEDIA_INLINE_CAP, MediaPayload};
use crate::tui::view::render_markdown;

/// Maximum number of rows a single image may occupy; taller pictures shrink.
const MAX_ROWS: u16 = 24;
/// Reject wider/taller images before any pixel buffer is allocated.
const MAX_IMAGE_DIM: u32 = 8192;
/// Cap on the bytes one decode may allocate (64 MiB).
const MAX_IMAGE_ALLOC: u64 = 64 * 1024 * 1024;
/// Cap on a `data:` payload before it is base64-decoded: synced text is
/// untrusted and the pixel limits do not guard the decode of the payload.
/// Shared with the model's inline cap.
const MAX_MEDIA_PAYLOAD: usize = MEDIA_INLINE_CAP;
/// Upper bound of the protocol cache; the least recently used entry is evicted.
const MAX_CACHED_IMAGES: usize = 8;

/// Where an image comes from. Also serves as the protocol cache key.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum ImageKey {
    /// Payload of the current entry's `inline_media` map.
    Media(String),
    /// File inside the media directory.
    File(PathBuf),
}

/// One image occupying `rows` screen rows from logical line `line` on.
#[derive(Clone)]
pub struct ImageSlot {
    line: usize,
    rows: u16,
    key: ImageKey,
    /// Scaled size computed from the header dimensions; handed to the protocol
    /// when the slot scrolls into view.
    size: Size,
    /// Inner panel width `size` was computed for.
    width: u16,
}

struct Cached {
    /// Row-sliced protocol: a partially visible image draws only the rows that
    /// are on screen instead of being squashed or hidden.
    protocol: SlicedProtocol,
    /// Scaled size in character cells.
    size: Size,
    /// Inner panel width the size was computed for.
    width: u16,
}

/// Cache entry: a decoded picture, or the memory of a failure so a broken
/// target is not retried on every frame.
enum Entry {
    Ready(Cached),
    Failed,
}

/// Memoized screen layout of the body lines.
#[derive(PartialEq, Eq)]
struct BodyKey {
    /// Hash of the markdown the lines were built from.
    hash: u64,
    width: u16,
    show_images: bool,
    /// Number of header lines prepended to the body (shifts the slot indices).
    header_len: usize,
    /// Number of images and rows they reserve, so a payload that arrives later
    /// (or a width that changes a decode) invalidates the heights.
    images: usize,
    rows: usize,
}

struct BodyLayout {
    key: BodyKey,
    slots: Vec<ImageSlot>,
    /// Wrapped height of every body line.
    heights: Vec<u16>,
}

/// Image protocol cache; the `Picker` is probed once at startup.
#[derive(Default)]
pub struct ImageCache {
    picker: Option<Picker>,
    entries: HashMap<ImageKey, Entry>,
    /// Header dimensions per source (two integers), so layout never needs a
    /// pixel buffer.
    dims: HashMap<ImageKey, Option<(u32, u32)>>,
    /// Keys in least recently used first order.
    order: Vec<ImageKey>,
    /// Last computed body layout (a single entry is enough for a TUI).
    body: Option<BodyLayout>,
}

impl ImageCache {
    /// Probe the terminal's graphics protocol and font size.
    ///
    /// Terminals whose environment does not advertise a graphics protocol are
    /// never probed: `Picker::from_query_stdio` blocks for up to two seconds
    /// waiting for a reply and leaves a worker thread behind that calls
    /// `disable_raw_mode` whenever the answer finally arrives, which would tear
    /// down the session we already put in raw mode. Such terminals get
    /// `None` and fall back to the text placeholder.
    pub fn detect() -> Self {
        let Some(protocol) = advertised_protocol() else {
            return Self::default();
        };
        // No stdio query: it can block for two seconds and leaves a worker that
        // calls `disable_raw_mode` when it finally answers, tearing down the
        // session after the event loop started. The cell size is derived from
        // the terminal's pixel geometry instead.
        #[allow(deprecated)] // only font-size constructor that does not query stdio
        let mut picker = Picker::from_fontsize(cell_size().unwrap_or(FontSize::new(10, 20)));
        picker.set_protocol_type(protocol);
        Self {
            picker: Some(picker),
            ..Self::default()
        }
    }

    /// Scaled size of `key` at `width`, from header dimensions only: layout
    /// reserves rows without decoding a single pixel.
    fn layout_size(
        &mut self,
        key: &ImageKey,
        media: &HashMap<String, MediaPayload>,
        width: u16,
    ) -> Option<Size> {
        let font = self.picker.as_ref()?.font_size();
        let dims = self.dimensions(key, media)?;
        Some(fit_size(dims, font, Size::new(width.max(1), MAX_ROWS)))
    }

    /// Header dimensions of `key`; failures are remembered so a broken target
    /// is not re-read on every layout.
    fn dimensions(
        &mut self,
        key: &ImageKey,
        media: &HashMap<String, MediaPayload>,
    ) -> Option<(u32, u32)> {
        if let Some(dims) = self.dims.get(key) {
            return *dims;
        }
        let dims = match key {
            ImageKey::Media(id) => media.get(id).and_then(|payload| match payload {
                MediaPayload::Inline(s) => data_uri_dimensions(s),
                // Spilled payloads exceed the decode cap: placeholder in the TUI,
                // but they still round-trip losslessly on save.
                MediaPayload::Spilled { .. } => None,
            }),
            ImageKey::File(path) => file_dimensions(path),
        };
        self.dims.insert(key.clone(), dims);
        dims
    }

    /// Protocol of `key` at the layout `size`, decoding now. Called from the
    /// draw loop, so only images intersecting the viewport are decoded.
    fn protocol(
        &mut self,
        key: &ImageKey,
        size: Size,
        width: u16,
        media: &HashMap<String, MediaPayload>,
    ) -> Option<&SlicedProtocol> {
        match self.entries.get(key) {
            Some(Entry::Failed) => return None,
            Some(Entry::Ready(cached)) if cached.size == size && cached.width == width => {
                self.touch(key);
                return match self.entries.get(key) {
                    Some(Entry::Ready(cached)) => Some(&cached.protocol),
                    _ => None,
                };
            }
            _ => {}
        }
        let picker = self.picker.clone()?;
        let image = match key {
            ImageKey::Media(id) => media.get(id).and_then(|payload| match payload {
                MediaPayload::Inline(s) => decode_data_uri(s),
                MediaPayload::Spilled { .. } => None,
            }),
            ImageKey::File(path) => decode_file(path),
        };
        let Some(image) = image else {
            self.insert(key.clone(), Entry::Failed);
            return None;
        };
        let Ok(protocol) = SlicedProtocol::new_with_resize(&picker, image, size, Resize::Fit(None))
        else {
            self.insert(key.clone(), Entry::Failed);
            return None;
        };
        self.insert(
            key.clone(),
            Entry::Ready(Cached {
                protocol,
                size,
                width,
            }),
        );
        match self.entries.get(key) {
            Some(Entry::Ready(cached)) => Some(&cached.protocol),
            _ => None,
        }
    }

    /// Store an entry, then evict the least recently used one beyond the cap.
    fn insert(&mut self, key: ImageKey, entry: Entry) {
        self.entries.insert(key.clone(), entry);
        self.touch(&key);
        while self.entries.len() > MAX_CACHED_IMAGES {
            let Some(oldest) = self.order.first().cloned() else {
                break;
            };
            self.order.remove(0);
            self.entries.remove(&oldest);
        }
    }

    /// Mark `key` as the most recently used one.
    fn touch(&mut self, key: &ImageKey) {
        if let Some(pos) = self.order.iter().position(|other| other == key) {
            self.order.remove(pos);
        }
        self.order.push(key.clone());
    }
}

/// Graphics protocol advertised by the terminal's environment; `None` means
/// the TUI keeps the text placeholder and never talks graphics.
fn advertised_protocol() -> Option<ProtocolType> {
    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|value| !value.is_empty())
    }

    let program = env("TERM_PROGRAM").map(|value| value.to_ascii_lowercase());
    let term = env("TERM").map(|value| value.to_ascii_lowercase());

    if env("KITTY_WINDOW_ID").is_some()
        || term.as_deref().is_some_and(|term| term.contains("kitty"))
        || program.as_deref() == Some("ghostty")
    {
        return Some(ProtocolType::Kitty);
    }
    if matches!(program.as_deref(), Some("iterm.app" | "mintty"))
        || env("LC_TERMINAL").as_deref() == Some("iTerm2")
    {
        return Some(ProtocolType::Iterm2);
    }
    if env("WEZTERM_PANE").is_some()
        || env("WEZTERM_EXECUTABLE").is_some()
        || term.as_deref().is_some_and(|term| {
            ["sixel", "foot", "mlterm", "contour", "yaft"]
                .iter()
                .any(|name| term.contains(name))
        })
    {
        return Some(ProtocolType::Sixel);
    }
    // Konsole has `KONSOLE_VERSION` but ratatui-image blacklists its sixel
    // support as buggy, so it keeps the text placeholder instead.
    None
}

/// Character cell size in pixels, from the terminal's reported geometry.
fn cell_size() -> Option<FontSize> {
    let size = crossterm::terminal::window_size().ok()?;
    if size.columns == 0 || size.rows == 0 || size.width == 0 || size.height == 0 {
        return None;
    }
    Some(FontSize::new(
        size.width / size.columns,
        size.height / size.rows,
    ))
}

/// Decoding limits: refuse absurd dimensions and cap the allocation so a
/// pathological image cannot freeze the UI.
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    limits
}

/// Decode an in-memory payload (content-sniffed format, limits applied).
fn decode_bytes(bytes: Vec<u8>) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    reader.decode().ok()
}

/// Decode a file (content-sniffed format, limits applied).
fn decode_file(path: &Path) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(BufReader::new(File::open(path).ok()?))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    reader.decode().ok()
}

/// Decode a `data:image/...;base64,...` payload into an image.
fn decode_data_uri(payload: &str) -> Option<DynamicImage> {
    let (meta, data) = payload.trim().strip_prefix("data:")?.split_once(',')?;
    if !meta.contains("base64") {
        return None;
    }
    // Synced text is untrusted: refuse huge payloads *before* base64-decoding
    // them, the pixel limits only apply after that.
    let data = data.trim();
    if data.len() > MAX_MEDIA_PAYLOAD {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    decode_bytes(bytes)
}

/// Header dimensions of an in-memory payload (no pixel buffer allocated).
fn bytes_dimensions(bytes: Vec<u8>) -> Option<(u32, u32)> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    reader.into_dimensions().ok()
}

/// Header dimensions of a file inside the media directory.
fn file_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut reader = ImageReader::new(BufReader::new(File::open(path).ok()?))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    reader.into_dimensions().ok()
}

/// Header dimensions of a `data:` payload, with the same size guard as a full
/// decode.
fn data_uri_dimensions(payload: &str) -> Option<(u32, u32)> {
    let (meta, data) = payload.trim().strip_prefix("data:")?.split_once(',')?;
    if !meta.contains("base64") {
        return None;
    }
    let data = data.trim();
    if data.len() > MAX_MEDIA_PAYLOAD {
        return None;
    }
    bytes_dimensions(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?,
    )
}

/// Cell size a picture of `dims` pixels needs inside `available` cells,
/// preserving the aspect ratio and shrinking only (`Resize::Fit` semantics).
/// Rounding may differ from ratatui-image by one cell; the result is handed to
/// `SlicedProtocol::new_with_resize`, so the reserved rows and the drawing
/// always agree.
fn fit_size(dims: (u32, u32), font: FontSize, available: Size) -> Size {
    let (width, height) = dims;
    let (font_w, font_h) = (u64::from(font.width.max(1)), u64::from(font.height.max(1)));
    let target_w = u64::from(available.width.max(1)) * font_w;
    let target_h = u64::from(available.height.max(1)) * font_h;
    let (mut pixels_w, mut pixels_h) = (u64::from(width.max(1)), u64::from(height.max(1)));
    if pixels_w > target_w || pixels_h > target_h {
        let scale = (target_w as f64 / pixels_w as f64).min(target_h as f64 / pixels_h as f64);
        pixels_w = ((pixels_w as f64 * scale).round() as u64).max(1);
        pixels_h = ((pixels_h as f64 * scale).round() as u64).max(1);
    }
    let cells_w = pixels_w.div_ceil(font_w).max(1) as u32;
    let cells_h = pixels_h.div_ceil(font_h).max(1) as u32;
    Size::new(
        cells_w.min(u32::from(u16::MAX)) as u16,
        cells_h.min(u32::from(u16::MAX)) as u16,
    )
}

/// Image syntax line parsing: the trimmed line must match exactly
/// `^!\[(.*?)\]\((.+?)\)$`, so only a standalone image line is recognized.
fn parse_image_line(line: &str) -> Option<(&str, &str)> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^!\[(.*?)\]\((.+?)\)$").unwrap());
    let caps = re.captures(line.trim())?;
    Some((caps.get(1)?.as_str(), caps.get(2)?.as_str()))
}

/// Tracks ``` and ~~~ fenced code blocks so image syntax inside them stays text.
#[derive(Default)]
struct Fence {
    open: Option<(char, usize)>,
}

impl Fence {
    /// Feed one line; returns `true` when it belongs to a fenced code block
    /// (the opening and closing fence lines included).
    fn feed(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start();
        let Some(marker) = trimmed.chars().next().filter(|c| *c == '`' || *c == '~') else {
            return self.open.is_some();
        };
        let count = trimmed.chars().take_while(|c| *c == marker).count();
        if count < 3 {
            return self.open.is_some();
        }
        match self.open {
            None => {
                self.open = Some((marker, count));
                true
            }
            Some((open_marker, open_count)) => {
                // A closing fence uses the same character and is at least as long.
                if marker == open_marker && count >= open_count {
                    self.open = None;
                }
                true
            }
        }
    }
}

/// Standalone image line, unless it sits inside a fenced code block.
fn image_target<'l>(line: &'l str, fence: &mut Fence) -> Option<(&'l str, &'l str)> {
    let fenced = fence.feed(line);
    if fenced {
        return None;
    }
    parse_image_line(line)
}

/// `$XDG_DATA_HOME/cfait/media`, defaulting to `~/.local/share/cfait/media`.
fn media_dir() -> Option<PathBuf> {
    match std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join("cfait").join("media")),
        None => Some(
            PathBuf::from(std::env::var_os("HOME")?)
                .join(".local")
                .join("share")
                .join("cfait")
                .join("media"),
        ),
    }
}

/// Map an image target to its source; `None` when v1 does not allow it.
fn resolve_target(target: &str, media: &HashMap<String, MediaPayload>) -> Option<ImageKey> {
    let target = target.trim();
    if let Some(id) = target.strip_prefix("cfait-media://") {
        return media
            .contains_key(id)
            .then(|| ImageKey::Media(id.to_string()));
    }
    if target.contains("://") {
        // Remote URLs are never fetched.
        return None;
    }
    resolve_media_file(target, &media_dir()?).map(ImageKey::File)
}

/// Only files inside `media_dir` are readable. The target is canonicalized
/// (resolving symlinks and `..`) and must stay below the canonicalized
/// directory; `~/` is expanded first, relative paths are refused.
fn resolve_media_file(target: &str, media_dir: &Path) -> Option<PathBuf> {
    let path = if let Some(rest) = target.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else {
        let path = Path::new(target);
        if !path.is_absolute() {
            return None;
        }
        path.to_path_buf()
    };
    let dir = media_dir.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    (path.starts_with(&dir) && path.is_file()).then_some(path)
}

/// Screen rows one logical line occupies after wrapping (at least 1).
/// ratatui wraps each logical line on its own, so measuring line by line
/// matches the whole-paragraph render.
fn wrap_height(line: &Line<'_>, width: u16) -> u16 {
    Paragraph::new(Text::from(line.clone()))
        .wrap(Wrap { trim: true })
        .line_count(width.max(1))
        .max(1) as u16
}

/// Split the description into text and image blocks: text blocks are rendered
/// as markdown, image blocks reserve as many empty rows as the picture needs.
///
/// `header` lines are prepended to the body (calendar bar, separator, blank
/// line) and the returned heights cover them, so the caller does not have to
/// re-measure anything per frame.
pub fn compose<'a>(
    md: &'a str,
    width: u16,
    show_images: bool,
    media: &HashMap<String, MediaPayload>,
    header: Vec<Line<'a>>,
    cache: &mut ImageCache,
) -> (Text<'a>, Vec<ImageSlot>, Vec<u16>) {
    let mut lines: Vec<Line<'a>> = Vec::new();
    let mut slots: Vec<ImageSlot> = Vec::new();
    let mut fence = Fence::default();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // Byte offset where the pending text block starts.
    let mut text_start = 0usize;
    let mut offset = 0usize;

    for raw in md.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let next = offset + raw.len();
        raw.hash(&mut hasher);

        if let Some((alt, target)) = image_target(line, &mut fence) {
            if offset > text_start {
                lines.extend(render_markdown(&md[text_start..offset], width).lines);
            }
            // Only accepted sources get a picture; everything else stays text.
            let resolved = show_images
                .then(|| resolve_target(target, media))
                .flatten()
                .and_then(|key| {
                    // Rows come from the header dimensions only; the picture is
                    // decoded later, and only if it scrolls into view.
                    let size = cache.layout_size(&key, media, width)?;
                    Some((key, size))
                });
            match resolved {
                Some((key, size)) => {
                    let rows = size.height.max(1);
                    slots.push(ImageSlot {
                        line: header.len() + lines.len(),
                        rows,
                        key,
                        size,
                        width,
                    });
                    for _ in 0..rows {
                        lines.push(Line::from(""));
                    }
                }
                None => lines.push(Line::from(
                    rust_i18n::t!("image_placeholder", alt = alt).to_string(),
                )),
            }
            text_start = next;
        }
        offset = next;
    }

    if md.len() > text_start {
        lines.extend(render_markdown(&md[text_start..], width).lines);
    }

    let header_len = header.len();
    let header_heights: Vec<u16> = header.iter().map(|line| wrap_height(line, width)).collect();

    let key = BodyKey {
        hash: hasher.finish(),
        width,
        show_images,
        header_len,
        images: slots.len(),
        rows: slots.iter().map(|slot| slot.rows as usize).sum(),
    };

    // Re-measuring every line (unicode width + wrapping) on each frame is the
    // expensive part of this module, so the heights are memoized.
    let fresh = cache.body.as_ref().is_some_and(|body| body.key == key);
    let (slots, body_heights) = if fresh {
        let body = cache.body.as_ref().expect("layout checked just above");
        (body.slots.clone(), body.heights.clone())
    } else {
        let heights: Vec<u16> = lines.iter().map(|line| wrap_height(line, width)).collect();
        cache.body = Some(BodyLayout {
            key,
            slots: slots.clone(),
            heights: heights.clone(),
        });
        (slots, heights)
    };

    let mut heights = header_heights;
    heights.extend(body_heights);

    let mut all = header;
    all.append(&mut lines);
    (Text::from(all), slots, heights)
}

/// Draw the pictures on top of the text, so a partially visible image shows
/// the rows that are on screen.
/// `heights` is the wrapped height of every logical line, used to convert a
/// logical line index into a screen row.
pub fn render(
    f: &mut Frame,
    area: Rect,
    scroll: u16,
    slots: &[ImageSlot],
    heights: &[u16],
    media: &HashMap<String, MediaPayload>,
    cache: &mut ImageCache,
) {
    if slots.is_empty() || area.width < 4 || area.height < 3 {
        return;
    }
    // Inner panel area (borders removed); image coordinates are relative to it.
    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // Logical line index -> screen row offset after wrapping.
    let mut prefix = Vec::with_capacity(heights.len() + 1);
    prefix.push(0u32);
    for height in heights {
        let last = *prefix.last().unwrap();
        prefix.push(last + *height as u32);
    }

    for slot in slots {
        let Some(base) = prefix.get(slot.line) else {
            continue;
        };
        // Offset of the image's first row from the top of the inner area (may
        // be negative when the top of the image scrolled out of view).
        let y = *base as i32 - scroll as i32;
        if y >= inner.height as i32 || y + slot.rows as i32 <= 0 {
            continue;
        }
        // Decoding happens here, not during layout: off-screen images cost
        // nothing but their reserved rows.
        let Some(protocol) = cache.protocol(&slot.key, slot.size, slot.width, media) else {
            continue;
        };
        let position = SignedPosition {
            x: 0,
            y: y.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
        };
        f.render_widget(SlicedImage::new(protocol, position), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::collections::HashMap;
    use std::fs;

    /// A cache with a picker that needs no terminal (halfblocks protocol).
    fn cache_with_picker() -> ImageCache {
        ImageCache {
            picker: Some(Picker::halfblocks()),
            ..Default::default()
        }
    }

    /// `data:` URI holding a tiny valid PNG.
    fn tiny_png_data_uri() -> String {
        let image = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode png");
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        format!("data:image/png;base64,{encoded}")
    }

    fn media_with_png() -> HashMap<String, MediaPayload> {
        let mut media = HashMap::new();
        media.insert("abc".to_string(), MediaPayload::Inline(tiny_png_data_uri()));
        media
    }

    fn text_of(text: &Text<'_>) -> String {
        text.lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn image_line_must_be_the_whole_line() {
        assert_eq!(parse_image_line("![a](b.png)"), Some(("a", "b.png")));
        assert_eq!(
            parse_image_line("  ![a](cfait-media://abc)  "),
            Some(("a", "cfait-media://abc"))
        );
        // Inline mixed with text: not an image line.
        assert_eq!(parse_image_line("see ![a](b.png) here"), None);
        assert_eq!(parse_image_line("![a](b.png) here"), None);
        assert_eq!(parse_image_line("text ![a](b.png)"), None);
        assert_eq!(parse_image_line("![a] only"), None);
        assert_eq!(parse_image_line("![a]()"), None);
        assert_eq!(parse_image_line(""), None);
    }

    #[test]
    fn image_lines_inside_fences_stay_text() {
        let mut fence = Fence::default();
        let mut targets = Vec::new();
        for line in [
            "```rust",
            "![a](cfait-media://abc)",
            "```",
            "![b](cfait-media://def)",
            "  ~~~",
            "![c](cfait-media://ghi)",
            "  ~~~",
            "![d](cfait-media://jkl)",
        ] {
            targets.push(image_target(line, &mut fence));
        }
        assert!(targets[0].is_none());
        assert!(targets[1].is_none(), "fenced image line must stay text");
        assert!(targets[2].is_none());
        assert_eq!(targets[3], Some(("b", "cfait-media://def")));
        assert!(targets[4].is_none());
        assert!(targets[5].is_none(), "indented ~~~ fence must be tracked");
        assert!(targets[6].is_none());
        assert_eq!(targets[7], Some(("d", "cfait-media://jkl")));
    }

    #[test]
    fn media_file_must_stay_inside_the_media_dir() {
        let root = std::env::temp_dir().join(format!("cfait-images-{}", std::process::id()));
        let media = root.join("media");
        fs::create_dir_all(&media).expect("create media dir");
        let inside = media.join("inside.png");
        fs::write(&inside, b"png").expect("write inside");
        let outside = root.join("outside.png");
        fs::write(&outside, b"png").expect("write outside");

        assert!(resolve_media_file(inside.to_str().unwrap(), &media).is_some());
        assert!(
            resolve_media_file(outside.to_str().unwrap(), &media).is_none(),
            "a file outside the media directory must be refused"
        );
        assert!(
            resolve_media_file("inside.png", &media).is_none(),
            "relative paths must be refused"
        );
        assert!(
            resolve_media_file("/etc/hostname", &media).is_none(),
            "arbitrary absolute paths must be refused"
        );

        let link = media.join("escape.png");
        if std::os::unix::fs::symlink(&outside, &link).is_ok() {
            assert!(
                resolve_media_file(link.to_str().unwrap(), &media).is_none(),
                "a symlink escaping the media directory must be refused"
            );
        }

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn compose_splits_text_and_image_blocks() {
        let md = "first line\n\n![shot](cfait-media://abc)\n\ntail line\n";
        let media = media_with_png();
        let mut cache = cache_with_picker();
        let header = vec![Line::from("calendar"), Line::from(""), Line::from("")];
        let (text, slots, heights) = compose(md, 40, true, &media, header, &mut cache);

        assert_eq!(heights.len(), text.lines.len(), "one height per line");
        assert_eq!(slots.len(), 1);
        let slot = &slots[0];
        assert!(slot.rows >= 1);
        assert!(slot.line >= 3, "the image sits below the header");
        let before: String = text.lines[..slot.line]
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let after: String = text.lines[slot.line + slot.rows as usize..]
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(before.contains("first line"));
        assert!(after.contains("tail line"));
        assert!(
            text.lines[slot.line..slot.line + slot.rows as usize]
                .iter()
                .all(|line| line.to_string().is_empty()),
            "reserved rows are blank"
        );
        assert!(!text_of(&text).contains("cfait-media://"));
    }

    #[test]
    fn compose_without_images_falls_back_to_placeholders() {
        let md = "first line\n\n![shot](cfait-media://abc)\n\ntail line\n";
        let media = media_with_png();
        let mut cache = cache_with_picker();
        let (text, slots, heights) = compose(md, 40, false, &media, Vec::new(), &mut cache);

        assert!(slots.is_empty(), "show_images = false reserves no rows");
        assert_eq!(heights.len(), text.lines.len());
        let body = text_of(&text);
        assert!(body.contains("shot"), "placeholder keeps the alt text");
        assert!(!body.contains("cfait-media://"));
    }

    #[test]
    fn compose_rejects_sources_outside_the_media_dir() {
        let md = "![passwd](/etc/hostname)\n\n![shot](cfait-media://missing)\n";
        let mut cache = cache_with_picker();
        let (text, slots, _) = compose(md, 40, true, &HashMap::new(), Vec::new(), &mut cache);

        assert!(slots.is_empty(), "no image may be drawn");
        let body = text_of(&text);
        assert!(body.contains("passwd"));
        assert!(body.contains("shot"));
    }

    #[test]
    fn compose_reserves_rows_without_decoding() {
        let media = media_with_png();
        let mut cache = cache_with_picker();
        let (_, slots, heights) = compose(
            "![a](cfait-media://abc)\n",
            40,
            true,
            &media,
            Vec::new(),
            &mut cache,
        );

        assert_eq!(slots.len(), 1);
        assert_eq!(heights.len(), slots[0].rows as usize);
        assert!(
            cache.entries.is_empty(),
            "layout must not decode the picture"
        );
    }

    #[test]
    fn failed_entries_are_not_retried() {
        let media = HashMap::new();
        let mut cache = cache_with_picker();
        let key = ImageKey::Media("missing".to_string());
        let size = Size::new(10, 5);
        assert!(cache.protocol(&key, size, 40, &media).is_none());
        assert!(matches!(cache.entries.get(&key), Some(Entry::Failed)));
        // Second call hits the negative cache and stays `Failed`.
        assert!(cache.protocol(&key, size, 40, &media).is_none());
        assert_eq!(cache.order.len(), 1);
    }

    #[test]
    fn protocol_cache_is_bounded_by_lru() {
        let media = media_with_png();
        let mut cache = cache_with_picker();
        let size = Size::new(10, 5);
        for i in 0..(MAX_CACHED_IMAGES + 4) {
            let key = ImageKey::Media(format!("k{i}"));
            // Unknown keys fail, but they still occupy a cache slot.
            let _ = cache.protocol(&key, size, 40, &media);
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_IMAGES);
        assert_eq!(cache.order.len(), MAX_CACHED_IMAGES);
        assert!(
            !cache
                .entries
                .contains_key(&ImageKey::Media("k0".to_string()))
        );
    }
}
