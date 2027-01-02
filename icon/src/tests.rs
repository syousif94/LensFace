use super::*;

fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// `w` by `h`: red left of the middle, blue right of it, and a green band across the top tenth.
fn picture(w: usize, h: usize, step: usize) -> Vec<u8> {
    let mut px = Vec::with_capacity(w * h * step);
    for y in 0..h {
        for x in 0..w {
            let c = if y < h / 10 { [0, 255, 0] } else if x < w / 2 { [255, 0, 0] } else { [0, 0, 255] };
            px.extend_from_slice(&c);
            if step == 4 {
                px.push(255);
            }
        }
    }
    px
}

fn png_of(w: usize, h: usize, px: &[u8], color: png::ColorType) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(color);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(px).unwrap();
    out
}

fn reply(picture: &[u8]) -> String {
    format!(r#"{{"created":1748372400,"data":[{{"b64_json":"{}","media_type":"image/png"}}],"usage":{{"cost":0.04}}}}"#, base64(picture))
}

fn at(rgb: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = (y * SIDE + x) * 3;
    [rgb[i], rgb[i + 1], rgb[i + 2]]
}

/// Hands over a byte at a time, as a slow connection might.
struct Trickle<'a>(&'a [u8]);

impl Read for Trickle<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.0.len().min(1).min(out.len());
        out[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn base64_in_json_comes_out_as_the_bytes() {
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
    for len in [0, 1, 2, 3, 4, 999, 1000] {
        let json = reply(&bytes[..len]);
        let mut got = Vec::new();
        Base64::new(json.as_bytes()).read_to_end(&mut got).unwrap();
        assert_eq!(got, &bytes[..len], "{len} bytes");
        let mut slow = Vec::new();
        Base64::new(Trickle(json.as_bytes())).read_to_end(&mut slow).unwrap();
        assert_eq!(slow, &bytes[..len], "{len} bytes, one at a time");
    }
}

#[test]
fn escaped_slashes_line_breaks_and_a_null_before_the_picture_are_passed_over() {
    let bytes = [0xFFu8; 30];
    let b64 = base64(&bytes).replace('/', "\\/");
    let (a, b) = b64.split_at(10);
    let json = format!(r#"{{"data":[{{"b64_json": null}},{{"url":"x","b64_json" : "{a}\n{b}"}}]}}"#);
    let mut reader = Base64::new(json.as_bytes());
    let mut got = Vec::new();
    reader.read_to_end(&mut got).unwrap();
    assert_eq!(got, bytes);
    assert!(reader.found());
}

#[test]
fn a_wide_png_becomes_its_middle_square() {
    // 400 by 200: the square is columns 100 to 300, so red and blue still meet in the middle
    let icon = from_reply(reply(&png_of(400, 200, &picture(400, 200, 3), png::ColorType::Rgb)).as_bytes()).unwrap();
    let rgb = sized(&icon, SIDE).unwrap();
    assert_eq!(at(&rgb, 20, 50), [255, 0, 0]);
    assert_eq!(at(&rgb, 75, 50), [0, 0, 255]);
    assert_eq!(at(&rgb, 48, 4), [0, 255, 0]);
    assert_eq!(at(&rgb, 0, 95), [255, 0, 0]);
    assert_eq!(at(&rgb, 95, 95), [0, 0, 255]);
}

#[test]
fn a_tall_png_with_alpha_shows_black_through() {
    let mut px = picture(300, 700, 4);
    for p in px.chunks_exact_mut(4).skip(300 * 600) {
        p[3] = 0;
    }
    let rgb = shrink(&png_of(300, 700, &px, png::ColorType::Rgba)[..]).unwrap();
    // the square is rows 200 to 500, below the green band and above the clear rows
    assert_eq!(at(&rgb, 10, 0), [255, 0, 0]);
    assert_eq!(at(&rgb, 90, 95), [0, 0, 255]);
    let clear = shrink(&png_of(300, 300, &px[300 * 400 * 4..], png::ColorType::Rgba)[..]).unwrap();
    assert_eq!(at(&clear, 10, 90), [0, 0, 0]);
    assert_eq!(at(&clear, 10, 10), [255, 0, 0]);
}

#[test]
fn a_picture_smaller_than_an_icon_is_made_larger() {
    let rgb = shrink(&png_of(10, 10, &picture(10, 10, 3), png::ColorType::Rgb)[..]).unwrap();
    assert_eq!(at(&rgb, 3, 3), [0, 255, 0]);
    assert_eq!(at(&rgb, 30, 60), [255, 0, 0]);
    assert_eq!(at(&rgb, 60, 60), [0, 0, 255]);
    assert_eq!(at(&rgb, 95, 95), [0, 0, 255]);
}

#[test]
fn a_jpeg_is_read_too() {
    let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) < 40);
    for progressive in [false, true] {
        let mut jpeg = Vec::new();
        let mut e = jpeg_encoder::Encoder::new(&mut jpeg, 90);
        e.set_progressive(progressive);
        e.encode(&picture(1024, 640, 3), 1024, 640, jpeg_encoder::ColorType::Rgb).unwrap();
        let rgb = shrink(&jpeg[..]).unwrap();
        assert!(near(at(&rgb, 20, 60), [255, 0, 0]), "{:?}", at(&rgb, 20, 60));
        assert!(near(at(&rgb, 75, 60), [0, 0, 255]), "{:?}", at(&rgb, 75, 60));
        assert!(near(at(&rgb, 48, 3), [0, 255, 0]), "{:?}", at(&rgb, 48, 3));
    }
    let mut big = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut big, 50);
    e.set_progressive(true);
    e.encode(&vec![128; 1040 * 1040], 1040, 1040, jpeg_encoder::ColorType::Luma).unwrap();
    assert!(shrink(&big[..]).unwrap_err().contains("progressive"));
}

