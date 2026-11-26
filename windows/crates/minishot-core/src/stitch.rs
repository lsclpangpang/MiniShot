//! Scrolling capture alignment and stitching engine.
//!
//! Ported with algorithmic parity from macOS `Sources/MiniShotCore/` and `ScrollSession.swift`:
//! - `GrayFrame`: horizontally downsampled to 256px width, preserving exact pixel height;
//!   per-row FNV-1a hashes of quantized (`v >> 2`) luma and `informative` row mask (`hi - lo >= 16`).
//! - `StickyRegionDetector`: detects static top/bottom bars (`row_diff <= 1.0`, `max_fraction = 0.4`).
//! - `OffsetEstimator`: exhaustive row-hash matching + pure-Rust coarse-to-fine fallback
//!   for gradients/photos where row hashes fail.
//! - `Stitcher` & `StitchPipeline`: stitches `first[0..H-bottom]` + newly exposed strips + `last[H-bottom..H]`.

use crate::image::RgbaImage;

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
        let _ = (image, sample_width);
        todo!("Stage 2 minishot-core: implement GrayFrame::from_rgba")
    }

    pub fn from_gray_pixels(width: usize, height: usize, pixels: Vec<u8>) -> Self {
        let _ = (width, height, pixels);
        todo!("Stage 2 minishot-core: implement GrayFrame::from_gray_pixels")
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
        let _ = other;
        todo!("Stage 2 minishot-core: implement GrayFrame::mean_abs_diff")
    }

    /// Mean absolute grayscale difference between `self[row]` and `other[other_row]`.
    pub fn row_diff(&self, row: usize, other: &GrayFrame, other_row: usize) -> f64 {
        let _ = (row, other, other_row);
        todo!("Stage 2 minishot-core: implement GrayFrame::row_diff")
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
        let _ = (a, b, max_fraction);
        todo!("Stage 2 minishot-core: implement StickyRegionDetector::detect")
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
        let _ = (previous, current, top, bottom, hint, min_score);
        todo!("Stage 2 minishot-core: implement OffsetEstimator::estimate")
    }

    /// Mean absolute grayscale difference in the overlap region for candidate `dy`.
    pub fn overlap_diff(
        previous: &GrayFrame,
        current: &GrayFrame,
        dy: usize,
        top: usize,
        bottom: usize,
    ) -> Option<f64> {
        let _ = (previous, current, dy, top, bottom);
        todo!("Stage 2 minishot-core: implement OffsetEstimator::overlap_diff")
    }

    /// Pure-Rust fallback replacing macOS Vision `VNTranslationalImageRegistrationRequest`
    /// for photos/gradients where exact quantized row hashes fail.
    pub fn estimate_fallback(
        previous: &GrayFrame,
        current: &GrayFrame,
        top: usize,
        bottom: usize,
        hint: Option<usize>,
    ) -> Option<OffsetEstimate> {
        let _ = (previous, current, top, bottom, hint);
        todo!("Stage 2 minishot-core: implement OffsetEstimator::estimate_fallback")
    }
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
    #[allow(dead_code)]
    first: RgbaImage,
    #[allow(dead_code)]
    last: RgbaImage,
    strips: Vec<RgbaImage>,
    strips_height: u32,
}

impl Stitcher {
    pub fn new(first: RgbaImage) -> Option<Self> {
        let _ = first;
        todo!("Stage 2 minishot-core: implement Stitcher::new")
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
        let _ = (top, bottom);
        todo!("Stage 2 minishot-core: implement Stitcher::set_sticky")
    }

    /// Appends a frame whose content shifted upward by `dy` pixels.
    pub fn append(&mut self, frame: RgbaImage, dy: usize) -> bool {
        let _ = (frame, dy);
        todo!("Stage 2 minishot-core: implement Stitcher::append")
    }

    /// Composites the stitched image (`scale < 1.0` produces a scaled thumbnail).
    pub fn make_image(&self, scale: f32) -> Option<RgbaImage> {
        let _ = scale;
        todo!("Stage 2 minishot-core: implement Stitcher::make_image")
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
        let _ = (first, config);
        todo!("Stage 2 minishot-core: implement StitchPipeline::new")
    }

    pub fn process_frame(&mut self, frame: RgbaImage, hint: Option<usize>) -> StitchStepResult {
        let _ = (frame, hint);
        todo!("Stage 2 minishot-core: implement StitchPipeline::process_frame")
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

    pub fn last_gray(&self) -> &GrayFrame {
        &self.last_gray
    }

    pub fn make_image(&self, scale: f32) -> Option<RgbaImage> {
        self.stitcher.make_image(scale)
    }
}
