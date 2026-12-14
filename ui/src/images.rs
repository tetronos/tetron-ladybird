//! Page pictures as Kitty images over the cell grid.
//!
//! The page stays cells (text as characters); each picture the page reports
//! (img, video, canvas, svg; `tetron_ui_page_media`) is cropped from the high
//! resolution frame at whole cells and shown as a Kitty image exactly over
//! those cells. The crop is what the page painted there, so captions and
//! overlays the page draws over a picture are in it too.
//!
//! Each render compares what should show with what shows: an image whose
//! pixels and cells are unchanged costs nothing, one that only moved
//! (scrolling) is placed again without pixel data, one whose pixels changed
//! (video, animation, a crop at the page edge) is sent again, at most
//! `max_fps` times a second.
//!
//! Data cap: changing pictures may send at most `budget` bytes a second. Over
//! it, they are sent at a lower resolution, in small steps (the terminal scales them up to the
//! same cells), and frames are dropped while far over it. A picture that stops
//! changing (a paused video) is sent again at full resolution.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use crate::output::kitty;
use crate::screen::Frame;

/// A picture on the page, page device pixels (the frame's).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaRect {
    /// Stable per element for the life of a document.
    pub id: u32,
    pub kind: u32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// MediaRect::kind values (tetron_media_kind).
pub const MEDIA_IMAGE: u32 = 0;
pub const MEDIA_VIDEO: u32 = 1;
pub const MEDIA_CANVAS: u32 = 2;
pub const MEDIA_SVG: u32 = 3;
/// An iframe: its whole box, since the page can not look inside other sites.
pub const MEDIA_FRAME: u32 = 4;
/// A small picture or CSS-drawn icon: transparent outside its own box, so it
/// does not hide the text sharing its cells.
pub const MEDIA_ICON: u32 = 5;

/// A block of cells: column, row (terminal), columns, rows.
pub type CellRect = (u32, u32, u32, u32);

/// Where the page is on the terminal and how big a cell is in frame pixels.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub top: u32,
    pub rows: u32,
    pub cols: u32,
    pub cell_w: u32,
    pub cell_h: u32,
    /// The terminal's cell in its own pixels (0 = unknown): pictures are sent
    /// at exactly this size, so the terminal draws them without scaling.
    pub out_w: u32,
    pub out_h: u32,
}

impl Area {
    /// Pixel size a picture over `at` is sent at.
    fn sent_size(&self, at: CellRect, w: u32, h: u32) -> (u32, u32) {
        if self.out_w == 0 || self.out_h == 0 {
            return (w, h);
        }
        (at.2 * self.out_w, at.3 * self.out_h)
    }
}

/// `rgb` (`w` x `h`) resized to `w2` x `h2`, nearest pixel. Keeps repeated
/// rows and columns exact (a video painted larger than its own size has many),
/// which zlib packs far better than blended ones, and costs a copy.
pub fn resample(rgb: &[u8], w: u32, h: u32, w2: u32, h2: u32) -> Vec<u8> {
    if (w, h) == (w2, h2) || w == 0 || h == 0 || w2 == 0 || h2 == 0 {
        return rgb.to_vec();
    }
    let (w, w2) = (w as usize, w2 as usize);
    let xs: Vec<usize> = (0..w2).map(|x| ((2 * x + 1) * w / (2 * w2)).min(w - 1) * 3).collect();
    let mut out = Vec::with_capacity(w2 * h2 as usize * 3);
    let mut last: Option<usize> = None;
    for y in 0..h2 as usize {
        let sy = ((2 * y + 1) * h as usize / (2 * h2 as usize)).min(h as usize - 1);
        if last == Some(sy) {
            // Same source row: copy the row just made.
            let start = out.len() - w2 * 3;
            out.extend_from_within(start..start + w2 * 3);
            continue;
        }
        last = Some(sy);
        let row = &rgb[sy * w * 3..(sy + 1) * w * 3];
        for &x in &xs {
            out.extend_from_slice(&row[x..x + 3]);
        }
    }
    out
}

