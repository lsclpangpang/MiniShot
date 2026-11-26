//! Scrolling capture alignment and stitching engine.
//!
//! Ported with algorithmic parity from macOS `Sources/MiniShotCore/` and `ScrollSession.swift`:
//! - `GrayFrame`: horizontally downsampled to 256px width, preserving exact pixel height;
//!   per-row FNV-1a hashes of quantized (`v >> 2`) luma and `informative` row mask (`hi - lo >= 16`).
//! - `StickyRegionDetector`: detects static top/bottom bars (`row_diff <= 1.0`, `max_fraction = 0.4`).
//! - `OffsetEstimator`: exhaustive row-hash matching + pure-Rust coarse-to-fine SAD/NCC fallback
//!   for gradients/photos where row hashes fail.
//! - `Stitcher` & `StitchPipeline`: stitches `first[0..H-bottom]` + newly exposed strips + `last[H-bottom..H]`.

use crate::image::{RectI, RgbaImage};

pub const DEFAULT_SAMPLE_WIDTH: usize = 256;
pub const MAX_STITCH_HEIGHT: u32 = 30_000;
pub const STABLE_DIFF_THRESHOLD: f64 = 0.4;
pub const MANUAL_POLL_INTERVAL_MS: u64 = 80;
pub const STARTUP_SETTLE_MS: u64 = 150;
pub const AUTO_STEP_FRACTION: f32 = 0.6;
pub const AUTO_WHEEL_CHUNKS: u32 = 6;
pub const AUTO_WHEEL_CHUNK_DELAY_MS: u64 = 12;
pub const AUTO_WHEEL_POST_DELAY_MS: u64 = 120;
pub const STABLE_MAX_POLLS: usize = 12;
pub const STABLE_POLL_INTERVAL_MS: u64 = 70;
pub const AUTO_MAX_STALLS: u32 = 2;
pub const AUTO_MAX_FAILURES: u32 = 3;
pub const PREVIEW_WIDTH_DIP: f32 = 200.0;
pub const PREVIEW_THROTTLE_MS: u64 = 300;
pub const STICKY_MAX_FRACTION: f64 = 0.4;
pub const STICKY_ACCEPT_COMBINED_FRACTION: f64 = 0.6;
pub const DEFAULT_MIN_MATCH_SCORE: f64 = 0.85;

/// Grayscale frame compressed horizontally to `sample_width` while keeping original row count.
#[derive(Debug, Clone)]
pub struct GrayFrame {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    row_hashes: Vec<u64>,
    informative: Vec<bool>,
}

impl GrayFrame {
    pub fn from_rgba(image: &RgbaImage, sample_width: usize) -> Option<Self> {
        let src_w = image.width() as usize;
        let h = image.height() as usize;
        let w = sample_width.min(src_w);
        if w == 0 || h == 0 {
            return None;
        }

        let rgba = image.data();
        let src_stride = src_w * 4;
        let mut pixels = vec![0u8; w * h];

        if w == src_w {
            for y in 0..h {
                let row = &rgba[y * src_stride..(y + 1) * src_stride];
                let dst = &mut pixels[y * w..(y + 1) * w];
                for x in 0..w {
                    dst[x] = rgba_to_luma(&row[x * 4..x * 4 + 4]);
                }
            }
        } else {
            // Purely horizontal exact area/box downsampling: row `y` depends strictly on
            // source row `y`, preserving exact pixel-accurate vertical shift alignment.
            let mut row_luma = vec![0u8; src_w];
            let src_w_u64 = src_w as u64;
            let half_w = src_w_u64 / 2;

            for y in 0..h {
                let row = &rgba[y * src_stride..(y + 1) * src_stride];
                for x in 0..src_w {
                    row_luma[x] = rgba_to_luma(&row[x * 4..x * 4 + 4]);
                }
                let dst = &mut pixels[y * w..(y + 1) * w];
                for (ox, out_px) in dst.iter_mut().enumerate() {
                    let left = (ox as u64) * src_w_u64;
                    let right = left + src_w_u64;
                    let sx0 = (left / (w as u64)) as usize;
                    let sx1 = ((right - 1) / (w as u64)) as usize;
                    let mut acc: u64 = 0;
                    for (sx, &luma) in row_luma.iter().enumerate().take(sx1 + 1).skip(sx0) {
                        let seg_l = left.max((sx as u64) * (w as u64));
                        let seg_r = right.min(((sx + 1) as u64) * (w as u64));
                        acc += u64::from(luma) * (seg_r - seg_l);
                    }
                    *out_px = ((acc + half_w) / src_w_u64) as u8;
                }
            }
        }

        Some(Self::from_gray_pixels(w, h, pixels))
    }

