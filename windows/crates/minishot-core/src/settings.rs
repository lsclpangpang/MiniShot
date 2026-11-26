//! Persistent user settings and Windows virtual-key hotkey representation.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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
        let modifiers = Modifiers::from_bits_truncate(modifiers.bits());
        let key_name = Self::vk_name(vk)?;
        let is_function_key = (0x70..=0x7B).contains(&vk);
        let has_primary_modifier = modifiers.contains(Modifiers::CTRL)
            || modifiers.contains(Modifiers::ALT)
            || modifiers.contains(Modifiers::WIN);
        if !is_function_key && !has_primary_modifier {
            return None;
        }

        let mut parts: Vec<&str> = Vec::with_capacity(5);
        if modifiers.contains(Modifiers::CTRL) {
            parts.push("Ctrl");
        }
        if modifiers.contains(Modifiers::ALT) {
            parts.push("Alt");
        }
        if modifiers.contains(Modifiers::SHIFT) {
            parts.push("Shift");
        }
        if modifiers.contains(Modifiers::WIN) {
            parts.push("Win");
        }
        parts.push(&key_name);

        Some(Self {
            vk,
            modifiers,
            display: parts.join("+"),
        })
    }

    /// Formats a Win32 Virtual-Key code into a display label (letters, digits, F1–F12, arrows, etc.).
    pub fn vk_name(vk: u32) -> Option<String> {
        match vk {
            0x30..=0x39 => Some(((vk as u8) as char).to_string()),
            0x41..=0x5A => Some(((vk as u8) as char).to_string()),
            0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
            0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
            0x6A => Some("Num*".to_string()),
            0x6B => Some("Num+".to_string()),
            0x6D => Some("Num-".to_string()),
            0x6E => Some("Num.".to_string()),
            0x6F => Some("Num/".to_string()),
            0x08 => Some("Backspace".to_string()),
            0x09 => Some("Tab".to_string()),
            0x0D => Some("Enter".to_string()),
            0x13 => Some("Pause".to_string()),
            0x1B => Some("Esc".to_string()),
            0x20 => Some("Space".to_string()),
            0x21 => Some("PageUp".to_string()),
            0x22 => Some("PageDown".to_string()),
            0x23 => Some("End".to_string()),
            0x24 => Some("Home".to_string()),
            0x25 => Some("Left".to_string()),
            0x26 => Some("Up".to_string()),
            0x27 => Some("Right".to_string()),
            0x28 => Some("Down".to_string()),
            0x2C => Some("PrintScreen".to_string()),
            0x2D => Some("Insert".to_string()),
            0x2E => Some("Delete".to_string()),
            0xBA => Some(";".to_string()),
            0xBB => Some("=".to_string()),
            0xBC => Some(",".to_string()),
            0xBD => Some("-".to_string()),
            0xBE => Some(".".to_string()),
            0xBF => Some("/".to_string()),
            0xC0 => Some("`".to_string()),
            0xDB => Some("[".to_string()),
            0xDC => Some("\\".to_string()),
            0xDD => Some("]".to_string()),
            0xDE => Some("'".to_string()),
            _ => None,
        }
    }

    /// Parses a Win32 key display name (inverse of `vk_name`).
    pub fn vk_from_name(name: &str) -> Option<u32> {
        let trimmed = name.trim();
        if trimmed.len() == 1 {
            let b = trimmed.as_bytes()[0].to_ascii_uppercase();
            return match b {
                b'0'..=b'9' | b'A'..=b'Z' => Some(u32::from(b)),
                b';' => Some(0xBA),
                b'=' => Some(0xBB),
                b',' => Some(0xBC),
                b'-' => Some(0xBD),
                b'.' => Some(0xBE),
                b'/' => Some(0xBF),
                b'`' => Some(0xC0),
                b'[' => Some(0xDB),
                b'\\' => Some(0xDC),
                b']' => Some(0xDD),
                b'\'' => Some(0xDE),
                _ => None,
            };
        }
        let upper = trimmed.to_ascii_uppercase();
        if let Some(rest) = upper.strip_prefix('F') {
            if let Ok(n) = rest.parse::<u32>() {
                if (1..=24).contains(&n) {
                    return Some(0x70 + n - 1);
                }
            }
        }
        if let Some(rest) = upper.strip_prefix("NUM") {
            if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
                return Some(0x60 + u32::from(rest.as_bytes()[0] - b'0'));
            }
            return match rest {
                "*" => Some(0x6A),
                "+" => Some(0x6B),
                "-" => Some(0x6D),
                "." => Some(0x6E),
                "/" => Some(0x6F),
                _ => None,
            };
        }
        match upper.as_str() {
            "BACKSPACE" => Some(0x08),
            "TAB" => Some(0x09),
            "ENTER" | "RETURN" => Some(0x0D),
            "PAUSE" => Some(0x13),
            "ESC" | "ESCAPE" => Some(0x1B),
            "SPACE" => Some(0x20),
            "PAGEUP" | "PGUP" => Some(0x21),
            "PAGEDOWN" | "PGDN" => Some(0x22),
            "END" => Some(0x23),
            "HOME" => Some(0x24),
            "LEFT" => Some(0x25),
            "UP" => Some(0x26),
            "RIGHT" => Some(0x27),
            "DOWN" => Some(0x28),
            "PRINTSCREEN" | "PRTSC" => Some(0x2C),
            "INSERT" | "INS" => Some(0x2D),
            "DELETE" | "DEL" => Some(0x2E),
            _ => None,
        }
    }

    /// Parses a display string such as `"Ctrl+Shift+A"` or `"F9"` into a validated `KeyCombo`.
    pub fn parse_display(display: &str) -> Option<Self> {
        let mut modifiers = Modifiers::NONE;
        let mut key_token: Option<&str> = None;

        // Handle trailing "Num+" safely by splitting tokens while preserving empty tail if "Num+".
        let tokens: Vec<&str> = if let Some(prefix) = display.strip_suffix("Num+") {
            let mut parts: Vec<&str> = prefix
                .trim_end_matches('+')
                .split('+')
                .filter(|s| !s.trim().is_empty())
                .collect();
            parts.push("Num+");
            parts
        } else {
            display.split('+').collect()
        };

        for raw in tokens {
            let tok = raw.trim();
            if tok.is_empty() {
                return None;
            }
            match tok.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" => modifiers.insert(Modifiers::CTRL),
                "ALT" => modifiers.insert(Modifiers::ALT),
                "SHIFT" => modifiers.insert(Modifiers::SHIFT),
                "WIN" | "SUPER" | "META" => modifiers.insert(Modifiers::WIN),
                _ => {
                    if key_token.is_some() {
                        return None;
                    }
                    key_token = Some(tok);
                }
            }
        }

        let vk = Self::vk_from_name(key_token?)?;
        Self::from_vk_and_modifiers(vk, modifiers)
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
            return PathBuf::from(appdata)
                .join("MiniShot")
                .join("settings.json");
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
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut parsed) = serde_json::from_str::<Self>(&contents) else {
            return Self::default();
        };
        if parsed.save_directory.as_os_str().is_empty() {
            parsed.save_directory = Self::default_save_directory();
        }
        if parsed.capture_hotkey.display.is_empty() {
            parsed.capture_hotkey = KeyCombo::from_vk_and_modifiers(
                parsed.capture_hotkey.vk,
                parsed.capture_hotkey.modifiers,
            )
            .unwrap_or_else(KeyCombo::default_capture);
        }
        if parsed.scroll_hotkey.display.is_empty() {
            parsed.scroll_hotkey = KeyCombo::from_vk_and_modifiers(
                parsed.scroll_hotkey.vk,
                parsed.scroll_hotkey.modifiers,
            )
            .unwrap_or_else(KeyCombo::default_scroll);
        }
        parsed
    }

    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let json = serde_json::to_string_pretty(self)?;

        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json");
        let tmp_name = format!(".{file_name}.{pid}.{seq}.tmp");
        let tmp_path = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
            _ => PathBuf::from(tmp_name),
        };

        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "minishot_core_settings_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn key_combo_validation_formatting_and_parsing() {
        let cap =
            KeyCombo::from_vk_and_modifiers(0x41, Modifiers::CTRL.union(Modifiers::SHIFT)).unwrap();
        assert_eq!(cap, KeyCombo::default_capture());
        assert_eq!(cap.display, "Ctrl+Shift+A");

        let all_mods = Modifiers::WIN
            .union(Modifiers::SHIFT)
            .union(Modifiers::ALT)
            .union(Modifiers::CTRL);
        let combo = KeyCombo::from_vk_and_modifiers(0x53, all_mods).unwrap();
        assert_eq!(combo.display, "Ctrl+Alt+Shift+Win+S");

        // F1-F12 allowed with no modifiers.
        for vk in 0x70..=0x7B {
            let f = KeyCombo::from_vk_and_modifiers(vk, Modifiers::NONE).unwrap();
            assert_eq!(f.display, format!("F{}", vk - 0x70 + 1));
        }

        // Bare letter or Shift-only + letter rejected.
        assert_eq!(KeyCombo::from_vk_and_modifiers(0x41, Modifiers::NONE), None);
        assert_eq!(
            KeyCombo::from_vk_and_modifiers(0x41, Modifiers::SHIFT),
            None
        );

        // Pure modifier VK codes rejected.
        assert_eq!(KeyCombo::vk_name(0x10), None);
        assert_eq!(KeyCombo::vk_name(0x11), None);
        assert_eq!(KeyCombo::vk_name(0x12), None);
        assert_eq!(KeyCombo::vk_name(0x5B), None);

        // Special & OEM keys.
        assert_eq!(KeyCombo::vk_name(0x25).as_deref(), Some("Left"));
        assert_eq!(KeyCombo::vk_name(0x2C).as_deref(), Some("PrintScreen"));
        assert_eq!(KeyCombo::vk_name(0xBC).as_deref(), Some(","));

        // Parse display round-trip.
        assert_eq!(
            KeyCombo::parse_display("Ctrl+Shift+A"),
            Some(KeyCombo::default_capture())
        );
        assert_eq!(
            KeyCombo::parse_display("F12"),
            KeyCombo::from_vk_and_modifiers(0x7B, Modifiers::NONE)
        );
        assert_eq!(
            KeyCombo::parse_display("Alt+Num+"),
            KeyCombo::from_vk_and_modifiers(0x6B, Modifiers::ALT)
        );
        assert_eq!(KeyCombo::parse_display("Shift+A"), None);
    }

    #[test]
    fn settings_atomic_save_load_round_trip_and_fallbacks() {
        let dir = unique_temp_dir("roundtrip");
        let path = dir.join("nested").join("settings.json");

        // Missing file -> defaults.
        assert_eq!(Settings::load_from(&path), Settings::default());

        let custom = Settings {
            capture_hotkey: KeyCombo::from_vk_and_modifiers(0x70, Modifiers::NONE).unwrap(),
            scroll_hotkey: KeyCombo::from_vk_and_modifiers(0x4C, Modifiers::ALT).unwrap(),
            after_capture: DoneAction::Both,
            save_directory: PathBuf::from("/tmp/minishot-shots"),
            image_format: ImageFormat::Jpg,
            scroll_mode: ScrollMode::Auto,
            launch_at_login: true,
        };
        custom.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), custom);

        // Atomic overwrite leaves no temporary files behind.
        let mut updated = custom.clone();
        updated.image_format = ImageFormat::Png;
        updated.launch_at_login = false;
        updated.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), updated);
        let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);

        // Corrupt JSON -> graceful default fallback.
        std::fs::write(&path, "{not valid json!!!").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());

        // Partial JSON -> missing fields filled from defaults.
        std::fs::write(&path, r#"{"image_format": "jpg", "launch_at_login": true}"#).unwrap();
        let partial = Settings::load_from(&path);
        assert_eq!(partial.image_format, ImageFormat::Jpg);
        assert!(partial.launch_at_login);
        assert_eq!(partial.capture_hotkey, KeyCombo::default_capture());
        assert_eq!(partial.scroll_mode, ScrollMode::Manual);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_action_flags() {
        let mut s = Settings {
            after_capture: DoneAction::Copy,
            ..Settings::default()
        };
        assert!(s.should_copy(ExportAction::Done));
        assert!(!s.should_save(ExportAction::Done));
        assert!(s.should_save(ExportAction::Save));

        s.after_capture = DoneAction::Save;
        assert!(!s.should_copy(ExportAction::Done));
        assert!(s.should_save(ExportAction::Done));
        assert!(s.should_copy(ExportAction::Copy));

        s.after_capture = DoneAction::Both;
        assert!(s.should_copy(ExportAction::Done));
        assert!(s.should_save(ExportAction::Done));
    }
}