/// At most this many pictures at once, so a page of thumbnails can not flood
/// the terminal; the rest stay cells.
const MAX_IMAGES: usize = 96;

/// Kitty image ids start here, clear of small ids other programs pick.
const ID_BASE: u32 = 0x5445_0000;

/// Resolution levels under the data cap: level n is sent at
/// 2^(-(n-1)/STEPS) of the cell resolution in each direction, so each step
/// is about 16% narrower (30% fewer pixels). Small steps: a video a little
/// over the cap loses a little sharpness, not half of it.
const STEPS: f64 = 4.0;

/// Lowest resolution under the data cap: 1/8 of the cell resolution.
const MAX_LEVEL: u32 = 13;

/// Bytes of one level up over this level's bytes (the pixel ratio of a step).
const UP_COST: f64 = 1.4143;

/// Linear size factor of `level` (1 = full).
fn level_scale(level: u32) -> f64 {
    0.5f64.powf(level.saturating_sub(1) as f64 / STEPS)
}

/// A picture sent below full resolution is sent again at full once it has
/// been still this long.
const SHARPEN_AFTER: Duration = Duration::from_millis(400);

struct Shown {
    image: u32,
    at: CellRect,
    hash: u64,
    sent: Instant,
    /// Resolution divisor it was sent at (1 = full).
    level: u32,
    /// Token bucket for changing pixels: max_fps tokens a second, at most
    /// BURST saved, one per send. Frames come unevenly (16 ms, then 50 ms);
    /// a fixed minimum gap dropped the early one of each pair.
    tokens: f64,
    tick: Instant,
}

/// Sends a changing picture may save up.
const BURST: f64 = 2.0;

pub struct Images {
    shown: HashMap<u32, Shown>,
    pub max_fps: u32,
    /// Bytes a second for changing pictures; 0 = no cap.
    pub budget: usize,
    /// Bytes sent for changing pictures in the last second.
    window: VecDeque<(Instant, usize)>,
    /// Resolution divisor for changing pictures, and when it last changed.
    level: u32,
    level_at: Instant,
    /// TETRON_TRACE: counters logged once a second.
    stats: Option<Stats>,
    /// Frame::seq of the last update.
    seq: u64,
}

/// Per-second picture counters (TETRON_TRACE): renders, pictures sent with
/// pixels, placed again without pixels, bytes written, time spent in update.
#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    renders: u32,
    sent: u32,
    placed: u32,
    bytes: usize,
    busy: Duration,
    /// Size and resolution level of the last picture sent.
    last: (u32, u32, u32),
}

impl Stats {
    fn log(&mut self, now: Instant) {
        let since = *self.since.get_or_insert(now);
        let span = now.duration_since(since);
        if span < Duration::from_secs(1) {
            return;
        }
        let secs = span.as_secs_f64();
        crate::utils::log::write(
            "STATS",
            file!(),
            line!(),
            &format!(
                "images/s: renders {:.1} sent {:.1} placed {:.1} KB {:.0} update-ms {:.0} last {}x{} level {}",
                self.renders as f64 / secs,
                self.sent as f64 / secs,
                self.placed as f64 / secs,
                self.bytes as f64 / 1024.0 / secs,
                self.busy.as_secs_f64() * 1000.0 / secs,
                self.last.0,
                self.last.1,
                self.last.2
            ),
        );
        *self = Stats { since: Some(now), last: self.last, ..Default::default() };
    }
}

impl Default for Images {
    fn default() -> Self {
        Images {
            shown: HashMap::new(),
            max_fps: 30,
            budget: 40_000_000,
            window: VecDeque::new(),
            level: 1,
            level_at: Instant::now(),
            stats: std::env::var_os("TETRON_TRACE").map(|_| Stats::default()),
            seq: 0,
        }
    }
}

