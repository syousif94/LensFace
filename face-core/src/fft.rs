//! A small radix-2 FFT for the echo canceller and the wake word's spectra.

use alloc::vec::Vec;
use libm::{cosf, sinf};

pub struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u16>,
}

impl Fft {
    /// `n` is a power of two, at most 65536.
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2 && n <= 1 << 16);
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| (i.reverse_bits() >> (usize::BITS - bits)) as u16).collect();
        let angle = |i: usize| -2.0 * core::f32::consts::PI * i as f32 / n as f32;
        Self { n, cos: (0..n / 2).map(|i| cosf(angle(i))).collect(), sin: (0..n / 2).map(|i| sinf(angle(i))).collect(), rev }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// In place, unscaled.
    pub fn forward(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        for i in 0..n {
            let j = self.rev[i] as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let (half, step) = (len / 2, n / len);
            for (re, im) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
                let (ra, rb) = re.split_at_mut(half);
                let (ia, ib) = im.split_at_mut(half);
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let tr = rb[k] * c - ib[k] * s;
                    let ti = rb[k] * s + ib[k] * c;
                    rb[k] = ra[k] - tr;
                    ib[k] = ia[k] - ti;
                    ra[k] += tr;
                    ia[k] += ti;
                }
            }
            len <<= 1;
        }
    }

    /// In place, unscaled: `inverse(forward(x)) == n * x`.
    pub fn inverse(&self, re: &mut [f32], im: &mut [f32]) {
        self.forward(im, re);
    }
}

/// The same for real signals at about half the work: `n` samples to and from bins `0..=n/2`.
pub struct RealFft {
    half: Fft,
    cos: Vec<f32>,
    sin: Vec<f32>,
    zr: Vec<f32>,
    zi: Vec<f32>,
}

impl RealFft {
    /// `n` is a power of two, at least 4.
    pub fn new(n: usize) -> Self {
        let m = n / 2;
        let angle = |i: usize| -2.0 * core::f32::consts::PI * i as f32 / n as f32;
        Self { half: Fft::new(m), cos: (0..m).map(|i| cosf(angle(i))).collect(), sin: (0..m).map(|i| sinf(angle(i))).collect(), zr: alloc::vec![0.0; m], zi: alloc::vec![0.0; m] }
    }

    /// Unscaled; `re` and `im` get `n/2 + 1` bins.
    pub fn forward(&mut self, x: &[f32], re: &mut [f32], im: &mut [f32]) {
        let m = self.zr.len();
        // even samples as the real part and odd ones as the imaginary part of a half-length transform
        for (k, pair) in x[..2 * m].chunks_exact(2).enumerate() {
            self.zr[k] = pair[0];
            self.zi[k] = pair[1];
        }
        self.half.forward(&mut self.zr, &mut self.zi);
        let (zr, zi) = (&self.zr, &self.zi);
        for k in 0..m {
            let j = (m - k) % m;
            // spectra of the even and of the odd samples
            let (er, ei) = (0.5 * (zr[k] + zr[j]), 0.5 * (zi[k] - zi[j]));
            let (or, oi) = (0.5 * (zi[k] + zi[j]), 0.5 * (zr[j] - zr[k]));
            let (c, s) = (self.cos[k], self.sin[k]);
            re[k] = er + c * or - s * oi;
            im[k] = ei + c * oi + s * or;
        }
        re[m] = zr[0] - zi[0];
        im[m] = 0.0;
    }

    /// From `n/2 + 1` bins back to `n` samples, unscaled: `n` times the signal.
    pub fn inverse(&mut self, re: &[f32], im: &[f32], x: &mut [f32]) {
        let m = self.zr.len();
        for k in 0..m {
            let j = m - k;
            let (er, ei) = (re[k] + re[j], im[k] - im[j]);
            let (dr, di) = (re[k] - re[j], im[k] + im[j]);
            let (c, s) = (self.cos[k], -self.sin[k]);
            let (or, oi) = (dr * c - di * s, dr * s + di * c);
            self.zr[k] = er - oi;
            self.zi[k] = ei + or;
        }
        self.half.inverse(&mut self.zr, &mut self.zi);
        for (k, pair) in x[..2 * m].chunks_exact_mut(2).enumerate() {
            pair[0] = self.zr[k];
            pair[1] = self.zi[k];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_tone_and_comes_back() {
        let n = 512;
        let fft = Fft::new(n);
        let x: Vec<f32> = (0..n).map(|i| cosf(2.0 * core::f32::consts::PI * 20.0 * i as f32 / n as f32) + 0.25).collect();
        let (mut re, mut im) = (x.clone(), alloc::vec![0.0; n]);
        fft.forward(&mut re, &mut im);
        assert!((re[20] - 256.0).abs() < 0.01 && (re[n - 20] - 256.0).abs() < 0.01 && (re[0] - 128.0).abs() < 0.01);
        assert!(re.iter().zip(&im).enumerate().all(|(i, (r, m))| [0, 20, n - 20].contains(&i) || r.hypot(*m) < 0.01));
        fft.inverse(&mut re, &mut im);
        assert!(re.iter().zip(&x).all(|(a, b)| (a / n as f32 - b).abs() < 1e-4));
    }

    #[test]
    fn real_transform_matches_the_full_one() {
        let n = 256;
        let x: Vec<f32> = (0..n).map(|i| ((i * 7919 % 263) as f32 - 131.0) / 40.0 + sinf(i as f32 * 0.3)).collect();
        let (mut re, mut im) = (x.clone(), alloc::vec![0.0; n]);
        Fft::new(n).forward(&mut re, &mut im);
        let mut real = RealFft::new(n);
        let (mut r, mut m) = (alloc::vec![0.0; n / 2 + 1], alloc::vec![0.0; n / 2 + 1]);
        real.forward(&x, &mut r, &mut m);
        assert!((0..=n / 2).all(|k| (r[k] - re[k]).abs() < 1e-2 && (m[k] - im[k]).abs() < 1e-2));
        let mut back = alloc::vec![0.0; n];
        real.inverse(&r, &m, &mut back);
        assert!(back.iter().zip(&x).all(|(a, b)| (a / n as f32 - b).abs() < 1e-4));
    }
}
