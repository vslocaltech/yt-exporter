$ErrorActionPreference = "Stop"

Write-Host "==> [1/3] Compilando yt-exporter (release)..." -ForegroundColor Cyan
cargo build --release --bin yt-exporter
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> [2/3] Compilando YT-Exporter-Setup.exe (con app embebida)..." -ForegroundColor Cyan
cargo build --release --bin yt-exporter-setup --features bundle-app
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> [3/3] Generando dist\YT-Exporter-Setup.exe..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path "dist" | Out-Null
Copy-Item -Force "target\release\yt-exporter-setup.exe" "dist\YT-Exporter-Setup.exe"

$item = Get-Item "dist\YT-Exporter-Setup.exe"
$mb = [math]::Round($item.Length / 1MB, 2)
Write-Host "Listo: $($item.FullName) ($mb MB)" -ForegroundColor Green