/// `rgb` (`w` x `h`) scaled down to `level` (see [`level_scale`]), nearest
/// pixel: a copy, cheap enough per video frame, and the terminal scales it
/// up again anyway.
pub fn shrink(rgb: &[u8], w: u32, h: u32, level: u32) -> (Vec<u8>, u32, u32) {
    if level <= 1 || w == 0 || h == 0 {
        return (rgb.to_vec(), w, h);
    }
    let k = level_scale(level);
    let (w2, h2) = (((w as f64 * k).round() as u32).clamp(1, w), ((h as f64 * k).round() as u32).clamp(1, h));
    (resample(rgb, w, h, w2, h2), w2, h2)
}

/// Send `rgb` (`w` x `h`, to cover cells `at`) as image `image`. An icon
/// goes as RGBA, transparent outside its box.
fn send(out: &mut Vec<u8>, image: u32, rgb: &[u8], w: u32, h: u32, at: CellRect, rect: &MediaRect, area: &Area) {
    if rect.kind != MEDIA_ICON {
        kitty::transmit(out, image, rgb, w, h, at.0, at.1, at.2, at.3);
        return;
    }
    // The box in the sent image's pixels: from page pixels, relative to the
    // cells' top left corner, scaled to the image's size.
    let span = |start: i32, len: i32, origin: u32, cells: u32, size: u32| {
        let full = (cells.max(1)) as i64;
        let from = (start as i64 - origin as i64) * size as i64 / full;
        let to = ((start + len) as i64 - origin as i64) * size as i64 / full;
        from.max(0)..to.min(size as i64)
    };
    let xs = span(rect.x, rect.w, at.0 * area.cell_w, at.2 * area.cell_w, w);
    let ys = span(rect.y, rect.h, (at.1 - area.top) * area.cell_h, at.3 * area.cell_h, h);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        let (x, y) = (i as i64 % w as i64, i as i64 / w as i64);
        rgba.extend_from_slice(px);
        rgba.push(if xs.contains(&x) && ys.contains(&y) { 255 } else { 0 });
    }
    kitty::transmit(out, image, &rgba, w, h, at.0, at.1, at.2, at.3);
}

/// `a` lies inside `b` and is smaller.
fn inside(a: CellRect, b: CellRect) -> bool {
    a != b && a.0 >= b.0 && a.1 >= b.1 && a.0 + a.2 <= b.0 + b.2 && a.1 + a.3 <= b.1 + b.3
}

