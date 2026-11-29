use crate::models::{
    DownloadTask, Format, InspectedTarget, MediaEntry, SourceKind, ToolStatus,
};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const PREFIX_PROG: &str = "YTEXP_PROG|";
pub const PREFIX_FILE: &str = "YTEXP_FILE|";
pub const PREFIX_TITLE: &str = "YTEXP_TITLE|";

#[derive(Debug, Clone, PartialEq)]
pub enum YtDlpEvent {
    Title(String),
    Progress {
        percent: f32,
        speed: String,
        eta: String,
    },
    PostProcessing(String),
    FinalFile(PathBuf),
}

pub fn command_hidden(program: &str) -> Command {
    let resolved = resolve_local_tool(program);
    let mut cmd = Command::new(resolved);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Prefer a binary placed next to yt-exporter.exe (e.g. downloaded by the setup wizard)
/// before falling back to PATH.
fn resolve_local_tool(program: &str) -> PathBuf {
    #[cfg(windows)]
    {
        if !program.contains(['\\', '/'])
            && let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let candidate = if program.to_ascii_lowercase().ends_with(".exe") {
                dir.join(program)
            } else {
                dir.join(format!("{program}.exe"))
            };
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(program)
}

fn has_node_runtime() -> bool {
    static HAS_NODE: OnceLock<bool> = OnceLock::new();
    *HAS_NODE.get_or_init(|| {
        command_hidden("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Validates and normalizes YouTube / YouTube Music URLs.
/// Returns `(normalized_url, source_kind, looks_like_playlist)`.
pub fn normalize_and_validate_url(raw: &str) -> Result<(String, SourceKind, bool), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Pega una URL de YouTube o YouTube Music.".to_string());
    }
    if trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("La URL contiene caracteres inválidos.".to_string());
    }

    let normalized = if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_string()
    } else if trimmed.contains("://") {
        return Err("Solo se permiten URLs http:// o https://.".to_string());
    } else {
        format!("https://{trimmed}")
    };

    let after_scheme = normalized
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    let host_port = after_scheme.split('/').next().unwrap_or("");
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    let source = match host.as_str() {
        "music.youtube.com" => SourceKind::YouTubeMusic,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "youtu.be" => SourceKind::YouTube,
        _ => {
            return Err(
                "Dominio no soportado. Usa enlaces de youtube.com, youtu.be o music.youtube.com."
                    .to_string(),
            );
        }
    };

    let path_and_query = after_scheme
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or("");
    if path_and_query.is_empty() {
        return Err("Falta el video o playlist en la URL.".to_string());
    }

    let lower = path_and_query.to_ascii_lowercase();
    let has_playlist = lower.contains("list=")
        || lower.starts_with("playlist")
        || lower.starts_with("browse/");

    Ok((normalized, source, has_playlist))
}

pub fn check_tools() -> ToolStatus {
    let ytdlp_version = command_hidden("yt-dlp")
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let ffmpeg_version = command_hidden("ffmpeg")
        .arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(str::to_string))
        .map(|line| {
            // "ffmpeg version 8.1.1-full_build..." -> "8.1.1-full_build..."
            line.split_whitespace()
                .nth(2)
                .unwrap_or(line.trim())
                .to_string()
        })
        .filter(|s| !s.is_empty());

    ToolStatus {
        ytdlp_version,
        ffmpeg_version,
    }
}

pub fn inspect_url(url: &str, include_playlist: bool) -> Result<InspectedTarget, String> {
    let (normalized, source, _) = normalize_and_validate_url(url)?;

    let mut cmd = command_hidden("yt-dlp");
    cmd.args([
        "--flat-playlist",
        "--dump-single-json",
        "--no-warnings",
        "--no-update",
        "--ignore-errors",
        "--encoding",
        "utf-8",
    ]);
    if has_node_runtime() {
        cmd.args(["--js-runtimes", "node"]);
    }
    if include_playlist {
        cmd.arg("--yes-playlist");
    } else {
        cmd.arg("--no-playlist");
    }
    cmd.arg("--").arg(&normalized);

    let output = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("No se pudo ejecutar yt-dlp: {e}"))?;

    if !output.status.success() && output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Error al analizar la URL.")
            .to_string();
        return Err(msg);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_inspect_json(&stdout, &normalized, source)
}