    pub fn from_gray_pixels(width: usize, height: usize, pixels: Vec<u8>) -> Self {
        assert_eq!(
            pixels.len(),
            width.saturating_mul(height),
            "gray pixel buffer length must equal width * height"
        );
        let mut row_hashes = vec![0u64; height];
        let mut informative = vec![false; height];

        for y in 0..height {
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            let mut lo: u8 = 255;
            let mut hi: u8 = 0;
            let base = y * width;
            for &v in &pixels[base..base + width] {
                if v < lo {
                    lo = v;
                }
                if v > hi {
                    hi = v;
                }
                hash = (hash ^ u64::from(v >> 2)).wrapping_mul(0x100_0000_01b3);
            }
            row_hashes[y] = hash;
            informative[y] = hi.saturating_sub(lo) >= 16;
        }

        Self {
            width,
            height,
            pixels,
            row_hashes,
            informative,
        }
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub const fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn row_hashes(&self) -> &[u64] {
        &self.row_hashes
    }

    pub fn informative(&self) -> &[bool] {
        &self.informative
    }

    /// Mean absolute grayscale difference across the full frame (0.0..=255.0).
    pub fn mean_abs_diff(&self, other: &GrayFrame) -> f64 {
        if self.width != other.width || self.height != other.height || self.pixels.is_empty() {
            return f64::INFINITY;
        }
        let sum: u64 = self
            .pixels
            .iter()
            .zip(other.pixels.iter())
            .map(|(&a, &b)| u64::from(a.abs_diff(b)))
            .sum();
        sum as f64 / self.pixels.len() as f64
    }

    /// Mean absolute grayscale difference between `self[row]` and `other[other_row]`.
    pub fn row_diff(&self, row: usize, other: &GrayFrame, other_row: usize) -> f64 {
        if self.width != other.width
            || self.width == 0
            || row >= self.height
            || other_row >= other.height
        {
            return f64::INFINITY;
        }
        let a = &self.pixels[row * self.width..(row + 1) * self.width];
        let b = &other.pixels[other_row * other.width..(other_row + 1) * other.width];
        let sum: u64 = a
            .iter()
            .zip(b.iter())
            .map(|(&x, &y)| u64::from(x.abs_diff(y)))
            .sum();
        sum as f64 / self.width as f64
    }
}

#[inline]
fn rgba_to_luma(px: &[u8]) -> u8 {
    let r = u32::from(px[0]);
    let g = u32::from(px[1]);
    let b = u32::from(px[2]);
    let a = u32::from(px[3]);
    let luma = (77 * r + 150 * g + 29 * b + 128) >> 8;
    if a == 255 {
        luma as u8
    } else {
        ((luma * a + 127) / 255) as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StickyRegions {
    pub top: usize,
    pub bottom: usize,
}

pub struct StickyRegionDetector;

impl StickyRegionDetector {
    pub fn detect(a: &GrayFrame, b: &GrayFrame, max_fraction: f64) -> StickyRegions {
        if a.width != b.width
            || a.height != b.height
            || a.width == 0
            || a.height == 0
            || !max_fraction.is_finite()
            || max_fraction <= 0.0
        {
            return StickyRegions::default();
        }
        let limit = ((a.height as f64) * max_fraction.clamp(0.0, 1.0)) as usize;
        let limit = limit.min(a.height);

        let mut top = 0;
        while top < limit && a.row_diff(top, b, top) <= 1.0 {
            top += 1;
        }
        let mut bottom = 0;
        while bottom < limit && a.row_diff(a.height - 1 - bottom, b, a.height - 1 - bottom) <= 1.0 {
            bottom += 1;
        }
        StickyRegions { top, bottom }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetEstimate {
    /// Upward content shift in pixels: `current[r] == previous[r + dy]`.
    pub dy: usize,
    /// Match ratio (0.0..=1.0).
    pub score: f64,
}

pub struct OffsetEstimator;

impl OffsetEstimator {
    /// Primary row-hash matcher over `[top, height - bottom)`.
    pub fn estimate(
        previous: &GrayFrame,
        current: &GrayFrame,
        top: usize,
        bottom: usize,
        hint: Option<usize>,
        min_score: f64,
    ) -> Option<OffsetEstimate> {
        if previous.width != current.width || previous.height != current.height {
            return None;
        }
        let lo = top.min(previous.height);
        let hi = previous.height.saturating_sub(bottom);
        if hi <= lo {
            return None;
        }
        let band = hi - lo;
        if band < 16 {
            return None;
        }
        let min_overlap = (band / 10).max(8);
        let min_rows = 6usize;

        let ph = &previous.row_hashes;
        let ch = &current.row_hashes;
        let pi = &previous.informative;
        let ci = &current.informative;

        let mut candidates: Vec<(usize, f64, usize)> = Vec::with_capacity(band - min_overlap + 1);
        for dy in 0..=(band - min_overlap) {
            let mut compared = 0usize;
            let mut matched = 0usize;
            for r in lo..(hi - dy) {
                if pi[r + dy] || ci[r] {
                    compared += 1;
                    if ph[r + dy] == ch[r] {
                        matched += 1;
                    }
                }
            }
            if compared >= min_rows {
                candidates.push((dy, matched as f64 / compared as f64, matched));
            }
        }

        let best_score = candidates
            .iter()
            .map(|&(_, s, _)| s)
            .fold(f64::NEG_INFINITY, f64::max);
        if candidates.is_empty() || best_score < min_score {
            return None;
        }

        let threshold = best_score - 0.02;
        let near = candidates
            .iter()
            .copied()
            .filter(|&(_, s, _)| s >= threshold);
        let chosen = if let Some(hint) = hint {
            near.min_by(|a, b| {
                a.0.abs_diff(hint)
                    .cmp(&b.0.abs_diff(hint))
                    .then_with(|| b.1.total_cmp(&a.1))
                    .then_with(|| b.2.cmp(&a.2))
            })?
        } else {
            // For repeated content, the candidate with the most matched rows has the smallest shift.
            near.max_by(|a, b| {
                a.2.cmp(&b.2)
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| b.0.cmp(&a.0))
            })?
        };

        Some(OffsetEstimate {
            dy: chosen.0,
            score: chosen.1,
        })
    }

    /// Mean absolute grayscale difference in the overlap region for candidate `dy`.
    pub fn overlap_diff(
        previous: &GrayFrame,
        current: &GrayFrame,
        dy: usize,
        top: usize,
        bottom: usize,
    ) -> Option<f64> {
        if previous.width != current.width
            || previous.height != current.height
            || previous.width == 0
        {
            return None;
        }
        let lo = top.min(previous.height);
        let hi = previous.height.saturating_sub(bottom);
        let overlap = hi.checked_sub(dy)?.checked_sub(lo)?;
        if overlap < 8 {
            return None;
        }
        let mut sum = 0.0;
        for r in lo..(hi - dy) {
            sum += current.row_diff(r, previous, r + dy);
        }
        Some(sum / overlap as f64)
    }

    /// Pure-Rust fallback replacing macOS Vision `VNTranslationalImageRegistrationRequest`
    /// for photos/gradients where exact quantized row hashes fail.
    ///
    /// Uses a two-stage coarse-to-fine SAD search verified by full-resolution overlap MAD,
    /// normalized cross-correlation (NCC), and vertical-variance non-degeneracy checks.
    pub fn estimate_fallback(
        previous: &GrayFrame,
        current: &GrayFrame,
        top: usize,
        bottom: usize,
        hint: Option<usize>,
    ) -> Option<OffsetEstimate> {
        if previous.width != current.width
            || previous.height != current.height
            || previous.width == 0
        {
            return None;
        }
        let lo = top.min(previous.height);
        let hi = previous.height.saturating_sub(bottom);
        if hi <= lo {
            return None;
        }
        let band = hi - lo;
        if band < 16 {
            return None;
        }
        let min_overlap = (band / 10).max(8);
        let max_dy = band - min_overlap;

        // Build compact 16-bin horizontal row profiles for fast coarse search.
        let bins = previous.width.min(16);
        let prev_profile = build_row_profiles(previous, lo, hi, bins);
        let curr_profile = build_row_profiles(current, lo, hi, bins);

        let dy_step = if band > 512 { 2 } else { 1 };
        let row_step = if band >= 512 {
            (band / 128).clamp(2, 6)
        } else if band >= 128 {
            2
        } else {
            1
        };

        let mut coarse_scores: Vec<(usize, f64)> = Vec::with_capacity(max_dy / dy_step + 4);
        let mut dy = 0usize;
        while dy <= max_dy {
            let diff = coarse_profile_diff(&prev_profile, &curr_profile, bins, band, dy, row_step);
            coarse_scores.push((dy, diff));
            dy += dy_step;
        }
        if let Some(h) = hint {
            if h <= max_dy && h % dy_step != 0 {
                let diff =
                    coarse_profile_diff(&prev_profile, &curr_profile, bins, band, h, row_step);
                coarse_scores.push((h, diff));
            }
        }

        // Gather top coarse candidates (global minima + local minima + hint + 0).
        let mut seeds: Vec<usize> = Vec::with_capacity(32);
        seeds.push(0);
        if let Some(h) = hint {
            if h <= max_dy {
                seeds.push(h);
            }
        }
        for i in 0..coarse_scores.len() {
            let cur = coarse_scores[i].1;
            let left_ok = i == 0 || cur <= coarse_scores[i - 1].1;
            let right_ok = i + 1 == coarse_scores.len() || cur <= coarse_scores[i + 1].1;
            if left_ok && right_ok && cur < 12.0 {
                seeds.push(coarse_scores[i].0);
            }
        }
        coarse_scores.sort_by(|a, b| a.1.total_cmp(&b.1));
        for &(cand_dy, _) in coarse_scores.iter().take(12) {
            seeds.push(cand_dy);
        }

        // Expand seeds into a deduplicated fine-search candidate set.
        let radius = dy_step + 3;
        let mut evaluated = vec![false; max_dy + 1];
        let mut fine_candidates: Vec<(usize, f64)> = Vec::new();
        for seed in seeds {
            let start = seed.saturating_sub(radius);
            let end = (seed + radius).min(max_dy);
            for (cand_dy, seen) in evaluated.iter_mut().enumerate().take(end + 1).skip(start) {
                if *seen {
                    continue;
                }
                *seen = true;
                if let Some(diff) = Self::overlap_diff(previous, current, cand_dy, top, bottom) {
                    fine_candidates.push((cand_dy, diff));
                }
            }
        }

        // Match macOS `estimateWithVision`: require overlap diff < 6.0.
        let best_diff = fine_candidates
            .iter()
            .map(|&(_, d)| d)
            .fold(f64::INFINITY, f64::min);
        if !best_diff.is_finite() || best_diff >= 6.0 {
            return None;
        }

        // Keep near-best candidates for hint tie-breaking, then verify NCC + vertical variation.
        let tol = (best_diff * 0.15).clamp(0.05, 0.25);
        let mut near: Vec<(usize, f64)> = fine_candidates
            .into_iter()
            .filter(|&(_, d)| d <= best_diff + tol)
            .collect();

        if let Some(h) = hint {
            near.sort_by(|a, b| {
                a.0.abs_diff(h)
                    .cmp(&b.0.abs_diff(h))
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| a.0.cmp(&b.0))
            });
        } else {
            near.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        }

        for (cand_dy, diff) in near {
            if verify_fallback_match(previous, current, cand_dy, lo, hi) {
                let score = (1.0 - diff / 255.0).clamp(0.0, 1.0);
                return Some(OffsetEstimate { dy: cand_dy, score });
            }
        }

        None
    }
}

fn build_row_profiles(frame: &GrayFrame, lo: usize, hi: usize, bins: usize) -> Vec<u8> {
    let band = hi - lo;
    let w = frame.width;
    let mut out = vec![0u8; band * bins];
    for r in 0..band {
        let row = &frame.pixels[(lo + r) * w..(lo + r + 1) * w];
        let dst = &mut out[r * bins..(r + 1) * bins];
        for (b, slot) in dst.iter_mut().enumerate() {
            let x0 = b * w / bins;
            let x1 = ((b + 1) * w / bins).max(x0 + 1).min(w);
            let sum: u32 = row[x0..x1].iter().map(|&v| u32::from(v)).sum();
            *slot = (sum / (x1 - x0) as u32) as u8;
        }
    }
    out
}

fn coarse_profile_diff(
    prev: &[u8],
    curr: &[u8],
    bins: usize,
    band: usize,
    dy: usize,
    row_step: usize,
) -> f64 {
    let overlap = band - dy;
    let mut sum: u64 = 0;
    let mut samples: u64 = 0;
    let mut r = 0usize;
    while r < overlap {
        let p_row = &prev[(r + dy) * bins..(r + dy + 1) * bins];
        let c_row = &curr[r * bins..(r + 1) * bins];
        for b in 0..bins {
            sum += u64::from(p_row[b].abs_diff(c_row[b]));
        }
        samples += bins as u64;
        r += row_step;
    }
    if samples == 0 {
        f64::INFINITY
    } else {
        sum as f64 / samples as f64
    }
}

/// Validates that candidate `dy` has strong structural correlation (NCC >= 0.85) AND
/// genuine vertical variation (rejecting uniform solid color and pure vertical stripes).
fn verify_fallback_match(
    previous: &GrayFrame,
    current: &GrayFrame,
    dy: usize,
    lo: usize,
    hi: usize,
) -> bool {
    let overlap = match hi.checked_sub(dy).and_then(|end| end.checked_sub(lo)) {
        Some(o) if o >= 8 => o,
        _ => return false,
    };
    let w = previous.width;
    let count = (overlap * w) as f64;

    // Sample up to 32 evenly spaced columns for column-wise vertical variance check
    // (rejects flat backgrounds and pure vertical stripes where every row is identical).
    let col_step = (w / 32).max(1);
    let mut col_sum_p = vec![0.0f64; w.div_ceil(col_step)];
    let mut col_sq_p = vec![0.0f64; col_sum_p.len()];
    let mut col_sum_c = vec![0.0f64; col_sum_p.len()];
    let mut col_sq_c = vec![0.0f64; col_sum_p.len()];

    let mut sum_p = 0.0f64;
    let mut sum_c = 0.0f64;
    let mut sum_pp = 0.0f64;
    let mut sum_cc = 0.0f64;
    let mut sum_pc = 0.0f64;

    for r in lo..(hi - dy) {
        let p_row = &previous.pixels[(r + dy) * w..(r + dy + 1) * w];
        let c_row = &current.pixels[r * w..(r + 1) * w];
        for x in 0..w {
            let pv = f64::from(p_row[x]);
            let cv = f64::from(c_row[x]);
            sum_p += pv;
            sum_c += cv;
            sum_pp += pv * pv;
            sum_cc += cv * cv;
            sum_pc += pv * cv;
        }
        let mut ci = 0;
        let mut x = 0;
        while x < w {
            let pv = f64::from(p_row[x]);
            let cv = f64::from(c_row[x]);
            col_sum_p[ci] += pv;
            col_sq_p[ci] += pv * pv;
            col_sum_c[ci] += cv;
            col_sq_c[ci] += cv * cv;
            ci += 1;
            x += col_step;
        }
    }

    let n_rows = overlap as f64;
    let mut mean_col_var_p = 0.0f64;
    let mut mean_col_var_c = 0.0f64;
    let n_cols = col_sum_p.len() as f64;
    for i in 0..col_sum_p.len() {
        let mp = col_sum_p[i] / n_rows;
        let mc = col_sum_c[i] / n_rows;
        mean_col_var_p += (col_sq_p[i] / n_rows - mp * mp).max(0.0);
        mean_col_var_c += (col_sq_c[i] / n_rows - mc * mc).max(0.0);
    }
    mean_col_var_p /= n_cols;
    mean_col_var_c /= n_cols;

    // Require vertical stddev >= 1.5 gray levels so flat frames and vertical stripes cannot match.
    if mean_col_var_p < 2.25 || mean_col_var_c < 2.25 {
        return false;
    }

    let mean_p = sum_p / count;
    let mean_c = sum_c / count;
    let var_p = (sum_pp / count - mean_p * mean_p).max(0.0);
    let var_c = (sum_cc / count - mean_c * mean_c).max(0.0);
    let denom = (var_p * var_c).sqrt();
    if denom <= 1e-6 {
        return false;
    }
    let cov = sum_pc / count - mean_p * mean_c;
    let ncc = cov / denom;
    ncc >= 0.85
}

#[derive(Debug, Clone, Copy)]
pub struct StitchConfig {
    pub max_height: u32,
    pub sample_width: usize,
    pub sticky_max_fraction: f64,
    pub sticky_accept_fraction: f64,
    pub stable_diff_threshold: f64,
    pub min_match_score: f64,
}

impl Default for StitchConfig {
    fn default() -> Self {
        Self {
            max_height: MAX_STITCH_HEIGHT,
            sample_width: DEFAULT_SAMPLE_WIDTH,
            sticky_max_fraction: STICKY_MAX_FRACTION,
            sticky_accept_fraction: STICKY_ACCEPT_COMBINED_FRACTION,
            stable_diff_threshold: STABLE_DIFF_THRESHOLD,
            min_match_score: DEFAULT_MIN_MATCH_SCORE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchStepResult {
    Unchanged,
    Appended { dy: usize, total_height: u32 },
    Failed,
    Backward,
    LimitReached { total_height: u32 },
}

/// Stitches sequential downward-scrolled frames into a single tall image.
pub struct Stitcher {
    width: u32,
    frame_height: u32,
    top: usize,
    bottom: usize,
    first: RgbaImage,
    last: RgbaImage,
    strips: Vec<RgbaImage>,
    strips_height: u32,
}

impl Stitcher {
    pub fn new(first: RgbaImage) -> Option<Self> {
        if first.width() == 0 || first.height() <= 16 {
            return None;
        }
        let width = first.width();
        let frame_height = first.height();
        let last = first.clone();
        Some(Self {
            width,
            frame_height,
            top: 0,
            bottom: 0,
            first,
            last,
            strips: Vec::new(),
            strips_height: 0,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn frame_height(&self) -> u32 {
        self.frame_height
    }

    pub const fn top(&self) -> usize {
        self.top
    }

    pub const fn bottom(&self) -> usize {
        self.bottom
    }

    pub fn appended_count(&self) -> usize {
        self.strips.len()
    }

    pub const fn total_height(&self) -> u32 {
        self.frame_height + self.strips_height
    }

    /// Sets sticky header/footer heights; may only be called before appending any strip.
    pub fn set_sticky(&mut self, top: usize, bottom: usize) {
        if !self.strips.is_empty() {
            return;
        }
        let mut t = top;
        let mut b = bottom;
        let max_total = (self.frame_height as usize).saturating_sub(16);
        if t.saturating_add(b) > max_total {
            let excess = t.saturating_add(b) - max_total;
            let cut_top = t.min(excess.div_ceil(2));
            t -= cut_top;
            b = b.saturating_sub(excess - cut_top);
        }
        self.top = t;
        self.bottom = b;
    }

    /// Appends a frame whose content shifted upward by `dy` pixels.
    pub fn append(&mut self, frame: RgbaImage, dy: usize) -> bool {
        self.append_clamped(frame, dy, dy) == dy && dy > 0
    }

    /// Appends up to `max_rows` contiguous newly exposed rows from `frame` (scrolled by `dy`).
    /// Crops starting at `frame_height - bottom - dy` so clamping never skips intermediate content.
    fn append_clamped(&mut self, frame: RgbaImage, dy: usize, max_rows: usize) -> usize {
        let fh = self.frame_height as usize;
        let scrollable = fh.saturating_sub(self.top + self.bottom);
        if frame.width() != self.width
            || frame.height() != self.frame_height
            || dy == 0
            || dy > scrollable
        {
            return 0;
        }
        let take = dy.min(max_rows);
        if take == 0 {
            return 0;
        }
        let Ok(take_u32) = u32::try_from(take) else {
            return 0;
        };
        let Some(new_strips_h) = self.strips_height.checked_add(take_u32) else {
            return 0;
        };
        if self.frame_height.checked_add(new_strips_h).is_none() {
            return 0;
        }

        let y = fh - self.bottom - dy;
        let Ok(y_i32) = i32::try_from(y) else {
            return 0;
        };
        let Ok(w_i32) = i32::try_from(self.width) else {
            return 0;
        };
        let Ok(h_i32) = i32::try_from(take) else {
            return 0;
        };

        let Some(strip) = frame.crop(RectI::new(0, y_i32, w_i32, h_i32)) else {
            return 0;
        };
        self.strips.push(strip);
        self.strips_height = new_strips_h;
        self.last = frame;
        take
    }

    /// Composites the stitched image (`scale < 1.0` produces a scaled thumbnail).
    pub fn make_image(&self, scale: f32) -> Option<RgbaImage> {
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let total_h = self.total_height();
        let row_bytes = (self.width as usize).checked_mul(4)?;
        let first_rows = (self.frame_height as usize).checked_sub(self.bottom)?;
        let footer_rows = self.bottom;

        // Exact 1:1 path: direct contiguous row copies with zero interpolation loss.
        if (scale - 1.0).abs() < 1e-6 {
            let total_bytes = row_bytes.checked_mul(total_h as usize)?;
            let mut out = Vec::with_capacity(total_bytes);
            if first_rows > 0 {
                out.extend_from_slice(&self.first.data()[..first_rows * row_bytes]);
            }
            for strip in &self.strips {
                out.extend_from_slice(strip.data());
            }
            if footer_rows > 0 {
                let start = first_rows * row_bytes;
                out.extend_from_slice(&self.last.data()[start..start + footer_rows * row_bytes]);
            }
            return RgbaImage::new(self.width, total_h, out).ok();
        }

        // Scaled thumbnail path: sample directly across segments without allocating full-res buffer.
        let out_w = ((f64::from(self.width) * f64::from(scale)).round() as i64).max(1);
        let out_h = ((f64::from(total_h) * f64::from(scale)).round() as i64).max(1);
        let out_w = u32::try_from(out_w).ok()?;
        let out_h = u32::try_from(out_h).ok()?;
        let out_len = (out_w as usize)
            .checked_mul(out_h as usize)?
            .checked_mul(4)?;

        // Build ordered virtual-row segments: (y_end_exclusive, y_start, bytes).
        let mut segments: Vec<(usize, usize, &[u8])> = Vec::with_capacity(self.strips.len() + 2);
        let mut cursor = 0usize;
        if first_rows > 0 {
            segments.push((
                cursor + first_rows,
                cursor,
                &self.first.data()[..first_rows * row_bytes],
            ));
            cursor += first_rows;
        }
        for strip in &self.strips {
            let sh = strip.height() as usize;
            if sh > 0 {
                segments.push((cursor + sh, cursor, strip.data()));
                cursor += sh;
            }
        }
        if footer_rows > 0 {
            let start = first_rows * row_bytes;
            segments.push((
                cursor + footer_rows,
                cursor,
                &self.last.data()[start..start + footer_rows * row_bytes],
            ));
        }

        let row_at = |y: usize| -> &[u8] {
            let idx = segments.partition_point(|&(y_end, _, _)| y_end <= y);
            let (_, y_start, bytes) = segments[idx];
            let local_y = y - y_start;
            &bytes[local_y * row_bytes..(local_y + 1) * row_bytes]
        };

        let src_w = self.width as usize;
        let src_h = total_h as usize;
        let dw = out_w as usize;
        let dh = out_h as usize;

        let x_samples: Vec<(usize, usize, f32)> = (0..dw)
            .map(|x| {
                let sx = (((x as f64 + 0.5) * src_w as f64) / dw as f64 - 0.5)
                    .clamp(0.0, (src_w - 1) as f64);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(src_w - 1);
                (x0, x1, (sx - x0 as f64) as f32)
            })
            .collect();

        let mut out = vec![0u8; out_len];
        for y in 0..dh {
            let sy = (((y as f64 + 0.5) * src_h as f64) / dh as f64 - 0.5)
                .clamp(0.0, (src_h - 1) as f64);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(src_h - 1);
            let fy = (sy - y0 as f64) as f32;

            let row0 = row_at(y0);
            let row1 = row_at(y1);
            let dst_row = &mut out[y * dw * 4..(y + 1) * dw * 4];

            for (x, &(x0, x1, fx)) in x_samples.iter().enumerate() {
                let p00 = &row0[x0 * 4..x0 * 4 + 4];
                let p10 = &row0[x1 * 4..x1 * 4 + 4];
                let p01 = &row1[x0 * 4..x0 * 4 + 4];
                let p11 = &row1[x1 * 4..x1 * 4 + 4];

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let dst_px = &mut dst_row[x * 4..x * 4 + 4];
                for ch in 0..4 {
                    dst_px[ch] = (p00[ch] as f32 * w00
                        + p10[ch] as f32 * w10
                        + p01[ch] as f32 * w01
                        + p11[ch] as f32 * w11)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }

        RgbaImage::new(out_w, out_h, out).ok()
    }
}

/// High-level frame processor used by `ScrollSession` and integration tests.
pub struct StitchPipeline {
    config: StitchConfig,
    stitcher: Stitcher,
    last_gray: GrayFrame,
    sticky_decided: bool,
}

impl StitchPipeline {
    pub fn new(first: RgbaImage, config: StitchConfig) -> Option<Self> {
        let last_gray = GrayFrame::from_rgba(&first, config.sample_width)?;
        let stitcher = Stitcher::new(first)?;
        Some(Self {
            config,
            stitcher,
            last_gray,
            sticky_decided: false,
        })
    }

    pub fn process_frame(&mut self, frame: RgbaImage, hint: Option<usize>) -> StitchStepResult {
        if self.stitcher.total_height() >= self.config.max_height {
            return StitchStepResult::LimitReached {
                total_height: self.stitcher.total_height(),
            };
        }
        if frame.width() != self.stitcher.width() || frame.height() != self.stitcher.frame_height()
        {
            return StitchStepResult::Failed;
        }
        let Some(current) = GrayFrame::from_rgba(&frame, self.config.sample_width) else {
            return StitchStepResult::Failed;
        };
        if current.mean_abs_diff(&self.last_gray) < self.config.stable_diff_threshold {
            return StitchStepResult::Unchanged;
        }

        let (mut top, mut bottom) = (self.stitcher.top(), self.stitcher.bottom());
        if !self.sticky_decided {
            let sticky = StickyRegionDetector::detect(
                &self.last_gray,
                &current,
                self.config.sticky_max_fraction,
            );
            // If too few rows changed (e.g., cursor blink or hover highlight), don't treat
            // the unchanged region as a sticky header/footer.
            if ((sticky.top + sticky.bottom) as f64)
                < (current.height() as f64) * self.config.sticky_accept_fraction
            {
                top = sticky.top;
                bottom = sticky.bottom;
            } else {
                top = 0;
                bottom = 0;
            }
        }

        let estimate = OffsetEstimator::estimate(
            &self.last_gray,
            &current,
            top,
            bottom,
            hint,
            self.config.min_match_score,
        )
        .or_else(|| {
            OffsetEstimator::estimate_fallback(&self.last_gray, &current, top, bottom, hint)
        });

        let Some(estimate) = estimate else {
            let reverse = OffsetEstimator::estimate(
                &current,
                &self.last_gray,
                top,
                bottom,
                None,
                self.config.min_match_score,
            )
            .or_else(|| {
                OffsetEstimator::estimate_fallback(&current, &self.last_gray, top, bottom, None)
            });
            return if reverse.is_some_and(|r| r.dy > 0) {
                StitchStepResult::Backward
            } else {
                StitchStepResult::Failed
            };
        };

        if estimate.dy == 0 {
            return StitchStepResult::Unchanged;
        }

        if !self.sticky_decided {
            self.stitcher.set_sticky(top, bottom);
            self.sticky_decided = true;
        }

        let remaining = self
            .config
            .max_height
            .saturating_sub(self.stitcher.total_height()) as usize;
        if remaining == 0 {
            return StitchStepResult::LimitReached {
                total_height: self.stitcher.total_height(),
            };
        }

        if estimate.dy <= remaining {
            if !self.stitcher.append(frame, estimate.dy) {
                return StitchStepResult::Failed;
            }
            self.last_gray = current;
            let total_height = self.stitcher.total_height();
            if total_height >= self.config.max_height {
                StitchStepResult::LimitReached { total_height }
            } else {
                StitchStepResult::Appended {
                    dy: estimate.dy,
                    total_height,
                }
            }
        } else {
            let added = self.stitcher.append_clamped(frame, estimate.dy, remaining);
            if added == 0 {
                return StitchStepResult::Failed;
            }
            self.last_gray = current;
            StitchStepResult::LimitReached {
                total_height: self.stitcher.total_height(),
            }
        }
    }

    pub const fn config(&self) -> StitchConfig {
        self.config
    }

    pub const fn width(&self) -> u32 {
        self.stitcher.width()
    }

    pub const fn total_height(&self) -> u32 {
        self.stitcher.total_height()
    }

    pub fn appended_count(&self) -> usize {
        self.stitcher.appended_count()
    }

    pub const fn sticky_decided(&self) -> bool {
        self.sticky_decided
    }

    pub const fn sticky_top(&self) -> usize {
        self.stitcher.top()
    }

    pub const fn sticky_bottom(&self) -> usize {
        self.stitcher.bottom()
    }

    pub fn last_gray(&self) -> &GrayFrame {
        &self.last_gray
    }

    pub fn make_image(&self, scale: f32) -> Option<RgbaImage> {
        self.stitcher.make_image(scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::RgbaColor;

    const TEST_WIDTH: u32 = 320;
    const TEST_HEADER: u32 = 40;
    const TEST_FOOTER: u32 = 30;
    const TEST_BODY: u32 = 400;

    /// Direct port of `StitchingTests.makeContent(height:)`:
    /// pseudo-random blocky content approximating text and icons.
    fn make_content(height: u32) -> RgbaImage {
        let w = TEST_WIDTH as usize;
        let h = height as usize;
        let mut bytes = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let mut hash = ((x / 6) as u32).wrapping_mul(73_856_093)
                    ^ ((y / 2) as u32).wrapping_mul(19_349_663);
                hash = (hash ^ (hash >> 13)).wrapping_mul(0x5bd1_e995);
                hash ^= hash >> 15;
                let i = (y * w + x) * 4;
                bytes[i] = (hash & 0xff) as u8;
                bytes[i + 1] = ((hash >> 8) & 0xff) as u8;
                bytes[i + 2] = ((hash >> 16) & 0xff) as u8;
                bytes[i + 3] = 255;
            }
        }
        RgbaImage::new(TEST_WIDTH, height, bytes).unwrap()
    }

    fn fill_rect(img: &mut RgbaImage, rect: RectI, color: RgbaColor) {
        let patch = RgbaImage::solid(rect.width as u32, rect.height as u32, color);
        img.blit(&patch, rect.x, rect.y);
    }

    /// Direct port of `StitchingTests.compose(content:offset:bodyHeight:)` in top-left coordinates:
    /// sticky header (`[0, header)`), content slice (`[offset, offset + body_height)`),
    /// sticky footer (`[header + body_height, total)`).
    fn compose(content: &RgbaImage, offset: u32, body_height: u32) -> RgbaImage {
        let total = TEST_HEADER + body_height + TEST_FOOTER;
        let mut img = RgbaImage::solid(TEST_WIDTH, total, RgbaColor::BLACK);

        // Sticky header (blue bar + white title block)
        fill_rect(
            &mut img,
            RectI::new(0, 0, TEST_WIDTH as i32, TEST_HEADER as i32),
            RgbaColor::rgb(51, 102, 204),
        );
        fill_rect(&mut img, RectI::new(10, 14, 120, 16), RgbaColor::WHITE);

        // Scrollable content body
        let slice = content
            .crop(RectI::new(
                0,
                offset as i32,
                TEST_WIDTH as i32,
                body_height as i32,
            ))
            .unwrap();
        img.blit(&slice, 0, TEST_HEADER as i32);

        // Sticky footer (light gray bar + dark input box)
        let footer_y = (TEST_HEADER + body_height) as i32;
        fill_rect(
            &mut img,
            RectI::new(0, footer_y, TEST_WIDTH as i32, TEST_FOOTER as i32),
            RgbaColor::rgb(230, 230, 230),
        );
        fill_rect(
            &mut img,
            RectI::new(20, footer_y + 10, 200, 12),
            RgbaColor::rgb(26, 26, 26),
        );

        img
    }

    // --- Ported 5 tests from Tests/MiniShotCoreTests/StitchingTests.swift ---

    #[test]
    fn test_sticky_region_detection() {
        let content = make_content(1200);
        let a =
            GrayFrame::from_rgba(&compose(&content, 0, TEST_BODY), DEFAULT_SAMPLE_WIDTH).unwrap();
        let b =
            GrayFrame::from_rgba(&compose(&content, 150, TEST_BODY), DEFAULT_SAMPLE_WIDTH).unwrap();
        let sticky = StickyRegionDetector::detect(&a, &b, STICKY_MAX_FRACTION);
        assert_eq!(sticky.top, TEST_HEADER as usize);
        assert_eq!(sticky.bottom, TEST_FOOTER as usize);
    }

    #[test]
    fn test_no_movement_gives_zero() {
        let content = make_content(1200);
        let a =
            GrayFrame::from_rgba(&compose(&content, 100, TEST_BODY), DEFAULT_SAMPLE_WIDTH).unwrap();
        let est = OffsetEstimator::estimate(&a, &a, 0, 0, None, DEFAULT_MIN_MATCH_SCORE);
        assert_eq!(est.map(|e| e.dy), Some(0));
    }

    #[test]
    fn test_offsets_and_stitch_reproduce_original() {
        let steps: [u32; 8] = [150, 230, 220, 200, 340, 10, 90, 300];
        let mut offsets = vec![0u32];
        for &s in &steps {
            offsets.push(*offsets.last().unwrap() + s);
        }
        let last_offset = *offsets.last().unwrap();
        let content = make_content(last_offset + TEST_BODY);
        let frames: Vec<RgbaImage> = offsets
            .iter()
            .map(|&off| compose(&content, off, TEST_BODY))
            .collect();
        let grays: Vec<GrayFrame> = frames
            .iter()
            .map(|f| GrayFrame::from_rgba(f, DEFAULT_SAMPLE_WIDTH).unwrap())
            .collect();

        let sticky = StickyRegionDetector::detect(&grays[0], &grays[1], STICKY_MAX_FRACTION);
        let mut stitcher = Stitcher::new(frames[0].clone()).unwrap();
        stitcher.set_sticky(sticky.top, sticky.bottom);

        for i in 1..frames.len() {
            let est = OffsetEstimator::estimate(
                &grays[i - 1],
                &grays[i],
                stitcher.top(),
                stitcher.bottom(),
                None,
                DEFAULT_MIN_MATCH_SCORE,
            );
            assert_eq!(
                est.map(|e| e.dy),
                Some(steps[i - 1] as usize),
                "frame {i} offset mismatch"
            );
            assert!(stitcher.append(frames[i].clone(), est.unwrap().dy));
        }

        let expected = compose(&content, 0, last_offset + TEST_BODY);
        let result = stitcher.make_image(1.0).unwrap();
        assert_eq!(result.width(), expected.width());
        assert_eq!(result.height(), expected.height());
        assert_eq!(result.data(), expected.data(), "stitched pixels differ");
    }

    #[test]
    fn test_backward_scroll_is_not_matched_forward() {
        let content = make_content(1200);
        let a =
            GrayFrame::from_rgba(&compose(&content, 300, TEST_BODY), DEFAULT_SAMPLE_WIDTH).unwrap();
        let b =
            GrayFrame::from_rgba(&compose(&content, 150, TEST_BODY), DEFAULT_SAMPLE_WIDTH).unwrap();
        assert_eq!(
            OffsetEstimator::estimate(
                &a,
                &b,
                TEST_HEADER as usize,
                TEST_FOOTER as usize,
                None,
                DEFAULT_MIN_MATCH_SCORE,
            ),
            None
        );
        assert_eq!(
            OffsetEstimator::estimate(
                &b,
                &a,
                TEST_HEADER as usize,
                TEST_FOOTER as usize,
                None,
                DEFAULT_MIN_MATCH_SCORE,
            )
            .map(|e| e.dy),
            Some(150)
        );
    }

    #[test]
    fn test_thumbnail() {
        let content = make_content(1200);
        let stitcher = Stitcher::new(compose(&content, 0, TEST_BODY)).unwrap();
        let thumb = stitcher.make_image(0.5).unwrap();
        assert_eq!(thumb.width(), TEST_WIDTH / 2);
        assert_eq!(thumb.height(), (TEST_HEADER + TEST_BODY + TEST_FOOTER) / 2);
    }

    // --- Additional thorough unit tests ---

    /// Smooth horizontally uniform vertical gradient: every row has `hi - lo == 0 < 16`,
    /// so primary row-hash matching returns `None` and `estimate_fallback` must align it.
    fn make_smooth_gradient(height: u32) -> RgbaImage {
        let w = TEST_WIDTH as usize;
        let h = height as usize;
        let mut bytes = vec![255u8; w * h * 4];
        for y in 0..h {
            // Smooth non-linear vertical gradient with unique local slope.
            let t = y as f64 / (h.max(1) as f64);
            let r = (20.0 + 210.0 * t + 18.0 * (t * 11.0).sin()).clamp(0.0, 255.0) as u8;
            let g = (30.0 + 180.0 * t + 15.0 * (t * 7.0).cos()).clamp(0.0, 255.0) as u8;
            let b = (230.0 - 170.0 * t).clamp(0.0, 255.0) as u8;
            for x in 0..w {
                let i = (y * w + x) * 4;
                bytes[i] = r;
                bytes[i + 1] = g;
                bytes[i + 2] = b;
                bytes[i + 3] = 255;
            }
        }
        RgbaImage::new(TEST_WIDTH, height, bytes).unwrap()
    }

    #[test]
    fn fallback_estimator_aligns_smooth_gradient_and_rejects_backward() {
        let grad = make_smooth_gradient(1000);
        let f0 = grad.crop(RectI::new(0, 0, TEST_WIDTH as i32, 400)).unwrap();
        let f1 = grad
            .crop(RectI::new(0, 137, TEST_WIDTH as i32, 400))
            .unwrap();
        let g0 = GrayFrame::from_rgba(&f0, DEFAULT_SAMPLE_WIDTH).unwrap();
        let g1 = GrayFrame::from_rgba(&f1, DEFAULT_SAMPLE_WIDTH).unwrap();

        // Primary row-hash matcher has 0 informative rows and returns None.
        assert_eq!(
            OffsetEstimator::estimate(&g0, &g1, 0, 0, None, DEFAULT_MIN_MATCH_SCORE),
            None
        );

        // Fallback aligns exact pixel offset 137.
        let est = OffsetEstimator::estimate_fallback(&g0, &g1, 0, 0, None).unwrap();
        assert_eq!(est.dy, 137);
        assert!(est.score > 0.99);

        // Backward scroll on smooth gradient is rejected.
        assert_eq!(
            OffsetEstimator::estimate_fallback(&g1, &g0, 0, 0, None),
            None
        );
    }

    #[test]
    fn fallback_estimator_handles_noisy_photo_and_rejects_degenerate_frames() {
        // Textured content with per-pixel noise (+/- 2) that breaks exact row hashes.
        let content = make_content(1000);
        let f0 = content
            .crop(RectI::new(0, 50, TEST_WIDTH as i32, 400))
            .unwrap();
        let mut f1 = content
            .crop(RectI::new(0, 225, TEST_WIDTH as i32, 400))
            .unwrap();
        for (idx, px) in f1.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let delta: i16 = match idx % 5 {
                0 => 2,
                1 => -2,
                2 => 1,
                3 => -1,
                _ => 0,
            };
            for ch in &mut px[..3] {
                *ch = (i16::from(*ch) + delta).clamp(0, 255) as u8;
            }
        }
        let g0 = GrayFrame::from_rgba(&f0, DEFAULT_SAMPLE_WIDTH).unwrap();
        let g1 = GrayFrame::from_rgba(&f1, DEFAULT_SAMPLE_WIDTH).unwrap();

        let est = OffsetEstimator::estimate_fallback(&g0, &g1, 0, 0, Some(170)).unwrap();
        assert_eq!(est.dy, 175);
        assert!(est.score > 0.98);

        // Solid uniform frames must NOT produce a spurious offset.
        let solid = GrayFrame::from_rgba(
            &RgbaImage::solid(200, 200, RgbaColor::rgb(120, 120, 120)),
            DEFAULT_SAMPLE_WIDTH,
        )
        .unwrap();
        assert_eq!(
            OffsetEstimator::estimate_fallback(&solid, &solid, 0, 0, None),
            None
        );

        // Pure vertical stripes (constant along Y) must NOT produce a spurious offset.
        let mut stripes = RgbaImage::solid(200, 200, RgbaColor::BLACK);
        for y in 0..200 {
            for x in 0..200 {
                if (x / 10) % 2 == 0 {
                    stripes.set_pixel(x, y, RgbaColor::WHITE);
                }
            }
        }
        let gs = GrayFrame::from_rgba(&stripes, DEFAULT_SAMPLE_WIDTH).unwrap();
        assert_eq!(
            OffsetEstimator::estimate_fallback(&gs, &gs, 0, 0, None),
            None
        );
    }

    #[test]
    fn pipeline_handles_sticky_unchanged_backward_and_footer_reattach() {
        let steps: [u32; 3] = [140, 180, 120];
        let total_scroll: u32 = steps.iter().sum();
        let content = make_content(total_scroll + TEST_BODY);
        let f0 = compose(&content, 0, TEST_BODY);
        let f1 = compose(&content, 140, TEST_BODY);
        let f2 = compose(&content, 320, TEST_BODY);
        let f3 = compose(&content, 440, TEST_BODY);

        let mut pipe = StitchPipeline::new(f0.clone(), StitchConfig::default()).unwrap();
        assert!(!pipe.sticky_decided());

        // Identical frame -> Unchanged, sticky still undecided.
        assert_eq!(pipe.process_frame(f0, None), StitchStepResult::Unchanged);
        assert!(!pipe.sticky_decided());

        // First real movement decides sticky header & footer.
        assert_eq!(
            pipe.process_frame(f1.clone(), None),
            StitchStepResult::Appended {
                dy: 140,
                total_height: TEST_HEADER + TEST_BODY + TEST_FOOTER + 140,
            }
        );
        assert!(pipe.sticky_decided());
        assert_eq!(pipe.sticky_top(), TEST_HEADER as usize);
        assert_eq!(pipe.sticky_bottom(), TEST_FOOTER as usize);

        // Backward scroll returns Backward without modifying stitched height.
        let f_back = compose(&content, 60, TEST_BODY);
        assert_eq!(pipe.process_frame(f_back, None), StitchStepResult::Backward);
        assert_eq!(pipe.appended_count(), 1);

        // Continue forward scrolling.
        assert_eq!(
            pipe.process_frame(f2, Some(180)),
            StitchStepResult::Appended {
                dy: 180,
                total_height: TEST_HEADER + TEST_BODY + TEST_FOOTER + 320,
            }
        );
        assert_eq!(
            pipe.process_frame(f3, Some(120)),
            StitchStepResult::Appended {
                dy: 120,
                total_height: TEST_HEADER + TEST_BODY + TEST_FOOTER + 440,
            }
        );

        let expected = compose(&content, 0, total_scroll + TEST_BODY);
        let stitched = pipe.make_image(1.0).unwrap();
        assert_eq!(stitched, expected);
    }

    #[test]
    fn pipeline_clamps_seamlessly_at_max_height() {
        let content = make_content(1200);
        let f0 = compose(&content, 0, TEST_BODY); // height = 470
        let f1 = compose(&content, 200, TEST_BODY); // +200 -> would be 670
        let f2 = compose(&content, 400, TEST_BODY);

        let config = StitchConfig {
            max_height: 570, // only +100 allowed beyond first frame (470)
            ..StitchConfig::default()
        };
        let mut pipe = StitchPipeline::new(f0, config).unwrap();

        assert_eq!(
            pipe.process_frame(f1, None),
            StitchStepResult::LimitReached { total_height: 570 }
        );
        assert_eq!(pipe.total_height(), 570);

        // Further frames stay at LimitReached without growing past max_height.
        assert_eq!(
            pipe.process_frame(f2, None),
            StitchStepResult::LimitReached { total_height: 570 }
        );
        assert_eq!(pipe.total_height(), 570);

        // Clamped output must be pixel-exact contiguous content [0..500) + sticky header & footer!
        let expected = compose(&content, 0, TEST_BODY + 100);
        let stitched = pipe.make_image(1.0).unwrap();
        assert_eq!(stitched, expected);
    }

    #[test]
    fn stitcher_edge_guards() {
        // Height <= 16 rejected.
        assert!(Stitcher::new(RgbaImage::solid(64, 16, RgbaColor::WHITE)).is_none());

        let base = RgbaImage::solid(64, 100, RgbaColor::WHITE);
        let mut st = Stitcher::new(base.clone()).unwrap();
        // Excessive sticky regions are trimmed to keep at least 16 scrollable rows.
        st.set_sticky(60, 50);
        assert_eq!(st.top() + st.bottom(), 84);

        // Invalid appends fail cleanly.
        assert!(!st.append(base.clone(), 0));
        assert!(!st.append(base.clone(), 17)); // > 16 scrollable rows
        assert!(!st.append(RgbaImage::solid(32, 100, RgbaColor::WHITE), 10));

        // Valid append succeeds; subsequent set_sticky is ignored.
        assert!(st.append(base, 10));
        let (prev_top, prev_bottom) = (st.top(), st.bottom());
        st.set_sticky(0, 0);
        assert_eq!((st.top(), st.bottom()), (prev_top, prev_bottom));

        // Sticky footer is taken from the last appended frame on finalize.
        let content = make_content(800);
        let f0 = compose(&content, 0, TEST_BODY);
        let mut f1 = compose(&content, 100, TEST_BODY);
        let footer_marker = RgbaColor::rgb(250, 10, 250);
        let footer_y = TEST_HEADER + TEST_BODY + 5;
        f1.set_pixel(15, footer_y, footer_marker);
        let mut st2 = Stitcher::new(f0).unwrap();
        st2.set_sticky(TEST_HEADER as usize, TEST_FOOTER as usize);
        assert!(st2.append(f1, 100));
        let out = st2.make_image(1.0).unwrap();
        assert_eq!(
            out.pixel(15, TEST_HEADER + TEST_BODY + 100 + 5),
            Some(footer_marker)
        );
    }
}
