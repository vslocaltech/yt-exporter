use crate::models::{AppSettings, HistoryEntry};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_HISTORY_ENTRIES: usize = 500;

pub fn app_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let p = PathBuf::from(appdata).join("yt-exporter");
        if fs::create_dir_all(&p).is_ok() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let p = PathBuf::from(home).join(".yt-exporter");
        if fs::create_dir_all(&p).is_ok() {
            return p;
        }
    }
    PathBuf::from(".")
}

pub fn default_output_dir() -> PathBuf {
    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        return PathBuf::from(home).join("Downloads").join("YT-Exporter");
    }
    PathBuf::from("downloads")
}

pub fn load_settings() -> AppSettings {
    let path = app_data_dir().join("settings.json");
    load_settings_from(&path).unwrap_or_else(|| AppSettings::default_with_dir(default_output_dir()))
}

pub fn save_settings(settings: &AppSettings) {
    let path = app_data_dir().join("settings.json");
    let _ = save_settings_to(&path, settings);
}

pub fn load_history() -> Vec<HistoryEntry> {
    let path = app_data_dir().join("history.json");
    load_history_from(&path)
}

pub fn save_history(entries: &[HistoryEntry]) {
    let path = app_data_dir().join("history.json");
    let _ = save_history_to(&path, entries);
}

pub fn load_settings_from(path: &Path) -> Option<AppSettings> {
    let raw = fs::read_to_string(path).ok()?;
    let mut settings: AppSettings = serde_json::from_str(&raw).ok()?;
    settings.max_concurrent = settings.max_concurrent.clamp(1, 5);
    Some(settings)
}

pub fn save_settings_to(path: &Path, settings: &AppSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings)?;
    fs::write(path, json)
}

pub fn load_history_from(path: &Path) -> Vec<HistoryEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_history_to(path: &Path, entries: &[HistoryEntry]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let capped = if entries.len() > MAX_HISTORY_ENTRIES {
        &entries[..MAX_HISTORY_ENTRIES]
    } else {
        entries
    };
    let json = serde_json::to_string_pretty(capped)?;
    fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Format, SourceKind};

    #[test]
    fn settings_and_history_roundtrip() {
        let dir = std::env::temp_dir().join(format!("yt_exporter_test_{}", std::process::id()));
        let settings_path = dir.join("settings.json");
        let history_path = dir.join("history.json");

        let mut s = AppSettings::default_with_dir(dir.join("out"));
        s.max_concurrent = 99; // should clamp to 5 on load
        save_settings_to(&settings_path, &s).unwrap();
        let loaded = load_settings_from(&settings_path).unwrap();
        assert_eq!(loaded.max_concurrent, 5);
        assert_eq!(loaded.format, Format::Mp3);

        let entry = HistoryEntry {
            id: 7,
            url: "https://youtu.be/abc".to_string(),
            title: "Demo".to_string(),
            artist: None,
            source: SourceKind::YouTube,
            format: Format::Mp4,
            quality_label: "1080p".to_string(),
            file_path: None,
            output_dir: dir.join("out"),
            completed_at: "2026-11-28 04:30".to_string(),
            success: true,
            error: None,
        };
        save_history_to(&history_path, &[entry]).unwrap();
        let hist = load_history_from(&history_path);
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].id, 7);

        let _ = fs::remove_dir_all(&dir);
    }
}

