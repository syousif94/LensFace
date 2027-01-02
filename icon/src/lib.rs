//! Icons for scripts.
//!
//! An image model answers with a picture of a million pixels or more, as base64 inside JSON. The face
//! has no room for that, so the reply is read as it arrives: [`Base64`] finds the picture in the JSON
//! and decodes it, and [`shrink`] averages its rows into a square of [`SIDE`] pixels as they are
//! decoded. Only a row or two of the picture is ever held. What is kept is that square as a PNG.

use std::io::{self, Cursor, Read};

/// An icon is this many pixels wide and high.
pub const SIDE: usize = 96;
/// A picture wider or higher than this is refused.
const MAX_EDGE: usize = 8192;
/// A JPEG that must be decoded whole (a progressive one) is refused above this many pixels.
const MAX_WHOLE: usize = 1 << 20;

/// What to ask the image model for. `idea` is what the picture should show, when someone said.
pub fn prompt(name: &str, description: &str, idea: &str) -> String {
    let of = if idea.trim().is_empty() { format!("a small program called \"{name}\": {}", description.trim()) } else { idea.trim().to_string() };
    format!(
        "An app icon for {of}. One bold, simple symbol in the centre that fills most of the square, in a few bright \
         flat colours on a plain, very dark background. It must read clearly when shown very small. No text, no \
         letters, no border and no rounded corners: the picture fills the whole square."
    )
}

/// The first picture in an image model's reply, as bytes: what is between the quotes after
/// `"b64_json":`, decoded. Reading gives nothing if the reply holds no picture.
pub struct Base64<R> {
    from: R,
    buf: [u8; 2048],
    have: usize,
    at: usize,
    state: State,
    /// Bits waiting to be a byte, and how many.
    bits: u32,
    n: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Looking for the key; so many of its bytes matched.
    Key(usize),
    /// After the key, before the opening quote.
    Colon,
    Data,
    /// After a backslash in the data.
    Escape,
    Done,
}

const KEY: &[u8] = b"\"b64_json\"";

impl<R: Read> Base64<R> {
    pub fn new(from: R) -> Self {
        Self { from, buf: [0; 2048], have: 0, at: 0, state: State::Key(0), bits: 0, n: 0 }
    }

    /// Whether a picture was found in what has been read so far.
    pub fn found(&self) -> bool {
        matches!(self.state, State::Data | State::Escape | State::Done)
    }

    fn sextet(b: u8) -> Option<u32> {
        Some(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    }
}

impl<R: Read> Read for Base64<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < out.len() && self.state != State::Done {
            if self.at == self.have {
                self.have = self.from.read(&mut self.buf)?;
                self.at = 0;
                if self.have == 0 {
                    self.state = State::Done;
                    break;
                }
            }
            let b = self.buf[self.at];
            self.at += 1;
            self.state = match self.state {
                State::Key(n) if b == KEY[n] => {
                    if n + 1 == KEY.len() {
                        State::Colon
                    } else {
                        State::Key(n + 1)
                    }
                }
                State::Key(_) => State::Key((b == KEY[0]) as usize),
                State::Colon if b == b'"' => State::Data,
                State::Colon if b == b':' || b.is_ascii_whitespace() => State::Colon,
                // `null`, say: look for the next one
                State::Colon => State::Key(0),
                State::Data if b == b'"' => State::Done,
                State::Data if b == b'\\' => State::Escape,
                State::Data | State::Escape => {
                    // `\/` is a slash; `\n` and the like are not part of the picture
                    let skip = self.state == State::Escape && b != b'/';
                    if let Some(v) = Self::sextet(b).filter(|_| !skip) {
                        self.bits = self.bits << 6 | v;
                        self.n += 6;
                        if self.n >= 8 {
                            self.n -= 8;
                            out[done] = (self.bits >> self.n) as u8;
                            done += 1;
                        }
                    }
                    State::Data
                }
                State::Done => State::Done,
            };
        }
        Ok(done)
    }
}

/// Averages the middle square of a picture into [`SIDE`] by [`SIDE`] pixels, fed a row at a time.
struct Square {
    /// The square's side and where it starts in the picture.
    side: usize,
    x0: usize,
    y0: usize,
    sum: Vec<u32>,
    count: Vec<u32>,
}

impl Square {
    fn new(w: usize, h: usize) -> Result<Self, String> {
        if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
            return Err(format!("the picture is {w} by {h} pixels, which the face can't use"));
        }
        let side = w.min(h);
        Ok(Self { side, x0: (w - side) / 2, y0: (h - side) / 2, sum: vec![0; SIDE * SIDE * 3], count: vec![0; SIDE * SIDE] })
    }

    /// Row `y` of the picture, `step` bytes to a pixel: grey, grey and alpha, RGB, or RGBA (which is
    /// also how CMYK from a JPEG is worked out). What shows through is black.
    fn row(&mut self, y: usize, data: &[u8], step: usize) {
        if y < self.y0 || y >= self.y0 + self.side {
            return;
        }
        let cell = (y - self.y0) * SIDE / self.side * SIDE;
        for (i, p) in data.chunks_exact(step).skip(self.x0).take(self.side).enumerate() {
            let rgb = match step {
                1 => [p[0] as u32; 3],
                2 => [p[0] as u32 * p[1] as u32 / 255; 3],
                3 => [p[0] as u32, p[1] as u32, p[2] as u32],
                _ => [0, 1, 2].map(|c| p[c] as u32 * p[3] as u32 / 255),
            };
            let at = cell + i * SIDE / self.side;
            for c in 0..3 {
                self.sum[at * 3 + c] += rgb[c];
            }
            self.count[at] += 1;
        }
    }

    /// The square as RGB.
    fn finish(self) -> Vec<u8> {
        let mut out = vec![0u8; SIDE * SIDE * 3];
        for y in 0..SIDE {
            for x in 0..SIDE {
                // a picture smaller than the icon leaves cells empty: they take the cell their pixel fell in
                let near = |v: usize| (v * self.side / SIDE) * SIDE / self.side;
                let from = if self.count[y * SIDE + x] > 0 { y * SIDE + x } else { near(y) * SIDE + near(x) };
                let n = self.count[from].max(1);
                for c in 0..3 {
                    out[(y * SIDE + x) * 3 + c] = ((self.sum[from * 3 + c] + n / 2) / n) as u8;
                }
            }
        }
        out
    }
}