#[test]
fn what_is_not_a_picture_says_so() {
    assert_eq!(from_reply(&br#"{"error":{"message":"no"}}"#[..]).unwrap_err(), "the image model sent no picture");
    assert_eq!(from_reply(&br#"{"data":[{"url":"https://example.com/a.png"}]}"#[..]).unwrap_err(), "the image model sent no picture");
    assert!(from_reply(reply(b"RIFF\x00\x00\x00\x00WEBPVP8 ").as_bytes()).unwrap_err().contains("WebP"));
    let png = png_of(200, 200, &picture(200, 200, 3), png::ColorType::Rgb);
    assert!(from_reply(reply(&png[..png.len() / 2]).as_bytes()).is_err());
    assert!(sized(b"not a png", 48).is_none());
}

#[test]
fn a_kept_icon_is_small_and_comes_back_at_the_size_asked() {
    let icon = from_reply(reply(&png_of(1024, 1024, &picture(1024, 1024, 3), png::ColorType::Rgb)).as_bytes()).unwrap();
    assert!(icon.len() < 4096, "{} bytes", icon.len());
    let half = sized(&icon, 48).unwrap();
    assert_eq!(half.len(), 48 * 48 * 3);
    assert_eq!(&half[(30 * 48 + 10) * 3..][..3], &[255, 0, 0]);
    assert_eq!(&half[(30 * 48 + 40) * 3..][..3], &[0, 0, 255]);
    let odd = sized(&icon, 52).unwrap();
    assert_eq!(&odd[(30 * 52 + 45) * 3..][..3], &[0, 0, 255]);
    assert!(sized(&icon, 0).is_none() && sized(&icon, 200).is_none());
}

#[test]
fn the_prompt_uses_the_idea_when_there_is_one() {
    assert!(prompt("dice", "Rolls two dice.", "").contains("\"dice\": Rolls two dice."));
    let p = prompt("dice", "Rolls two dice.", " a red die ");
    assert!(p.contains("An app icon for a red die.") && !p.contains("Rolls"));
}
