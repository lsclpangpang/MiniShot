//! Platform-independent core primitives for MiniShot Windows:
//! pixel buffers & geometry (`image`), scrolling capture alignment & stitching (`stitch`),
//! persistent configuration & hotkeys (`settings`), and PNG/JPEG export (`exporter`).
//!
//! All coordinates across the Windows workspace use a **top-left origin** (`x` right, `y` down).

pub mod exporter;
pub mod image;
pub mod settings;
pub mod stitch;

pub use exporter::{ExportError, BASE_DPI, JPEG_QUALITY};
pub use image::{ImageError, PointF, PointI, RectF, RectI, RgbaColor, RgbaImage, SizeF, SizeU};
pub use settings::{
    DoneAction, ExportAction, ImageFormat, KeyCombo, Modifiers, ScrollMode, Settings, SettingsError,
};
pub use stitch::{
    GrayFrame, OffsetEstimate, OffsetEstimator, StitchConfig, StitchPipeline, StitchStepResult,
    Stitcher, StickyRegionDetector, StickyRegions,
};