/// A PNG or JPEG as [`SIDE`] by [`SIDE`] RGB: its middle square, made smaller.
pub fn shrink(mut picture: impl Read) -> Result<Vec<u8>, String> {
    let mut head = [0u8; 4];
    picture.read_exact(&mut head).map_err(|_| "the image model sent no picture".to_string())?;
    let whole = Cursor::new(head).chain(picture);
    if head == [0x89, b'P', b'N', b'G'] {
        shrink_png(whole)
    } else if head[..2] == [0xFF, 0xD8] {
        shrink_jpeg(whole)
    } else {
        let kind = match &head {
            b"RIFF" => "WebP picture",
            b"GIF8" => "GIF",
            [b'<', ..] => "drawing in SVG",
            _ => "picture in a format",
        };
        Err(format!("the image model sent a {kind} the face can't read; choose a model that makes PNG or JPEG"))
    }
}

fn shrink_png(picture: impl Read) -> Result<Vec<u8>, String> {
    let bad = |e: png::DecodingError| format!("the picture can't be read: {e}");
    let mut decoder = png::Decoder::new(picture);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(bad)?;
    let (w, h, interlaced) = (reader.info().width as usize, reader.info().height as usize, reader.info().interlaced);
    if interlaced {
        return Err("the picture is an interlaced PNG, which the face can't read".into());
    }
    let step = reader.output_color_type().0.samples();
    let mut square = Square::new(w, h)?;
    let mut y = 0;
    while let Some(row) = reader.next_row().map_err(bad)? {
        square.row(y, row.data(), step);
        y += 1;
        // the rows below the square aren't needed
        if y >= square.y0 + square.side {
            break;
        }
    }
    if y < square.y0 + square.side {
        return Err("the picture stopped short".into());
    }
    Ok(square.finish())
}

fn shrink_jpeg(picture: impl Read) -> Result<Vec<u8>, String> {
    use jpeg_decoder::{CodingProcess, PixelFormat};
    let bad = |e: jpeg_decoder::Error| format!("the picture can't be read: {e}");
    let mut decoder = jpeg_decoder::Decoder::new(picture);
    decoder.read_info().map_err(bad)?;
    let info = decoder.info().ok_or("the picture can't be read")?;
    let (w, h) = (info.width as usize, info.height as usize);
    Square::new(w, h)?;
    if info.coding_process != CodingProcess::DctSequential && w * h > MAX_WHOLE {
        return Err("the picture is a large progressive JPEG, which the face has no room to read".into());
    }
    // decoded at an eighth, a quarter or half the size where that is still enough
    let (w, h) = decoder.scale(SIDE as u16, SIDE as u16).map_err(bad)?;
    let (w, h) = (w as usize, h as usize);
    let pixels = decoder.decode().map_err(bad)?;
    let step = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        PixelFormat::CMYK32 => 4,
        PixelFormat::L16 => return Err("the picture is a 16-bit JPEG, which the face can't read".into()),
    };
    let mut square = Square::new(w, h)?;
    for (y, row) in pixels.chunks_exact(w * step).take(h).enumerate() {
        square.row(y, row, step);
    }
    Ok(square.finish())
}

/// [`SIDE`] by [`SIDE`] RGB as a PNG, which is how an icon is kept and sent.
pub fn encode(rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, SIDE as u32, SIDE as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    // writing to memory doesn't fail
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(rgb);
    }
    out
}

/// The icon in an image model's reply, as a PNG to keep.
pub fn from_reply(reply: impl Read) -> Result<Vec<u8>, String> {
    let mut picture = Base64::new(reply);
    match shrink(&mut picture) {
        Ok(rgb) => Ok(encode(&rgb)),
        Err(_) if !picture.found() => Err("the image model sent no picture".into()),
        Err(e) => Err(e),
    }
}

/// A kept icon as `side` by `side` RGB, for a screen. `None` if it isn't one.
pub fn sized(icon: &[u8], side: usize) -> Option<Vec<u8>> {
    let mut reader = png::Decoder::new(icon).read_info().ok()?;
    let (w, h) = (reader.info().width as usize, reader.info().height as usize);
    if reader.output_color_type() != (png::ColorType::Rgb, png::BitDepth::Eight) || w != h || w == 0 || w > 4 * SIDE || side == 0 || side > w {
        return None;
    }
    let mut rgb = vec![0u8; w * h * 3];
    reader.next_frame(&mut rgb).ok()?;
    let mut out = vec![0u8; side * side * 3];
    for y in 0..side {
        for x in 0..side {
            // the average of the pixels this one covers
            let (x0, x1, y0, y1) = (x * w / side, ((x + 1) * w / side).max(x * w / side + 1), y * w / side, ((y + 1) * w / side).max(y * w / side + 1));
            let mut sum = [0u32; 3];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    for c in 0..3 {
                        sum[c] += rgb[(sy * w + sx) * 3 + c] as u32;
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            for c in 0..3 {
                out[(y * side + x) * 3 + c] = ((sum[c] + n / 2) / n) as u8;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
