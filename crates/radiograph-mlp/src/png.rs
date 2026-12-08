//! The picture of a radiograph: the image in shades of grey with axes in
//! cm, a title and a grey scale, as an 8-bit greyscale PNG.
//!
//! It is drawn here, pixel by pixel, and packed with the zlib that reads
//! the ROOT files: no plotting library, no font file. The picture is for
//! looking at; the numbers are in the DICOM file.

use crate::font;
use crate::image::Radiograph;
use std::path::Path;

const WHITE: u8 = 255;
const BLACK: u8 = 0;
/// Screen pixels per font pixel: glyphs of 10 x 14.
const TEXT_SCALE: usize = 2;
const CHAR_ADVANCE: usize = (font::WIDTH + 1) * TEXT_SCALE;
const TEXT_HEIGHT: usize = font::HEIGHT * TEXT_SCALE;
const TICK: usize = 6;
const GAP: usize = 8;
const BAR_WIDTH: usize = 28;
/// Longest side of the image part of the picture when `png.scale` is 0.
const AUTO_SIZE: usize = 800;
/// A picture is at most this many screen pixels on a side.
const MAX_SIDE: usize = 16384;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// An 8-bit greyscale PNG of `width` x `height` pixels, rows from the top.
pub fn encode_gray(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    assert_eq!(pixels.len(), width * height, "one byte per pixel");
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    // 8 bits, greyscale, deflate, no filter method, not interlaced
    header.extend_from_slice(&[8, 0, 0, 0, 0]);

    // Every row starts with its filter type; 0 = the bytes as they are.
    let mut raw = Vec::with_capacity((width + 1) * height);
    for row in pixels.chunks_exact(width.max(1)) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &packed);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// A sheet of grey pixels to draw on. Drawing outside it does nothing.
struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Canvas {
        Canvas {
            width,
            height,
            pixels: vec![WHITE; width * height],
        }
    }

    fn rect(&mut self, x: i64, y: i64, w: usize, h: usize, grey: u8) {
        let x0 = x.clamp(0, self.width as i64) as usize;
        let y0 = y.clamp(0, self.height as i64) as usize;
        let x1 = (x + w as i64).clamp(0, self.width as i64) as usize;
        let y1 = (y + h as i64).clamp(0, self.height as i64) as usize;
        for row in y0..y1 {
            self.pixels[row * self.width + x0..row * self.width + x1].fill(grey);
        }
    }

    /// The outline of a rectangle, one pixel wide, just outside `w` x `h` at (x, y).
    fn frame(&mut self, x: i64, y: i64, w: usize, h: usize) {
        self.rect(x - 1, y - 1, w + 2, 1, BLACK);
        self.rect(x - 1, y + h as i64, w + 2, 1, BLACK);
        self.rect(x - 1, y - 1, 1, h + 2, BLACK);
        self.rect(x + w as i64, y - 1, 1, h + 2, BLACK);
    }

    /// Text with its top-left corner at (x, y).
    fn text(&mut self, x: i64, y: i64, text: &str) {
        for (k, c) in text.chars().enumerate() {
            for row in 0..font::ROWS {
                for col in 0..font::WIDTH {
                    if font::ink(c, col, row) {
                        self.rect(
                            x + (k * CHAR_ADVANCE + col * TEXT_SCALE) as i64,
                            y + (row * TEXT_SCALE) as i64,
                            TEXT_SCALE,
                            TEXT_SCALE,
                            BLACK,
                        );
                    }
                }
            }
        }
    }

    /// Text turned a quarter to the left, reading upwards: (x, y) is where
    /// its first character starts, at the bottom, on the left of the text.
    fn text_up(&mut self, x: i64, y: i64, text: &str) {
        for (k, c) in text.chars().enumerate() {
            for row in 0..font::ROWS {
                for col in 0..font::WIDTH {
                    if font::ink(c, col, row) {
                        self.rect(
                            x + (row * TEXT_SCALE) as i64,
                            y - (k * CHAR_ADVANCE + (col + 1) * TEXT_SCALE) as i64,
                            TEXT_SCALE,
                            TEXT_SCALE,
                            BLACK,
                        );
                    }
                }
            }
        }
    }
}

/// Width of a line of text on the canvas.
fn text_width(text: &str) -> usize {
    (text.chars().count() * CHAR_ADVANCE).saturating_sub(TEXT_SCALE)
}