fn overlaps(a: CellRect, b: CellRect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// The cells a picture covers, rounded out to whole cells and clipped to the
/// page area; None when less than 2 x 1 cells stay.
pub fn cells_of(rect: &MediaRect, area: &Area) -> Option<CellRect> {
    let (cw, ch) = (area.cell_w as i32, area.cell_h as i32);
    if rect.w <= 0 || rect.h <= 0 {
        return None;
    }
    let c0 = rect.x.div_euclid(cw).max(0);
    let r0 = rect.y.div_euclid(ch).max(0);
    let c1 = ((rect.x + rect.w + cw - 1).div_euclid(cw)).min(area.cols as i32);
    let r1 = ((rect.y + rect.h + ch - 1).div_euclid(ch)).min(area.rows as i32);
    let min_cols = if rect.kind == MEDIA_ICON { 1 } else { 2 };
    if c1 - c0 < min_cols || r1 - r0 < 1 {
        return None;
    }
    Some((c0 as u32, area.top + r0 as u32, (c1 - c0) as u32, (r1 - r0) as u32))
}

/// RGB pixels of a block of cells from a BGRA frame, and their hash (FNV-1a).
/// Pixels past the frame (a frame from before a resize) are white.
pub fn crop(frame: &Frame, at: CellRect, area: &Area) -> (Vec<u8>, u32, u32, u64) {
    let (w, h) = (at.2 * area.cell_w, at.3 * area.cell_h);
    let (x0, y0) = (at.0 * area.cell_w, (at.1 - area.top) * area.cell_h);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    // Whole rows at a time; the hash takes a pixel per step (FNV-1a on words).
    let inside_w = frame.width.saturating_sub(x0).min(w);
    for y in y0..y0 + h {
        let inside = if y < frame.height { inside_w } else { 0 };
        if inside > 0 {
            let i = ((y * frame.width + x0) * 4) as usize;
            for px in frame.pixels[i..i + inside as usize * 4].chunks_exact(4) {
                let word = u32::from_le_bytes([px[0], px[1], px[2], px[3]]) & 0x00ff_ffff;
                hash = (hash ^ word as u64).wrapping_mul(0x100_0000_01b3);
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        for _ in inside..w {
            hash = (hash ^ 0x00ff_ffff).wrapping_mul(0x100_0000_01b3);
            rgb.extend_from_slice(&[255, 255, 255]);
        }
    }
    (rgb, w, h, hash)
}

impl Images {
    /// Bring the terminal's images in line with `media` on `frame`, writing
    /// the commands to `out`. Pictures that overlap a block in `covers` (a
    /// menu the UI draws over the page) are not shown.
    pub fn update(&mut self, out: &mut Vec<u8>, frame: &Frame, media: &[MediaRect], area: &Area, covers: &[CellRect]) {
        let now = Instant::now();
        let start = out.len();
        let fps = self.max_fps.max(1) as f64;
        let mut wanted: HashSet<u32> = HashSet::new();
        let mut taken: HashSet<CellRect> = HashSet::new();
        // A picture inside another (a player's control icons over its video)
        // is in the outer one's crop already: sent alone it would go again
        // with every video frame, since its crop holds video pixels too.
        let boxes: Vec<Option<CellRect>> = media.iter().map(|r| cells_of(r, area)).collect();
        for (n, rect) in media.iter().enumerate() {
            if wanted.len() >= MAX_IMAGES {
                break;
            }
            let Some(at) = boxes[n] else { continue };
            if boxes.iter().flatten().any(|&b| inside(at, b)) {
                continue;
            }
            // The same box twice (a picture and its img): once.
            if covers.iter().any(|&c| overlaps(c, at)) || !taken.insert(at) || wanted.contains(&rect.id) {
                continue;
            }
            wanted.insert(rect.id);
            let image = ID_BASE + rect.id % 0xffff;
            let prev = self.shown.get(&rect.id).map(|s| (s.at, s.hash, s.sent, s.level));
            let mut tokens = self.shown.get(&rect.id).map_or(1.0, |s| (s.tokens + now.duration_since(s.tick).as_secs_f64() * fps).min(BURST));
            // Changing pixels (video) wait for a token; the old picture stays
            // until then, and the next render picks the newest frame.
            // A render without a new frame (text, media list) changes no
            // pixels; a picture below full resolution still waits to sharpen.
            if let Some((was, _, _, level)) = prev {
                let same_frame = frame.seq == self.seq && level == 1;
                if was == at && (same_frame || tokens < 1.0) {
                    continue;
                }
            }
            let (rgb, w, h, hash) = crop(frame, at, area);
            let (sent, level) = match prev {
                Some((was, old, sent, level)) if old == hash && was == at => {
                    if level == 1 || now.duration_since(sent) < SHARPEN_AFTER {
                        continue;
                    }
                    let (w2, h2) = area.sent_size(at, w, h);
                    let rgb = resample(&rgb, w, h, w2, h2);
                    send(out, image, &rgb, w2, h2, at, rect, area);
                    if let Some(st) = &mut self.stats { st.last = (w2, h2, 1) }
                    self.tally(true);
                    (now, 1)
                }
                Some((_, old, sent, level)) if old == hash => {
                    kitty::place(out, image, at.0, at.1, at.2, at.3);
                    self.tally(false);
                    (sent, level)
                }
                Some(_) => {
                    let Some(level) = self.change_level(now) else { continue };
                    let (w1, h1) = area.sent_size(at, w, h);
                    let rgb = resample(&rgb, w, h, w1, h1);
                    let (small, w2, h2) = shrink(&rgb, w1, h1, level);
                    let before = out.len();
                    send(out, image, &small, w2, h2, at, rect, area);
                    if let Some(st) = &mut self.stats { st.last = (w2, h2, level) }
                    self.window.push_back((now, out.len() - before));
                    self.tally(true);
                    tokens -= 1.0;
                    (now, level)
                }
                None => {
                    let (w2, h2) = area.sent_size(at, w, h);
                    let rgb = resample(&rgb, w, h, w2, h2);
                    send(out, image, &rgb, w2, h2, at, rect, area);
                    if let Some(st) = &mut self.stats { st.last = (w2, h2, 1) }
                    self.tally(true);
                    (now, 1)
                }
            };
            self.shown.insert(rect.id, Shown { image, at, hash, sent, level, tokens, tick: now });
        }
        let gone: Vec<u32> = self.shown.keys().filter(|id| !wanted.contains(id)).copied().collect();
        for id in gone {
            if let Some(s) = self.shown.remove(&id) {
                kitty::delete(out, s.image);
            }
        }
        self.seq = frame.seq;
        if let Some(stats) = &mut self.stats {
            stats.renders += 1;
            stats.bytes += out.len() - start;
            let end = Instant::now();
            stats.busy += end.duration_since(now);
            stats.log(end);
        }
    }

    fn tally(&mut self, sent: bool) {
        if let Some(stats) = &mut self.stats {
            if sent {
                stats.sent += 1;
            } else {
                stats.placed += 1;
            }
        }
    }

    /// The resolution divisor for the next changing picture under the data
    /// cap, or None to drop this frame (far over the cap).
    fn change_level(&mut self, now: Instant) -> Option<u32> {
        if self.budget == 0 {
            return Some(1);
        }
        while self.window.front().is_some_and(|&(t, _)| now.duration_since(t) > Duration::from_secs(1)) {
            self.window.pop_front();
        }
        let total: usize = self.window.iter().map(|&(_, n)| n).sum();
        let since = now.duration_since(self.level_at);
        if total > self.budget && self.level < MAX_LEVEL && since >= Duration::from_millis(250) {
            self.level += 1;
            self.level_at = now;
        } else if self.level > 1 && since >= Duration::from_secs(1) && total as f64 * UP_COST < self.budget as f64 * 0.9 {
            // Up when one level more still fits under the cap with a margin.
            self.level -= 1;
            self.level_at = now;
        }
        (total <= self.budget * 2).then_some(self.level)
    }

    /// Remove every image (navigation, tab change, mode change).
    pub fn clear(&mut self, out: &mut Vec<u8>) {
        for (_, s) in self.shown.drain() {
            kitty::delete(out, s.image);
        }
    }

    /// The terminal dropped its images (a clear screen): forget them.
    pub fn forget(&mut self) {
        self.shown.clear();
    }

    pub fn count(&self) -> usize {
        self.shown.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Area {
        Area { top: 2, rows: 10, cols: 20, cell_w: 4, cell_h: 8, out_w: 0, out_h: 0 }
    }

    fn frame(color: u8) -> Frame {
        Frame { width: 80, height: 80, pixels: vec![color; 80 * 80 * 4], seq: color as u64 }
    }

    fn rect(id: u32, x: i32, y: i32, w: i32, h: i32) -> MediaRect {
        MediaRect { id, kind: MEDIA_IMAGE, x, y, w, h }
    }

    #[test]
    fn cells_round_out_and_clip() {
        let a = area();
        assert_eq!(cells_of(&rect(1, 5, 9, 10, 10), &a), Some((1, 3, 3, 2)));
        assert_eq!(cells_of(&rect(1, -8, -16, 20, 24), &a), Some((0, 2, 3, 1)));
        assert_eq!(cells_of(&rect(1, 0, 0, 3, 3), &a), None, "smaller than 2 x 1 cells");
        assert_eq!(cells_of(&rect(1, 0, 200, 40, 40), &a), None, "below the page");
    }

    #[test]
    fn crop_is_rgb_at_the_cells() {
        let a = area();
        let mut f = frame(0);
        // Pixel (4, 8) blue in BGRA.
        let i = (8 * 80 + 4) * 4;
        f.pixels[i] = 255;
        let (rgb, w, h, _) = crop(&f, (1, 3, 2, 1), &a);
        assert_eq!((w, h), (8, 8));
        assert_eq!(&rgb[0..3], &[0, 0, 255]);
    }

    #[test]
    fn send_once_move_without_data_delete_when_gone() {
        let a = area();
        let f = frame(100);
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &f, &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("a=T"));

        out.clear();
        images.update(&mut out, &f, &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(out.is_empty(), "unchanged: nothing sent");

        // Scrolled one row: same pixels (flat frame), placed again.
        out.clear();
        images.max_fps = 1000;
        images.update(&mut out, &f, &[rect(1, 0, 8, 16, 16)], &a, &[]);
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(text.contains("a=p") && !text.contains("a=T"), "{text:?}");

        out.clear();
        images.update(&mut out, &f, &[], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("a=d,d=I"));
        assert_eq!(images.count(), 0);
    }

    #[test]
    fn a_picture_inside_another_is_not_sent_alone() {
        let a = area();
        let mut images = Images::default();
        let mut out = Vec::new();
        // An icon (1 x 1 cells after rounding: 8 x 8 px) inside a video.
        let icon = rect(2, 8, 16, 8, 8);
        let video = MediaRect { kind: MEDIA_VIDEO, ..rect(1, 0, 0, 40, 40) };
        images.update(&mut out, &frame(1), &[video, icon], &a, &[]);
        assert_eq!(images.count(), 1);
        assert!(images.shown.contains_key(&1));
    }

    #[test]
    fn covered_pictures_are_hidden() {
        let a = area();
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[(2, 3, 5, 5)]);
        assert!(out.is_empty());
    }

    #[test]
    fn changing_pixels_are_rate_limited() {
        let a = area();
        let mut images = Images { max_fps: 1, ..Default::default() };
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        // One saved send goes at once (an early frame), then the bucket is empty.
        out.clear();
        images.update(&mut out, &frame(2), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(!out.is_empty(), "the saved send");
        out.clear();
        images.update(&mut out, &frame(3), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(out.is_empty(), "a new frame without a token waits");
    }

    #[test]
    fn uneven_frames_keep_the_average_rate() {
        // 30 fps arriving 16 ms, 50 ms, 16 ms, 50 ms...: all go under a 30 cap.
        let a = area();
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        let mut sent = 0;
        for (n, ms) in [16u64, 50, 16, 50, 16, 50, 16, 50].iter().enumerate() {
            let s = images.shown.get_mut(&1).unwrap();
            s.tick -= Duration::from_millis(*ms);
            out.clear();
            images.update(&mut out, &frame(n as u8 + 2), &[rect(1, 0, 0, 16, 16)], &a, &[]);
            sent += out.windows(3).any(|w| w == b"a=T") as u32;
        }
        assert_eq!(sent, 8);
    }

    #[test]
    fn a_30_fps_video_keeps_every_frame_under_the_30_fps_cap() {
        let a = area();
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        // The next frame came 30 ms later (jitter, under 1/30 s): still sent.
        let s = images.shown.get_mut(&1).unwrap();
        s.sent -= Duration::from_millis(30);
        s.tick -= Duration::from_millis(30);
        out.clear();
        images.update(&mut out, &frame(2), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("a=T"));
    }

    #[test]
    fn a_render_without_a_new_frame_sends_nothing() {
        let a = area();
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        images.shown.get_mut(&1).unwrap().sent -= Duration::from_secs(1);
        out.clear();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(out.is_empty());
    }

    #[test]
    fn resample_keeps_flat_colour_and_gives_the_asked_size() {
        let rgb = vec![90u8; 8 * 16 * 3];
        let down = resample(&rgb, 8, 16, 7, 14);
        assert_eq!(down.len(), 7 * 14 * 3);
        assert!(down.iter().all(|&v| v == 90));
        let up = resample(&rgb, 8, 16, 11, 20);
        assert_eq!(up.len(), 11 * 20 * 3);
        assert!(up.iter().all(|&v| v == 90));
        assert_eq!(resample(&rgb, 8, 16, 8, 16), rgb);
    }

    #[test]
    fn resample_nearest_picks_source_pixels() {
        // Black | white, 2 x 1 to 4 x 2: two of each, rows equal.
        let rgb = [0, 0, 0, 255, 255, 255];
        let out = resample(&rgb, 2, 1, 4, 2);
        assert_eq!(out[0..12], [0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255]);
        assert_eq!(out[0..12], out[12..24]);
    }

    #[test]
    fn pictures_go_out_at_the_terminals_cell_size() {
        let a = Area { out_w: 3, out_h: 6, ..area() };
        let mut images = Images::default();
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        // 4 x 2 cells of 4 x 8 frame pixels, sent as 4 x 2 cells of 3 x 6.
        assert!(String::from_utf8_lossy(&out).contains("s=12,v=12"), "{:?}", String::from_utf8_lossy(&out));
    }

    #[test]
    fn shrink_steps_down_in_small_steps() {
        let flat = [50u8; 16 * 16 * 3];
        assert_eq!(shrink(&flat, 16, 16, 1).1, 16);
        // One step: 16 x 16 to 13 x 13, a flat colour stays flat.
        let (out, w, h) = shrink(&flat, 16, 16, 2);
        assert_eq!((w, h, out.len()), (13, 13, 13 * 13 * 3));
        assert!(out.iter().all(|&v| v == 50));
        // Level 5 is half size, level 13 an eighth.
        assert_eq!(shrink(&flat, 16, 16, 5).1, 8);
        assert_eq!(shrink(&flat, 16, 16, MAX_LEVEL).1, 2);
    }

    #[test]
    fn over_the_cap_lowers_resolution_and_sharpens_when_still() {
        let a = area();
        let mut images = Images { max_fps: 1_000_000, budget: 10, ..Default::default() };
        images.level_at -= Duration::from_secs(2);
        let mut out = Vec::new();
        images.update(&mut out, &frame(1), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        // First change: under the cap (empty window), full resolution.
        out.clear();
        images.update(&mut out, &frame(2), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("s=16,v=16"));
        // Now over 10 bytes a second: dropped (far over), level raised.
        out.clear();
        images.update(&mut out, &frame(3), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(out.is_empty());
        assert_eq!(images.level, 2);
        // Under the cap again: sent one small step lower.
        images.window.clear();
        images.update(&mut out, &frame(4), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("s=13,v=13"));
        // Still for a while: full resolution again.
        out.clear();
        images.shown.get_mut(&1).unwrap().sent -= SHARPEN_AFTER;
        images.update(&mut out, &frame(4), &[rect(1, 0, 0, 16, 16)], &a, &[]);
        assert!(String::from_utf8_lossy(&out).contains("s=16,v=16"));
        assert_eq!(images.shown[&1].level, 1);
    }

    #[test]
    fn back_to_full_resolution_once_the_next_level_fits() {
        let mut images = Images { budget: 1000, level: 2, ..Default::default() };
        let now = Instant::now();
        images.level_at = now - Duration::from_secs(2);
        // 700 bytes a second: one level up is about 990, over 90% of the cap.
        images.window.push_back((now, 700));
        assert_eq!(images.change_level(now), Some(2));
        // 600: one level up is about 850, fits.
        images.window.clear();
        images.window.push_back((now, 600));
        assert_eq!(images.change_level(now), Some(1));
    }

    /// An icon in part of its cells: only its own box is opaque.
    #[test]
    fn an_icon_is_transparent_outside_its_box() {
        let (a, mut out) = (area(), Vec::new());
        let icon = MediaRect { id: 1, kind: MEDIA_ICON, x: 2, y: 0, w: 2, h: 8 };
        assert_eq!(cells_of(&icon, &a), Some((0, 2, 1, 1)), "one cell is enough");
        send(&mut out, 7, &[9u8; 4 * 8 * 3], 4, 8, (0, 2, 1, 1), &icon, &a);
        assert!(String::from_utf8_lossy(&out).contains("f=32"));
    }
}
