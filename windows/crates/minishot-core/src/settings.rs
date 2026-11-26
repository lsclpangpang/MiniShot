//! Persistent user settings and Windows virtual-key hotkey representation.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("failed to read or write settings file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to serialize settings: {0}")]
    Json(#[from] serde_json::Error),
}

/// Bitmask of Windows hotkey modifiers (matches Win32 `MOD_ALT`, `MOD_CONTROL`, `MOD_SHIFT`, `MOD_WIN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Modifiers(u32);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const ALT: Self = Self(0x0001);
    pub const CTRL: Self = Self(0x0002);
    pub const SHIFT: Self = Self(0x0004);
    pub const WIN: Self = Self(0x0008);

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 0x000F)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Global hotkey combination using Windows Virtual-Key codes (`VK_*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyCombo {
    /// Win32 Virtual-Key code (e.g., `0x41` for `'A'`, `0x70` for `VK_F1`).
    pub vk: u32,
    pub modifiers: Modifiers,
    /// Human-readable display label (e.g., `"Ctrl+Shift+A"`).
    pub display: String,
}

impl KeyCombo {
    pub fn default_capture() -> Self {
        Self {
            vk: 0x41, // 'A'
            modifiers: Modifiers::CTRL.union(Modifiers::SHIFT),
            display: "Ctrl+Shift+A".to_string(),
        }
    }

    pub fn default_scroll() -> Self {
        Self {
            vk: 0x4C, // 'L'
            modifiers: Modifiers::CTRL.union(Modifiers::SHIFT),
            display: "Ctrl+Shift+L".to_string(),
        }
    }

    /// Validates and constructs a `KeyCombo` from a Win32 VK code and modifiers.
    /// Requires at least one of Ctrl/Alt/Win, except for `F1`–`F12` (`0x70..=0x7B`).
    pub fn from_vk_and_modifiers(vk: u32, modifiers: Modifiers) -> Option<Self> {
        let _ = (vk, modifiers);
        todo!("Stage 2 minishot-core: implement KeyCombo::from_vk_and_modifiers")
    }

    /// Formats a Win32 Virtual-Key code into a display label (letters, digits, F1–F12, arrows, etc.).
    pub fn vk_name(vk: u32) -> Option<String> {
        let _ = vk;
        todo!("Stage 2 minishot-core: implement KeyCombo::vk_name")
    }
}

/// Configured behavior when pressing Enter, double-clicking selection, or clicking Done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoneAction {
    #[default]
    Copy,
    Save,
    Both,
}

impl DoneAction {
    pub const ALL: [Self; 3] = [Self::Copy, Self::Save, Self::Both];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Copy => "复制到剪贴板",
            Self::Save => "保存到文件",
            Self::Both => "复制并保存",
        }
    }
}

/// Explicit export trigger action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportAction {
    /// Follows `Settings::after_capture`.
    Done,
    Copy,
    Save,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpg,
}

impl ImageFormat {
    pub const ALL: [Self; 2] = [Self::Png, Self::Jpg];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpg => "JPG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollMode {
    #[default]
    Manual,
    Auto,
}

impl ScrollMode {
    pub const ALL: [Self; 2] = [Self::Manual, Self::Auto];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Manual => "手动滚动",
            Self::Auto => "自动滚动",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub capture_hotkey: KeyCombo,
    pub scroll_hotkey: KeyCombo,
    pub after_capture: DoneAction,
    pub save_directory: PathBuf,
    pub image_format: ImageFormat,
    pub scroll_mode: ScrollMode,
    pub launch_at_login: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            capture_hotkey: KeyCombo::default_capture(),
            scroll_hotkey: KeyCombo::default_scroll(),
            after_capture: DoneAction::Copy,
            save_directory: Self::default_save_directory(),
            image_format: ImageFormat::Png,
            scroll_mode: ScrollMode::Manual,
            launch_at_login: false,
        }
    }
}

impl Settings {
    /// Returns `%APPDATA%\MiniShot\settings.json` (with cross-platform fallback for tests).
    pub fn default_config_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("MiniShot").join("settings.json");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("MiniShot")
                .join("settings.json");
        }
        PathBuf::from("settings.json")
    }

    /// Returns `%USERPROFILE%\Desktop` (with `$HOME/Desktop` fallback for tests).
    pub fn default_save_directory() -> PathBuf {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Desktop");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Desktop");
        }
        PathBuf::from(".")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::default_config_path())
    }

    pub fn save(&self) -> Result<(), SettingsError> {
        self.save_to(&Self::default_config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let _ = path;
        todo!("Stage 2 minishot-core: implement Settings::load_from")
    }

    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let _ = path;
        todo!("Stage 2 minishot-core: implement Settings::save_to")
    }

    pub const fn should_copy(&self, action: ExportAction) -> bool {
        matches!(action, ExportAction::Copy)
            || (matches!(action, ExportAction::Done)
                && !matches!(self.after_capture, DoneAction::Save))
    }

    pub const fn should_save(&self, action: ExportAction) -> bool {
        matches!(action, ExportAction::Save)
            || (matches!(action, ExportAction::Done)
                && !matches!(self.after_capture, DoneAction::Copy))
    }
}