/// Round positions for the marks of an axis from `low` to `high`, at most
/// `most` of them, and the number of decimals their labels need: steps of
/// 1, 2 or 5 times a power of ten.
fn ticks(low: f64, high: f64, most: usize) -> (Vec<f64>, usize) {
    let span = high - low;
    if !span.is_finite() || span <= 0.0 {
        return (vec![low], 0);
    }
    let most = most.max(2);
    let mut power = (span / most as f64).log10().floor() as i32;
    loop {
        for mantissa in [1.0, 2.0, 5.0] {
            let step = mantissa * 10f64.powi(power);
            // A hair of slack so that an end that is a multiple of the step
            // gets its mark in spite of the last binary digit.
            let first = (low / step - 1e-9).ceil();
            let last = (high / step + 1e-9).floor();
            let count = last - first + 1.0;
            if count >= 1.0 && count <= most as f64 {
                let marks = (0..count as usize)
                    .map(|k| (first + k as f64) * step)
                    .collect();
                return (marks, (-power).max(0) as usize);
            }
        }
        power += 1;
    }
}

/// A tick label: `decimals` decimals, and no "-0".
fn label(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text
        .trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        text.trim_start_matches('-').to_string()
    } else {
        text
    }
}

/// What to draw.
pub struct Figure<'a> {
    pub radiograph: &'a Radiograph,
    pub title: &'a str,
    pub colorbar_label: &'a str,
    /// WEPL (cm) shown as black and as white; `None` for the smallest and
    /// the largest of the image.
    pub window: Option<(f64, f64)>,
    /// Screen pixels per image pixel; 0 = automatic.
    pub scale: usize,
    pub fill_holes: bool,
}

/// What was drawn, for the report.
pub struct Drawn {
    pub width: usize,
    pub height: usize,
    /// WEPL shown as black and as white.
    pub window: (f64, f64),
    /// Empty pixels shown as the mean of their neighbours.
    pub holes_filled: usize,
}

