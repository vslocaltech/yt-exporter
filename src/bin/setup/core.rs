use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const APP_NAME: &str = "YT Exporter";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const EXE_NAME: &str = "yt-exporter.exe";
pub const UNINSTALL_NAME: &str = "uninstall.exe";
pub const UNINSTALL_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\YTExporter";
const YTDLP_DIRECT_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";

#[cfg(feature = "bundle-app")]
const EMBEDDED_APP: &[u8] = include_bytes!("../../../target/release/yt-exporter.exe");

#[derive(Debug, Clone)]
pub struct InstallConfig {
    pub install_dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub register_apps_features: bool,
    pub install_ytdlp: bool,
    pub install_ffmpeg: bool,
}

impl InstallConfig {
    pub fn default_config() -> Self {
        Self {
            install_dir: default_install_dir(),
            desktop_shortcut: true,
            start_menu_shortcut: true,
            register_apps_features: true,
            install_ytdlp: false,
            install_ffmpeg: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DepStatus {
    pub ytdlp: Option<String>,
    pub ffmpeg: Option<String>,
    pub node: Option<String>,
    pub winget: bool,
}

#[derive(Debug)]
pub enum InstallProgress {
    Step { fraction: f32, label: String },
    Log(String),
    Finished(Result<PathBuf, String>),
}

#[derive(Debug, Clone)]
pub struct UninstallConfig {
    pub install_dir: PathBuf,
    pub remove_user_data: bool,
}

#[derive(Debug)]
pub enum UninstallProgress {
    Step { fraction: f32, label: String },
    Log(String),
    Finished(Result<Option<PathBuf>, String>),
}

pub fn command_hidden(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub fn default_install_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("Programs").join(APP_NAME);
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        return PathBuf::from(home).join("AppData").join("Local").join("Programs").join(APP_NAME);
    }
    PathBuf::from(APP_NAME)
}

pub fn user_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("yt-exporter");
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        return PathBuf::from(home).join(".yt-exporter");
    }
    PathBuf::from("yt-exporter-data")
}

pub fn is_uninstall_mode(args: &[String], exe_path: Option<&Path>) -> bool {
    if args
        .iter()
        .skip(1)
        .any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/uninstall"))
    {
        return true;
    }
    exe_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case(UNINSTALL_NAME))
        .unwrap_or(false)
}

pub fn validate_install_dir(dir: &Path) -> Result<(), String> {
    let raw = dir.to_string_lossy();
    if raw.trim().is_empty() {
        return Err("Selecciona una carpeta de instalación válida.".to_string());
    }
    if dir.parent().is_none() {
        return Err("No instales directamente en la raíz del disco.".to_string());
    }
    Ok(())
}

pub fn detect_dependencies() -> DepStatus {
    let ytdlp = capture_first_line("yt-dlp", &["--version"]);
    let ffmpeg = capture_first_line("ffmpeg", &["-version"]).map(|line| {
        line.split_whitespace()
            .nth(2)
            .unwrap_or(line.trim())
            .to_string()
    });
    let node = capture_first_line("node", &["--version"]);
    let winget = capture_first_line("winget", &["--version"]).is_some();

    DepStatus {
        ytdlp,
        ffmpeg,
        node,
        winget,
    }
}

