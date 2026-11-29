# YT Exporter

Aplicación de escritorio nativa escrita en **Rust** (`eframe`/`egui`) para exportar audio **MP3** (con metadatos y carátula incrustada) y video **MP4** desde **YouTube** y **YouTube Music**.

## Descarga (Windows)

Descargá el instalador `YT-Exporter-Setup.exe` desde la sección [**Releases**](https://github.com/vslocaltech/yt-exporter/releases/latest).

El Setup Wizard:
- Instala `YT Exporter` en `%LOCALAPPDATA%\Programs\YT Exporter` (sin requerir permisos de administrador).
- Crea accesos directos opcionales en Escritorio y Menú Inicio, y registra la app en **Agregar o quitar programas** con desinstalador limpio.
- Verifica e instala automáticamente `yt-dlp` y `ffmpeg` si faltan.

## Funciones
- **YouTube y YouTube Music**: canciones, videos, shorts, álbumes y playlists completas.
- **MP3**: `320 / 192 / 128 kbps`, metadatos (título, artista, álbum, año) y carátula JPG incrustada.
- **MP4**: `Máxima / 1080p / 720p / 480p` con remux a `.mp4`.
- **Playlists**: previsualización con selección individual de pistas y subcarpeta automática opcional.
- **Cola simultánea**: de 1 a 5 descargas en paralelo, progreso en tiempo real, cancelación limpia y reintento masivo de fallidos.
- **Historial persistente**: búsqueda, filtro MP3/MP4, acceso rápido a la carpeta y re-descarga.

## Compilar desde código fuente

Requisitos: Rust toolchain (`cargo`), `yt-dlp` y `ffmpeg` (y opcionalmente `node` para los desafíos JS de YouTube).

```powershell
# Ejecutar en modo release
cargo run --release --bin yt-exporter

# Ejecutar tests
cargo test --bins

# Compilar instalador autocontenido en dist\YT-Exporter-Setup.exe
.\build-setup.ps1
```