pub fn parse_inspect_json(
    json_str: &str,
    original_url: &str,
    source: SourceKind,
) -> Result<InspectedTarget, String> {
    let val: Value = serde_json::from_str(json_str)
        .map_err(|e| format!("No se pudo leer la respuesta de yt-dlp: {e}"))?;

    if let Some(raw_entries) = val.get("entries").and_then(Value::as_array) {
        let playlist_title = val
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Playlist")
            .to_string();
        let uploader = val
            .get("uploader")
            .or_else(|| val.get("channel"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let mut entries = Vec::with_capacity(raw_entries.len());
        for item in raw_entries {
            if item.is_null() {
                continue;
            }
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Sin título")
                .to_string();

            let unavailable = title == "[Deleted video]"
                || title == "[Private video]"
                || title == "[Unavailable video]"
                || id.is_empty();

            let entry_url = item
                .get("webpage_url")
                .or_else(|| item.get("url"))
                .and_then(Value::as_str)
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                .map(str::to_string)
                .unwrap_or_else(|| match source {
                    SourceKind::YouTubeMusic => {
                        format!("https://music.youtube.com/watch?v={id}")
                    }
                    SourceKind::YouTube => format!("https://www.youtube.com/watch?v={id}"),
                });

            let artist = item
                .get("artist")
                .or_else(|| item.get("uploader"))
                .or_else(|| item.get("channel"))
                .and_then(Value::as_str)
                .map(str::to_string);

            let duration_secs = item
                .get("duration")
                .and_then(|d| d.as_u64().or_else(|| d.as_f64().map(|f| f as u64)));

            entries.push(MediaEntry {
                url: entry_url,
                title,
                artist,
                duration_secs,
                selected: !unavailable,
                unavailable,
            });
        }

        if entries.is_empty() {
            return Err("La playlist no contiene elementos descargables.".to_string());
        }

        return Ok(InspectedTarget {
            source,
            is_playlist: true,
            title: playlist_title,
            uploader,
            entries,
        });
    }

    let title = val
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Sin título")
        .to_string();
    let artist = val
        .get("artist")
        .or_else(|| val.get("uploader"))
        .or_else(|| val.get("channel"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let duration_secs = val
        .get("duration")
        .and_then(|d| d.as_u64().or_else(|| d.as_f64().map(|f| f as u64)));

    let entry = MediaEntry {
        url: original_url.to_string(),
        title: title.clone(),
        artist: artist.clone(),
        duration_secs,
        selected: true,
        unavailable: false,
    };

    Ok(InspectedTarget {
        source,
        is_playlist: false,
        title,
        uploader: artist,
        entries: vec![entry],
    })
}

pub fn resolve_output_dir(task: &DownloadTask) -> PathBuf {
    if task.options.playlist_subfolder
        && let Some(playlist) = &task.playlist_name
    {
        let clean = sanitize_folder_name(playlist);
        if !clean.is_empty() {
            return task.options.output_dir.join(clean);
        }
    }
    task.options.output_dir.clone()
}

pub fn build_download_args(task: &DownloadTask, output_dir: &Path) -> Vec<String> {
    let mut args = vec![
        "--no-playlist".to_string(),
        "--no-simulate".to_string(),
        "--no-quiet".to_string(),
        "--no-update".to_string(),
        "--newline".to_string(),
        "--progress".to_string(),
        "--windows-filenames".to_string(),
        "--force-overwrites".to_string(),
        "--no-mtime".to_string(),
        "--encoding".to_string(),
        "utf-8".to_string(),
        "--progress-template".to_string(),
        format!(
            "download:{PREFIX_PROG}%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s"
        ),
        "--print".to_string(),
        format!("before_dl:{PREFIX_TITLE}%(title)s"),
        "--print".to_string(),
        format!("after_move:{PREFIX_FILE}%(filepath)s"),
    ];
    if has_node_runtime() {
        args.push("--js-runtimes".to_string());
        args.push("node".to_string());
    }

    let template = output_dir.join("%(title).120B.%(ext)s");
    args.push("-o".to_string());
    args.push(template.to_string_lossy().into_owned());

    match task.options.format {
        Format::Mp3 => {
            args.push("-x".to_string());
            args.push("--audio-format".to_string());
            args.push("mp3".to_string());
            args.push("--audio-quality".to_string());
            args.push(task.options.mp3_quality.ytdlp_arg().to_string());
            if task.options.embed_metadata {
                args.push("--embed-metadata".to_string());
            }
            if task.options.embed_thumbnail {
                args.push("--embed-thumbnail".to_string());
                args.push("--convert-thumbnails".to_string());
                args.push("jpg".to_string());
            }
        }
        Format::Mp4 => {
            args.push("-f".to_string());
            args.push(task.options.mp4_quality.format_selector().to_string());
            args.push("--merge-output-format".to_string());
            args.push("mp4".to_string());
            args.push("--remux-video".to_string());
            args.push("mp4".to_string());
            if task.options.embed_metadata {
                args.push("--embed-metadata".to_string());
            }
        }
    }

    args.push("--".to_string());
    args.push(task.url.clone());
    args
}

pub fn parse_ytdlp_line(line: &str) -> Option<YtDlpEvent> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix(PREFIX_PROG) {
        let mut parts = rest.split('|');
        let pct_raw = parts.next()?.trim().trim_end_matches('%').trim();
        let percent = pct_raw.parse::<f32>().ok()?.clamp(0.0, 100.0);
        let speed = clean_metric(parts.next().unwrap_or(""));
        let eta = clean_metric(parts.next().unwrap_or(""));
        return Some(YtDlpEvent::Progress {
            percent,
            speed,
            eta,
        });
    }

    if let Some(title) = trimmed.strip_prefix(PREFIX_TITLE) {
        let title = title.trim();
        if !title.is_empty() && title != "NA" {
            return Some(YtDlpEvent::Title(title.to_string()));
        }
    }

    if let Some(path) = trimmed.strip_prefix(PREFIX_FILE) {
        let path = path.trim();
        if !path.is_empty() && path != "NA" {
            return Some(YtDlpEvent::FinalFile(PathBuf::from(path)));
        }
    }

    if trimmed.contains("[jsc:") {
        return Some(YtDlpEvent::PostProcessing(
            "Resolviendo desafío JS de YouTube...".to_string(),
        ));
    }
    if trimmed.starts_with("[download] Sleeping") {
        return Some(YtDlpEvent::PostProcessing(
            "Esperando pausa requerida por YouTube...".to_string(),
        ));
    }
    if trimmed.starts_with("[ExtractAudio]") {
        return Some(YtDlpEvent::PostProcessing(
            "Convirtiendo a MP3...".to_string(),
        ));
    }
    if trimmed.starts_with("[Merger]") || trimmed.starts_with("[VideoRemuxer]") {
        return Some(YtDlpEvent::PostProcessing(
            "Empaquetando MP4...".to_string(),
        ));
    }
    if trimmed.starts_with("[EmbedThumbnail]") || trimmed.starts_with("[ThumbnailsConvertor]") {
        return Some(YtDlpEvent::PostProcessing(
            "Incrustando carátula...".to_string(),
        ));
    }
    if trimmed.starts_with("[Metadata]") {
        return Some(YtDlpEvent::PostProcessing(
            "Escribiendo metadatos...".to_string(),
        ));
    }

    None
}

fn clean_metric(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("na") || t == "Unknown" {
        "--".to_string()
    } else {
        t.to_string()
    }
}

pub fn sanitize_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    trimmed.chars().take(80).collect()
}

pub fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = command_hidden("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub fn open_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        if path.is_file() {
            let _ = Command::new("explorer")
                .arg("/select,")
                .arg(path)
                .spawn();
        } else {
            let _ = Command::new("explorer").arg(path).spawn();
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{DownloadOptions, DownloadStatus, Mp3Quality, Mp4Quality};

    fn sample_task(format: Format) -> DownloadTask {
        DownloadTask {
            id: 1,
            url: "https://music.youtube.com/watch?v=dQw4w9WgXcQ".to_string(),
            title: "Test Track".to_string(),
            artist: Some("Artist".to_string()),
            source: SourceKind::YouTubeMusic,
            options: DownloadOptions {
                format,
                mp3_quality: Mp3Quality::K320,
                mp4_quality: Mp4Quality::P1080,
                embed_metadata: true,
                embed_thumbnail: true,
                output_dir: PathBuf::from("C:/Downloads/YT-Exporter"),
                playlist_subfolder: true,
            },
            playlist_name: Some("Mix: Best / 2026?".to_string()),
            status: DownloadStatus::Queued,
            created_at: "12:00:00".to_string(),
        }
    }

    #[test]
    fn validates_youtube_and_music_urls() {
        let (u1, s1, p1) =
            normalize_and_validate_url("music.youtube.com/playlist?list=PL123").unwrap();
        assert_eq!(u1, "https://music.youtube.com/playlist?list=PL123");
        assert_eq!(s1, SourceKind::YouTubeMusic);
        assert!(p1);

        let (u2, s2, p2) = normalize_and_validate_url("https://youtu.be/abc123").unwrap();
        assert_eq!(u2, "https://youtu.be/abc123");
        assert_eq!(s2, SourceKind::YouTube);
        assert!(!p2);

        assert!(normalize_and_validate_url("--exec calc").is_err());
        assert!(normalize_and_validate_url("https://example.com/watch?v=1").is_err());
        assert!(normalize_and_validate_url("file:///C:/Windows/win.ini").is_err());
    }

    #[test]
    fn builds_mp3_and_mp4_args_with_no_simulate() {
        let mp3_task = sample_task(Format::Mp3);
        let dir = resolve_output_dir(&mp3_task);
        assert!(dir.ends_with("Mix_ Best _ 2026_"));

        let mp3_args = build_download_args(&mp3_task, &dir);
        assert!(mp3_args.contains(&"--no-simulate".to_string()));
        assert!(mp3_args.contains(&"--audio-format".to_string()));
        assert!(mp3_args.contains(&"320K".to_string()));
        assert!(mp3_args.contains(&"--embed-metadata".to_string()));
        assert!(mp3_args.contains(&"--embed-thumbnail".to_string()));
        assert!(mp3_args.contains(&"jpg".to_string()));

        let mp4_task = sample_task(Format::Mp4);
        let mp4_args = build_download_args(&mp4_task, &dir);
        assert!(mp4_args.contains(&"--no-simulate".to_string()));
        assert!(mp4_args.contains(&"--merge-output-format".to_string()));
        assert!(mp4_args.contains(&"--remux-video".to_string()));
        assert!(!mp4_args.contains(&"--embed-thumbnail".to_string()));
    }

    #[test]
    fn parses_progress_postprocessing_and_final_file() {
        assert_eq!(
            parse_ytdlp_line("YTEXP_PROG| 42.5%| 3.2MiB/s|00:12"),
            Some(YtDlpEvent::Progress {
                percent: 42.5,
                speed: "3.2MiB/s".to_string(),
                eta: "00:12".to_string(),
            })
        );
        assert_eq!(
            parse_ytdlp_line("YTEXP_TITLE|Daft Punk - Instant Crush"),
            Some(YtDlpEvent::Title("Daft Punk - Instant Crush".to_string()))
        );
        assert_eq!(
            parse_ytdlp_line("YTEXP_FILE|C:\\Music\\track.mp3"),
            Some(YtDlpEvent::FinalFile(PathBuf::from("C:\\Music\\track.mp3")))
        );
        assert!(matches!(
            parse_ytdlp_line("[EmbedThumbnail] ffmpeg: Adding thumbnail"),
            Some(YtDlpEvent::PostProcessing(_))
        ));
    }

    #[test]
    fn parses_flat_playlist_json() {
        let json = r#"{
            "title": "Synthwave Mix",
            "uploader": "Channel",
            "entries": [
                {"id": "aaa111", "title": "Song One", "artist": "Band A", "duration": 210},
                {"id": "bbb222", "title": "[Deleted video]"}
            ]
        }"#;
        let parsed = parse_inspect_json(
            json,
            "https://music.youtube.com/playlist?list=PL99",
            SourceKind::YouTubeMusic,
        )
        .unwrap();
        assert!(parsed.is_playlist);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(
            parsed.entries[0].url,
            "https://music.youtube.com/watch?v=aaa111"
        );
        assert!(parsed.entries[0].selected);
        assert!(parsed.entries[1].unavailable);
        assert!(!parsed.entries[1].selected);
    }
}