impl Figure<'_> {
    /// The value to show in each pixel (`None`: nothing, black), with the
    /// holes filled if asked for, and how many were.
    fn shown(&self) -> (Vec<Option<f64>>, usize) {
        let r = self.radiograph;
        let at = |ix: usize, iy: usize| {
            let k = iy * r.cols + ix;
            (r.count[k] > 0).then_some(r.mean[k])
        };
        let mut shown: Vec<Option<f64>> = (0..r.rows)
            .flat_map(|iy| (0..r.cols).map(move |ix| (ix, iy)))
            .map(|(ix, iy)| at(ix, iy))
            .collect();
        let mut holes = 0;
        if self.fill_holes && r.cols >= 3 && r.rows >= 3 {
            for iy in 1..r.rows - 1 {
                for ix in 1..r.cols - 1 {
                    if at(ix, iy).is_some() {
                        continue;
                    }
                    let mut sum = 0.0;
                    let mut n = 0;
                    for (dx, dy) in [
                        (0, 0),
                        (1, 0),
                        (2, 0),
                        (0, 1),
                        (2, 1),
                        (0, 2),
                        (1, 2),
                        (2, 2),
                    ] {
                        if let Some(v) = at(ix + dx - 1, iy + dy - 1) {
                            sum += v;
                            n += 1;
                        }
                    }
                    // Only a hole in the image is filled, not its ragged edge.
                    if n == 8 {
                        shown[iy * r.cols + ix] = Some(sum / 8.0);
                        holes += 1;
                    }
                }
            }
        }
        (shown, holes)
    }

    /// Draw the figure: the canvas, what was drawn, and where on the
    /// canvas the top-left corner of the image is.
    fn draw(&self) -> Result<(Canvas, Drawn, (usize, usize)), String> {
        let r = self.radiograph;
        let scale = match self.scale {
            0 => (AUTO_SIZE / r.cols.max(r.rows)).clamp(1, 64),
            s => s,
        };
        let (img_w, img_h) = (r.cols * scale, r.rows * scale);
        if img_w > MAX_SIDE || img_h > MAX_SIDE {
            return Err(format!(
                "a picture of {img_w} x {img_h} pixels is too large (set png.scale lower)"
            ));
        }

        let (shown, holes_filled) = self.shown();
        let window = self.window.or_else(|| r.range()).unwrap_or((0.0, 1.0));
        // A flat image has no span to spread the greys over.
        let window = if window.1 > window.0 {
            window
        } else {
            (window.0, window.0 + 1.0)
        };

        // The axes: image coordinates in cm, the origin in the middle.
        let half_x = 0.5 * r.cols as f64 * r.pixel_cm;
        let half_y = 0.5 * r.rows as f64 * r.pixel_cm;
        let (x_marks, x_decimals) = ticks(-half_x, half_x, (img_w / 60).clamp(2, 9));
        let (y_marks, y_decimals) = ticks(-half_y, half_y, (img_h / 40).clamp(2, 9));
        let (w_marks, w_decimals) = ticks(window.0, window.1, (img_h / 40).clamp(2, 9));
        let y_labels: Vec<String> = y_marks.iter().map(|v| label(*v, y_decimals)).collect();
        let w_labels: Vec<String> = w_marks.iter().map(|v| label(*v, w_decimals)).collect();
        let widest = |labels: &[String]| labels.iter().map(|l| text_width(l)).max().unwrap_or(0);

        // From left to right: "y (cm)" upright, the y labels, the marks,
        // the image, the grey scale, its marks and labels, its title.
        let left = GAP + TEXT_HEIGHT + GAP + widest(&y_labels) + GAP / 2 + TICK + 1;
        let top = GAP + TEXT_HEIGHT + 2 * GAP;
        let bar_x = left + img_w + 4 * GAP;
        let bar_labels_x = bar_x + BAR_WIDTH + 1 + TICK + GAP / 2;
        let bar_title_x = bar_labels_x + widest(&w_labels) + GAP;
        let width = bar_title_x + text_width(self.colorbar_label) + GAP;
        let bottom = 1 + TICK + GAP / 2 + TEXT_HEIGHT + GAP + TEXT_HEIGHT + GAP;
        let height = top + img_h + bottom;
        // The title is centred on the image; a long one makes the picture wider.
        let width = width.max(left + img_w / 2 + text_width(self.title) / 2 + GAP);
        let mut c = Canvas::new(width, height);
        let origin = (left, top);
        let (left, top) = (left as i64, top as i64);

        // The image, y up.
        let grey = |v: f64| {
            let f = ((v - window.0) / (window.1 - window.0)).clamp(0.0, 1.0);
            (f * 255.0).round() as u8
        };
        for iy in 0..r.rows {
            let y = top + ((r.rows - 1 - iy) * scale) as i64;
            for ix in 0..r.cols {
                let g = shown[iy * r.cols + ix].map_or(BLACK, grey);
                c.rect(left + (ix * scale) as i64, y, scale, scale, g);
            }
        }
        c.frame(left, top, img_w, img_h);

        // x axis
        let x_of = |v: f64| left + ((v + half_x) / (2.0 * half_x) * img_w as f64).round() as i64;
        let below = top + img_h as i64 + 1;
        for v in &x_marks {
            let x = x_of(*v).min(left + img_w as i64 - 1);
            c.rect(x, below, 1, TICK, BLACK);
            let text = label(*v, x_decimals);
            c.text(
                x - text_width(&text) as i64 / 2,
                below + (TICK + GAP / 2) as i64,
                &text,
            );
        }
        let x_title = "x (cm)";
        c.text(
            left + (img_w as i64 - text_width(x_title) as i64) / 2,
            below + (TICK + GAP / 2 + TEXT_HEIGHT + GAP) as i64,
            x_title,
        );

        // y axis
        let y_of = |v: f64| top + ((half_y - v) / (2.0 * half_y) * img_h as f64).round() as i64;
        for (v, text) in y_marks.iter().zip(&y_labels) {
            let y = y_of(*v).min(top + img_h as i64 - 1);
            c.rect(left - 1 - TICK as i64, y, TICK, 1, BLACK);
            c.text(
                left - 1 - (TICK + GAP / 2) as i64 - text_width(text) as i64,
                y - TEXT_HEIGHT as i64 / 2,
                text,
            );
        }
        let y_title = "y (cm)";
        c.text_up(
            GAP as i64,
            top + (img_h as i64 + text_width(y_title) as i64) / 2,
            y_title,
        );

        // title
        c.text(
            left + (img_w as i64 - text_width(self.title) as i64) / 2,
            GAP as i64,
            self.title,
        );

        // The grey scale: black at the bottom, white at the top.
        let bar_x = bar_x as i64;
        for row in 0..img_h {
            let f = 1.0 - row as f64 / (img_h.max(2) - 1) as f64;
            c.rect(
                bar_x,
                top + row as i64,
                BAR_WIDTH,
                1,
                (f * 255.0).round() as u8,
            );
        }
        c.frame(bar_x, top, BAR_WIDTH, img_h);
        for (v, text) in w_marks.iter().zip(&w_labels) {
            let f = (v - window.0) / (window.1 - window.0);
            let y = (top + ((1.0 - f) * (img_h as f64 - 1.0)).round() as i64)
                .clamp(top, top + img_h as i64 - 1);
            c.rect(bar_x + BAR_WIDTH as i64 + 1, y, TICK, 1, BLACK);
            c.text(bar_labels_x as i64, y - TEXT_HEIGHT as i64 / 2, text);
        }
        c.text(
            bar_title_x as i64,
            top + (img_h as i64 - TEXT_HEIGHT as i64) / 2,
            self.colorbar_label,
        );

        let drawn = Drawn {
            width,
            height,
            window,
            holes_filled,
        };
        Ok((c, drawn, origin))
    }

    /// Draw the figure and write it to `path`.
    pub fn write(&self, path: &Path) -> Result<Drawn, String> {
        let (canvas, drawn, _) = self.draw()?;
        let bytes = encode_gray(canvas.width, canvas.height, &canvas.pixels);
        std::fs::write(path, bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
        Ok(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Take a PNG apart again: width, height and the pixels.
    fn decode(png: &[u8]) -> (usize, usize, Vec<u8>) {
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut pos = 8;
        let mut chunks = Vec::new();
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let crc = u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            assert_eq!(
                crc,
                crc32(&png[pos + 4..pos + 8 + len]),
                "checksum of {kind:?}"
            );
            chunks.push((kind.to_vec(), data.to_vec()));
            pos += 12 + len;
        }
        let kinds: Vec<&[u8]> = chunks.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(kinds, [b"IHDR", b"IDAT", b"IEND"]);
        let header = &chunks[0].1;
        let width = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let height = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
        assert_eq!(&header[8..], &[8, 0, 0, 0, 0]);
        let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&chunks[1].1).unwrap();
        assert_eq!(raw.len(), (width + 1) * height);
        let mut pixels = Vec::new();
        for row in raw.chunks_exact(width + 1) {
            assert_eq!(row[0], 0, "filter type");
            pixels.extend_from_slice(&row[1..]);
        }
        (width, height, pixels)
    }

    #[test]
    fn the_checksum_is_the_one_of_png() {
        // The check value of CRC-32, and the checksum of an empty IEND chunk.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn a_png_holds_the_pixels_that_went_in() {
        let pixels: Vec<u8> = (0..7 * 5).map(|k| (k * 7 % 256) as u8).collect();
        assert_eq!(decode(&encode_gray(7, 5, &pixels)), (7, 5, pixels));
    }

    #[test]
    fn axis_marks_are_round_numbers() {
        assert_eq!(
            ticks(-20.0, 20.0, 9),
            (
                vec![-20.0, -15.0, -10.0, -5.0, 0.0, 5.0, 10.0, 15.0, 20.0],
                0
            )
        );
        assert_eq!(ticks(0.3, 60.5, 9).0, [10.0, 20.0, 30.0, 40.0, 50.0, 60.0]);
        let (marks, decimals) = ticks(-0.6, 0.6, 9);
        assert_eq!(decimals, 1);
        assert_eq!(marks.len(), 7);
        assert!((marks[0] + 0.6).abs() < 1e-12 && (marks[6] - 0.6).abs() < 1e-12);
        // Few marks on a short axis.
        assert_eq!(ticks(-20.0, 20.0, 3).0, [-20.0, 0.0, 20.0]);
        // Something that is not an axis still gives a mark, not a loop.
        assert_eq!(ticks(1.0, 1.0, 9).0, [1.0]);
        assert_eq!(ticks(f64::NAN, 1.0, 9).0.len(), 1);
    }

    #[test]
    fn labels_have_the_decimals_of_the_step_and_no_minus_zero() {
        assert_eq!(label(-15.0, 0), "-15");
        assert_eq!(label(0.5, 1), "0.5");
        assert_eq!(label(-0.0, 0), "0");
        assert_eq!(label(-1e-17, 1), "0.0");
    }

    /// 6 x 4 pixels of 1 cm with WEPL 10 * ix + iy; (2, 2) is empty.
    fn radiograph() -> Radiograph {
        let (cols, rows) = (6, 4);
        let mut mean = Vec::new();
        let mut count = Vec::new();
        for iy in 0..rows {
            for ix in 0..cols {
                mean.push((10 * ix + iy) as f64);
                count.push(u32::from((ix, iy) != (2, 2)));
            }
        }
        Radiograph {
            cols,
            rows,
            pixel_cm: 1.0,
            mean,
            count,
        }
    }

    fn figure(r: &Radiograph, fill_holes: bool) -> Figure<'_> {
        Figure {
            radiograph: r,
            title: "Test",
            colorbar_label: "WET, cm",
            window: Some((0.0, 100.0)),
            scale: 10,
            fill_holes,
        }
    }

    #[test]
    fn the_picture_shows_the_image_with_y_up_and_the_window_as_greys() {
        let r = radiograph();
        let (c, d, (left, top)) = figure(&r, false).draw().unwrap();
        assert_eq!((c.width, c.height), (d.width, d.height));
        assert_eq!(d.window, (0.0, 100.0));
        let at = |ix: usize, iy: usize| {
            // middle of the 10 x 10 block of pixel (ix, iy), iy from the bottom
            c.pixels[(top + (3 - iy) * 10 + 5) * c.width + left + ix * 10 + 5]
        };
        // WEPL 10 * ix + iy in a window of 0..100: 0 is black, 100 white.
        let grey = |wepl: f64| (wepl / 100.0 * 255.0).round() as u8;
        assert_eq!(at(1, 3), grey(13.0)); // top row is iy = 3
        assert_eq!(at(5, 0), grey(50.0));
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(4, 1), grey(41.0));
        // The empty pixel is black.
        assert_eq!(at(2, 2), BLACK);
        assert_eq!(d.holes_filled, 0);
    }

    #[test]
    fn a_hole_is_shown_as_the_mean_of_its_neighbours_only_in_the_picture() {
        let r = radiograph();
        let (c, d, (left, top)) = figure(&r, true).draw().unwrap();
        assert_eq!(d.holes_filled, 1);
        let hole = c.pixels[(top + 10 + 5) * c.width + left + 2 * 10 + 5];
        // The eight neighbours of (2, 2) average 22, the value it lacks.
        assert_eq!(hole, (22.0f64 / 100.0 * 255.0).round() as u8);
        // The radiograph itself is untouched.
        assert_eq!(r.count[2 * 6 + 2], 0);

        // An empty pixel at the edge of the field is not a hole.
        let mut edge = radiograph();
        edge.count[2 * 6 + 3] = 0;
        let (_, d, _) = figure(&edge, true).draw().unwrap();
        assert_eq!(d.holes_filled, 0);
    }

    #[test]
    fn the_window_defaults_to_the_range_of_the_filled_pixels() {
        let r = radiograph();
        let mut f = figure(&r, false);
        f.window = None;
        let (_, d, _) = f.draw().unwrap();
        assert_eq!(d.window, (0.0, 53.0));
        // An image without particles still draws.
        let mut empty = radiograph();
        empty.count.fill(0);
        let mut f = figure(&empty, true);
        f.window = None;
        assert_eq!(f.draw().unwrap().1.window, (0.0, 1.0));
    }

    #[test]
    fn the_scale_is_chosen_to_make_a_picture_of_a_sensible_size() {
        let r = radiograph();
        let mut f = figure(&r, false);
        f.scale = 0;
        let (c, _, _) = f.draw().unwrap();
        // 6 pixels at 64 each (the largest automatic scale) plus the margins.
        assert!(c.width > 6 * 64 && c.width < 6 * 64 + 400, "{}", c.width);
        f.scale = 4000;
        assert!(f.draw().err().unwrap().contains("too large"));
    }

    #[test]
    fn a_picture_can_be_written_and_is_a_png() {
        let dir = std::env::temp_dir().join(format!("radiograph-mlp-png-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("picture.png");
        let r = radiograph();
        let d = figure(&r, true).write(&path).unwrap();
        let (width, height, pixels) = decode(&std::fs::read(&path).unwrap());
        assert_eq!((width, height), (d.width, d.height));
        // White paper, black ink, and the greys of the image.
        assert!(pixels.contains(&WHITE) && pixels.contains(&BLACK));
        assert!(pixels.iter().any(|p| *p != WHITE && *p != BLACK));
    }
}