fn capture_first_line(program: &str, args: &[&str]) -> Option<String> {
    command_hidden(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
        .filter(|s| !s.is_empty())
}

pub fn detect_existing_install_dir() -> PathBuf {
    if let Ok(out) = command_hidden("reg")
        .args(["query", UNINSTALL_REG_KEY, "/v", "InstallLocation"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some((_, rest)) = line.split_once("REG_SZ") {
                let p = PathBuf::from(rest.trim());
                if !p.as_os_str().is_empty() {
                    return p;
                }
            }
        }
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
        && exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(UNINSTALL_NAME))
    {
        return parent.to_path_buf();
    }

    default_install_dir()
}

pub fn run_install(
    cfg: InstallConfig,
    winget_available: bool,
    tx: mpsc::Sender<InstallProgress>,
    on_update: impl Fn(),
) {
    let send = |ev: InstallProgress| {
        let _ = tx.send(ev);
        on_update();
    };

    if let Err(e) = validate_install_dir(&cfg.install_dir) {
        send(InstallProgress::Finished(Err(e)));
        return;
    }

    // 1. Stop running app if present so we can overwrite yt-exporter.exe cleanly.
    send(InstallProgress::Step {
        fraction: 0.1,
        label: "Preparando carpeta de instalación...".to_string(),
    });
    stop_running_app();
    if let Err(e) = fs::create_dir_all(&cfg.install_dir) {
        send(InstallProgress::Finished(Err(format!(
            "No se pudo crear la carpeta {}: {e}",
            cfg.install_dir.display()
        ))));
        return;
    }
    send(InstallProgress::Log(format!(
        "Carpeta destino lista: {}",
        cfg.install_dir.display()
    )));

    // 2. Write yt-exporter.exe
    send(InstallProgress::Step {
        fraction: 0.25,
        label: "Instalando YT Exporter...".to_string(),
    });
    let exe_path = cfg.install_dir.join(EXE_NAME);
    let app_bytes_len = match write_app_binary(&exe_path) {
        Ok(len) => len,
        Err(e) => {
            send(InstallProgress::Finished(Err(e)));
            return;
        }
    };
    send(InstallProgress::Log(format!(
        "Copiado {} ({:.1} MB)",
        EXE_NAME,
        app_bytes_len as f64 / (1024.0 * 1024.0)
    )));

    // 3. Copy self as uninstall.exe
    send(InstallProgress::Step {
        fraction: 0.4,
        label: "Instalando desinstalador...".to_string(),
    });
    let uninstall_path = cfg.install_dir.join(UNINSTALL_NAME);
    let mut total_bytes = app_bytes_len;
    if let Ok(self_exe) = std::env::current_exe() {
        if self_exe != uninstall_path {
            match fs::copy(&self_exe, &uninstall_path) {
                Ok(n) => {
                    total_bytes += n as usize;
                    send(InstallProgress::Log("Desinstalador instalado (uninstall.exe).".to_string()));
                }
                Err(e) => {
                    send(InstallProgress::Log(format!(
                        "Aviso: no se pudo copiar uninstall.exe: {e}"
                    )));
                }
            }
        }
    }

    // 4. Optional dependencies
    if cfg.install_ytdlp {
        send(InstallProgress::Step {
            fraction: 0.55,
            label: "Instalando yt-dlp...".to_string(),
        });
        install_ytdlp(&cfg.install_dir, winget_available, &send);
    }

    if cfg.install_ffmpeg {
        send(InstallProgress::Step {
            fraction: 0.72,
            label: "Instalando ffmpeg...".to_string(),
        });
        install_ffmpeg(winget_available, &send);
    }

    // 5. Shortcuts
    send(InstallProgress::Step {
        fraction: 0.85,
        label: "Creando accesos directos...".to_string(),
    });
    if cfg.desktop_shortcut {
        match resolve_special_folder("Desktop") {
            Some(desktop) => {
                let lnk = desktop.join(format!("{APP_NAME}.lnk"));
                match create_shortcut(
                    &lnk,
                    &exe_path,
                    &cfg.install_dir,
                    "Exporter MP3/MP4 para YouTube y YouTube Music",
                ) {
                    Ok(()) => send(InstallProgress::Log(format!(
                        "Acceso directo creado en Escritorio: {}",
                        lnk.display()
                    ))),
                    Err(e) => send(InstallProgress::Log(format!(
                        "Aviso: no se pudo crear acceso directo en Escritorio: {e}"
                    ))),
                }
            }
            None => send(InstallProgress::Log(
                "Aviso: no se pudo localizar la carpeta Escritorio.".to_string(),
            )),
        }
    }

    if cfg.start_menu_shortcut {
        match resolve_special_folder("Programs") {
            Some(programs) => {
                let folder = programs.join(APP_NAME);
                let _ = fs::create_dir_all(&folder);
                let lnk = folder.join(format!("{APP_NAME}.lnk"));
                match create_shortcut(
                    &lnk,
                    &exe_path,
                    &cfg.install_dir,
                    "Exporter MP3/MP4 para YouTube y YouTube Music",
                ) {
                    Ok(()) => send(InstallProgress::Log(format!(
                        "Acceso directo creado en Menú Inicio: {}",
                        lnk.display()
                    ))),
                    Err(e) => send(InstallProgress::Log(format!(
                        "Aviso: no se pudo crear acceso directo en Menú Inicio: {e}"
                    ))),
                }
            }
            None => send(InstallProgress::Log(
                "Aviso: no se pudo localizar el Menú Inicio.".to_string(),
            )),
        }
    }

    // 6. Add/Remove Programs registration
    if cfg.register_apps_features {
        send(InstallProgress::Step {
            fraction: 0.94,
            label: "Registrando en Aplicaciones instaladas de Windows...".to_string(),
        });
        let size_kb = bytes_to_kb(total_bytes);
        match register_uninstall_entry(&cfg.install_dir, &exe_path, &uninstall_path, size_kb) {
            Ok(()) => send(InstallProgress::Log(
                "Registrado en Agregar o quitar programas (HKCU).".to_string(),
            )),
            Err(e) => send(InstallProgress::Log(format!(
                "Aviso: no se pudo registrar en Windows: {e}"
            ))),
        }
    }

    send(InstallProgress::Step {
        fraction: 1.0,
        label: "Instalación completada.".to_string(),
    });
    send(InstallProgress::Finished(Ok(exe_path)));
}

pub fn run_uninstall(
    cfg: UninstallConfig,
    tx: mpsc::Sender<UninstallProgress>,
    on_update: impl Fn(),
) {
    let send = |ev: UninstallProgress| {
        let _ = tx.send(ev);
        on_update();
    };

    send(InstallProgress::Step {
        fraction: 0.15,
        label: "Cerrando YT Exporter...".to_string(),
    }.into_uninstall());
    stop_running_app();

    send(UninstallProgress::Step {
        fraction: 0.35,
        label: "Eliminando accesos directos...".to_string(),
    });
    if let Some(desktop) = resolve_special_folder("Desktop") {
        let lnk = desktop.join(format!("{APP_NAME}.lnk"));
        if lnk.exists() && fs::remove_file(&lnk).is_ok() {
            send(UninstallProgress::Log("Acceso directo del Escritorio eliminado.".to_string()));
        }
    }
    if let Some(programs) = resolve_special_folder("Programs") {
        let folder = programs.join(APP_NAME);
        let lnk = folder.join(format!("{APP_NAME}.lnk"));
        if lnk.exists() {
            let _ = fs::remove_file(&lnk);
        }
        let _ = fs::remove_dir(&folder);
        send(UninstallProgress::Log("Acceso directo del Menú Inicio eliminado.".to_string()));
    }

    send(UninstallProgress::Step {
        fraction: 0.55,
        label: "Quitando registro de Aplicaciones instaladas...".to_string(),
    });
    let _ = command_hidden("reg")
        .args(["delete", UNINSTALL_REG_KEY, "/f"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    send(UninstallProgress::Log("Entrada del Registro eliminada.".to_string()));

    if cfg.remove_user_data {
        send(UninstallProgress::Step {
            fraction: 0.7,
            label: "Eliminando historial y configuración...".to_string(),
        });
        let data_dir = user_data_dir();
        if data_dir.exists() {
            match fs::remove_dir_all(&data_dir) {
                Ok(()) => send(UninstallProgress::Log(format!(
                    "Datos de usuario eliminados ({}).",
                    data_dir.display()
                ))),
                Err(e) => send(UninstallProgress::Log(format!(
                    "Aviso: no se pudieron eliminar datos en {}: {e}",
                    data_dir.display()
                ))),
            }
        }
    }

    send(UninstallProgress::Step {
        fraction: 0.85,
        label: "Eliminando archivos de la aplicación...".to_string(),
    });
    for name in [EXE_NAME, "yt-dlp.exe"] {
        let p = cfg.install_dir.join(name);
        if p.is_file() {
            match fs::remove_file(&p) {
                Ok(()) => send(UninstallProgress::Log(format!("Eliminado {name}."))),
                Err(e) => send(UninstallProgress::Log(format!(
                    "Aviso: no se pudo eliminar {name}: {e}"
                ))),
            }
        }
    }

    let uninstall_exe = cfg.install_dir.join(UNINSTALL_NAME);
    let self_exe = std::env::current_exe().ok();
    let defer_self = if let Some(cur) = self_exe
        && cur.eq_ignore_ascii_case_path(&uninstall_exe)
    {
        Some(uninstall_exe)
    } else {
        if uninstall_exe.is_file() {
            let _ = fs::remove_file(&uninstall_exe);
        }
        // Only removes directory if completely empty.
        let _ = fs::remove_dir(&cfg.install_dir);
        None
    };

    send(UninstallProgress::Step {
        fraction: 1.0,
        label: "Desinstalación completada.".to_string(),
    });
    send(UninstallProgress::Finished(Ok(defer_self)));
}

trait PathEqAscii {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool;
}

impl PathEqAscii for Path {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool {
        self.to_string_lossy()
            .eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

impl InstallProgress {
    fn into_uninstall(self) -> UninstallProgress {
        match self {
            InstallProgress::Step { fraction, label } => {
                UninstallProgress::Step { fraction, label }
            }
            InstallProgress::Log(s) => UninstallProgress::Log(s),
            InstallProgress::Finished(_) => UninstallProgress::Finished(Ok(None)),
        }
    }
}

pub fn schedule_self_delete(uninstall_exe: &Path, install_dir: &Path) {
    #[cfg(windows)]
    {
        // Uses rmdir without /S so non-empty user folders are never wiped.
        let _ = command_hidden("cmd")
            .args([
                "/C",
                "ping 127.0.0.1 -n 3 > NUL & del /F /Q \"%YTEXP_UNINST%\" & rmdir \"%YTEXP_DIR%\"",
            ])
            .env("YTEXP_UNINST", uninstall_exe)
            .env("YTEXP_DIR", install_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = (uninstall_exe, install_dir);
    }
}

pub fn launch_installed_app(exe_path: &Path) {
    let mut cmd = Command::new(exe_path);
    if let Some(dir) = exe_path.parent() {
        cmd.current_dir(dir);
    }
    let _ = cmd.spawn();
}

fn write_app_binary(dest: &Path) -> Result<usize, String> {
    #[cfg(feature = "bundle-app")]
    {
        fs::write(dest, EMBEDDED_APP)
            .map_err(|e| format!("No se pudo escribir {}: {e}", dest.display()))?;
        Ok(EMBEDDED_APP.len())
    }

    #[cfg(not(feature = "bundle-app"))]
    {
        let mut candidates = Vec::new();
        if let Ok(cur) = std::env::current_exe()
            && let Some(dir) = cur.parent()
        {
            candidates.push(dir.join(EXE_NAME));
        }
        candidates.push(PathBuf::from("target").join("release").join(EXE_NAME));

        for src in candidates {
            if src.is_file() {
                let bytes = fs::copy(&src, dest)
                    .map_err(|e| format!("No se pudo copiar {}: {e}", src.display()))?;
                return Ok(bytes as usize);
            }
        }
        Err(format!(
            "No se encontró {EXE_NAME} empaquetado. Compila usando build-setup.ps1."
        ))
    }
}

fn stop_running_app() {
    #[cfg(windows)]
    {
        let _ = command_hidden("taskkill")
            .args(["/IM", EXE_NAME, "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn install_ytdlp(install_dir: &Path, winget: bool, send: &impl Fn(InstallProgress)) {
    if winget {
        send(InstallProgress::Log("Ejecutando winget install yt-dlp.yt-dlp...".to_string()));
        if run_winget_package("yt-dlp.yt-dlp", send) {
            send(InstallProgress::Log("yt-dlp instalado correctamente vía winget.".to_string()));
            return;
        }
        send(InstallProgress::Log(
            "winget no completó yt-dlp; intentando descarga directa...".to_string(),
        ));
    }

    let dest = install_dir.join("yt-dlp.exe");
    let status = command_hidden("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Invoke-WebRequest -UseBasicParsing -Uri $env:YTEXP_URL -OutFile $env:YTEXP_OUT",
        ])
        .env("YTEXP_URL", YTDLP_DIRECT_URL)
        .env("YTEXP_OUT", &dest)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status();

    match status {
        Ok(s) if s.success() && dest.is_file() => {
            send(InstallProgress::Log(format!(
                "yt-dlp.exe descargado junto a la app ({}).",
                dest.display()
            )));
        }
        _ => {
            send(InstallProgress::Log(
                "Aviso: no se pudo descargar yt-dlp automáticamente. Instálalo con: winget install yt-dlp.yt-dlp"
                    .to_string(),
            ));
        }
    }
}

fn install_ffmpeg(winget: bool, send: &impl Fn(InstallProgress)) {
    if !winget {
        send(InstallProgress::Log(
            "Aviso: winget no está disponible para instalar ffmpeg automáticamente."
                .to_string(),
        ));
        return;
    }
    send(InstallProgress::Log("Ejecutando winget install Gyan.FFmpeg...".to_string()));
    if run_winget_package("Gyan.FFmpeg", send) {
        send(InstallProgress::Log("ffmpeg instalado correctamente vía winget.".to_string()));
    } else {
        send(InstallProgress::Log(
            "Aviso: winget no pudo instalar ffmpeg. Puedes instalarlo luego con: winget install Gyan.FFmpeg"
                .to_string(),
        ));
    }
}

fn run_winget_package(id: &str, send: &impl Fn(InstallProgress)) -> bool {
    let Ok(mut child) = command_hidden("winget")
        .args([
            "install",
            "-e",
            "--id",
            id,
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let clean = line.trim();
            if !clean.is_empty()
                && !clean.chars().all(|c| matches!(c, '-' | '\\' | '|' | '/' | ' '))
            {
                send(InstallProgress::Log(format!("  {clean}")));
            }
        }
    }

    child.wait().map(|s| s.success()).unwrap_or(false)
}

fn resolve_special_folder(name: &str) -> Option<PathBuf> {
    let out = command_hidden("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("[Environment]::GetFolderPath('{name}')"),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;

    let path_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path_str.is_empty() {
        None
    } else {
        Some(PathBuf::from(path_str))
    }
}

fn create_shortcut(
    lnk_path: &Path,
    target_path: &Path,
    workdir: &Path,
    description: &str,
) -> Result<(), String> {
    let script = concat!(
        "$ws = New-Object -ComObject WScript.Shell; ",
        "$sc = $ws.CreateShortcut($env:YTEXP_LNK); ",
        "$sc.TargetPath = $env:YTEXP_TARGET; ",
        "$sc.WorkingDirectory = $env:YTEXP_WORKDIR; ",
        "$sc.IconLocation = $env:YTEXP_TARGET + ',0'; ",
        "$sc.Description = $env:YTEXP_DESC; ",
        "$sc.Save()"
    );
    let out = command_hidden("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("YTEXP_LNK", lnk_path)
        .env("YTEXP_TARGET", target_path)
        .env("YTEXP_WORKDIR", workdir)
        .env("YTEXP_DESC", description)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn register_uninstall_entry(
    install_dir: &Path,
    exe_path: &Path,
    uninstall_path: &Path,
    estimated_kb: u32,
) -> Result<(), String> {
    let uninst_cmd = format!("\"{}\" --uninstall", uninstall_path.display());
    let dir_str = install_dir.to_string_lossy().into_owned();
    let icon_str = exe_path.to_string_lossy().into_owned();

    let sz_entries = [
        ("DisplayName", APP_NAME),
        ("DisplayVersion", APP_VERSION),
        ("Publisher", APP_NAME),
        ("InstallLocation", &dir_str),
        ("DisplayIcon", &icon_str),
        ("UninstallString", &uninst_cmd),
        ("QuietUninstallString", &uninst_cmd),
    ];

    for (name, value) in sz_entries {
        reg_add(name, "REG_SZ", value)?;
    }

    let kb_str = estimated_kb.to_string();
    reg_add("EstimatedSize", "REG_DWORD", &kb_str)?;
    reg_add("NoModify", "REG_DWORD", "1")?;
    reg_add("NoRepair", "REG_DWORD", "1")?;
    Ok(())
}

fn reg_add(name: &str, reg_type: &str, value: &str) -> Result<(), String> {
    let out = command_hidden("reg")
        .args([
            "add",
            UNINSTALL_REG_KEY,
            "/v",
            name,
            "/t",
            reg_type,
            "/d",
            value,
            "/f",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn bytes_to_kb(bytes: usize) -> u32 {
    ((bytes as u64).div_ceil(1024)).min(u32::MAX as u64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_uninstall_mode_from_flag_or_exe_name() {
        assert!(is_uninstall_mode(
            &["setup.exe".into(), "--uninstall".into()],
            Some(Path::new("C:/Temp/setup.exe"))
        ));
        assert!(is_uninstall_mode(
            &["uninstall.exe".into()],
            Some(Path::new("C:/Programs/YT Exporter/uninstall.exe"))
        ));
        assert!(!is_uninstall_mode(
            &["YT-Exporter-Setup.exe".into()],
            Some(Path::new("C:/Downloads/YT-Exporter-Setup.exe"))
        ));
    }

    #[test]
    fn validates_install_directory() {
        assert!(validate_install_dir(Path::new("")).is_err());
        assert!(validate_install_dir(Path::new("C:\\")).is_err());
        assert!(validate_install_dir(Path::new("C:\\Users\\Valen\\Programs\\YT Exporter")).is_ok());
    }

    #[test]
    fn converts_bytes_to_kb_rounding_up() {
        assert_eq!(bytes_to_kb(0), 0);
        assert_eq!(bytes_to_kb(1), 1);
        assert_eq!(bytes_to_kb(5_642_752), 5511);
    }
}
