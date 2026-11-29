use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Mp3,
    Mp4,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Mp3 => "MP3 (Audio)",
            Format::Mp4 => "MP4 (Video)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Format::Mp3 => "MP3",
            Format::Mp4 => "MP4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mp3Quality {
    K320,
    K192,
    K128,
}

impl Mp3Quality {
    pub const ALL: [Mp3Quality; 3] = [Mp3Quality::K320, Mp3Quality::K192, Mp3Quality::K128];

    pub fn label(self) -> &'static str {
        match self {
            Mp3Quality::K320 => "320 kbps (Máxima)",
            Mp3Quality::K192 => "192 kbps (Estándar)",
            Mp3Quality::K128 => "128 kbps (Ligera)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Mp3Quality::K320 => "320 kbps",
            Mp3Quality::K192 => "192 kbps",
            Mp3Quality::K128 => "128 kbps",
        }
    }

    pub fn ytdlp_arg(self) -> &'static str {
        match self {
            Mp3Quality::K320 => "320K",
            Mp3Quality::K192 => "192K",
            Mp3Quality::K128 => "128K",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mp4Quality {
    Best,
    P1080,
    P720,
    P480,
}

impl Mp4Quality {
    pub const ALL: [Mp4Quality; 4] = [
        Mp4Quality::Best,
        Mp4Quality::P1080,
        Mp4Quality::P720,
        Mp4Quality::P480,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mp4Quality::Best => "Máxima disponible",
            Mp4Quality::P1080 => "1080p Full HD",
            Mp4Quality::P720 => "720p HD",
            Mp4Quality::P480 => "480p SD",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Mp4Quality::Best => "Máxima",
            Mp4Quality::P1080 => "1080p",
            Mp4Quality::P720 => "720p",
            Mp4Quality::P480 => "480p",
        }
    }

    pub fn format_selector(self) -> &'static str {
        match self {
            Mp4Quality::Best => "bestvideo[ext=mp4]+bestaudio[ext=m4a]/bestvideo+bestaudio/best",
            Mp4Quality::P1080 => {
                "bestvideo[height<=1080][ext=mp4]+bestaudio[ext=m4a]/bestvideo[height<=1080]+bestaudio/best[height<=1080]"
            }
            Mp4Quality::P720 => {
                "bestvideo[height<=720][ext=mp4]+bestaudio[ext=m4a]/bestvideo[height<=720]+bestaudio/best[height<=720]"
            }
            Mp4Quality::P480 => {
                "bestvideo[height<=480][ext=mp4]+bestaudio[ext=m4a]/bestvideo[height<=480]+bestaudio/best[height<=480]"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    YouTube,
    YouTubeMusic,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::YouTube => "YouTube",
            SourceKind::YouTubeMusic => "YT Music",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadOptions {
    pub format: Format,
    pub mp3_quality: Mp3Quality,
    pub mp4_quality: Mp4Quality,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub output_dir: PathBuf,
    pub playlist_subfolder: bool,
}

impl DownloadOptions {
    pub fn quality_short_label(&self) -> &'static str {
        match self.format {
            Format::Mp3 => self.mp3_quality.short_label(),
            Format::Mp4 => self.mp4_quality.short_label(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MediaEntry {
    pub url: String,
    pub title: String,
    pub artist: Option<String>,
    pub duration_secs: Option<u64>,
    pub selected: bool,
    pub unavailable: bool,
}

#[derive(Debug, Clone)]
pub struct InspectedTarget {
    pub source: SourceKind,
    pub is_playlist: bool,
    pub title: String,
    pub uploader: Option<String>,
    pub entries: Vec<MediaEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadStatus {
    Queued,
    Starting,
    Downloading {
        percent: f32,
        speed: String,
        eta: String,
    },
    PostProcessing(String),
    Completed {
        file_path: Option<PathBuf>,
    },
    Failed(String),
    Cancelled,
}

impl DownloadStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            DownloadStatus::Queued
                | DownloadStatus::Starting
                | DownloadStatus::Downloading { .. }
                | DownloadStatus::PostProcessing(_)
        )
    }

    pub fn is_terminal(&self) -> bool {
        !self.is_active()
    }
}

#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub artist: Option<String>,
    pub source: SourceKind,
    pub options: DownloadOptions,
    pub playlist_name: Option<String>,
    pub status: DownloadStatus,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub artist: Option<String>,
    pub source: SourceKind,
    pub format: Format,
    pub quality_label: String,
    pub file_path: Option<PathBuf>,
    pub output_dir: PathBuf,
    pub completed_at: String,
    pub success: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub output_dir: PathBuf,
    pub format: Format,
    pub mp3_quality: Mp3Quality,
    pub mp4_quality: Mp4Quality,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub playlist_subfolder: bool,
    pub include_playlist: bool,
    pub max_concurrent: usize,
}

impl AppSettings {
    pub fn default_with_dir(output_dir: PathBuf) -> Self {
        Self {
            output_dir,
            format: Format::Mp3,
            mp3_quality: Mp3Quality::K320,
            mp4_quality: Mp4Quality::P1080,
            embed_metadata: true,
            embed_thumbnail: true,
            playlist_subfolder: true,
            include_playlist: true,
            max_concurrent: 3,
        }
    }

    pub fn to_download_options(&self) -> DownloadOptions {
        DownloadOptions {
            format: self.format,
            mp3_quality: self.mp3_quality,
            mp4_quality: self.mp4_quality,
            embed_metadata: self.embed_metadata,
            embed_thumbnail: self.embed_thumbnail,
            output_dir: self.output_dir.clone(),
            playlist_subfolder: self.playlist_subfolder,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ToolStatus {
    pub ytdlp_version: Option<String>,
    pub ffmpeg_version: Option<String>,
}

impl ToolStatus {
    pub fn is_ready(&self) -> bool {
        self.ytdlp_version.is_some() && self.ffmpeg_version.is_some()
    }
}

pub fn format_duration(secs: Option<u64>) -> String {
    let Some(total) = secs else {
        return "--:--".to_string();
    };
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}
