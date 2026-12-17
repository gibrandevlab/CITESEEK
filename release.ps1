<#
.SYNOPSIS
    Sinkronkan versi CiteSeek lalu (opsional) build artefak rilis ke releases\v<versi>\.

.DESCRIPTION
    - Versi dinormalisasi tanpa prefix "v" untuk file konfigurasi, dan v<versi> untuk nama folder/tag.
    - Hanya kemunculan PERTAMA versi di tiap file yang diubah (versi dependency tidak disentuh).
    - File ditulis ulang sebagai UTF-8 tanpa BOM.
    - Folder releases\v<versi>\ tidak pernah dihapus; versi lain tidak disentuh.

.PARAMETER Version
    Versi rilis, mis. 1.2.0 atau v1.2.0 (wajib).

.PARAMETER Target
    all (default) | installer | standalone

.PARAMETER BumpOnly
    Hanya update versi di file konfigurasi, tanpa build (cocok bila build diserahkan ke CI).

.EXAMPLE
    .\release.ps1 -Version 1.2.0
    .\release.ps1 -Version v1.2.0 -Target standalone
    .\release.ps1 -Version 1.2.0 -BumpOnly
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Version,

    [ValidateSet('all', 'installer', 'standalone')]
    [string]$Target = 'all',

    [switch]$BumpOnly
)

$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location -LiteralPath $RepoRoot

# --- Normalisasi versi -------------------------------------------------------
$clean = $Version.Trim() -replace '^[vV]', ''
if ($clean -notmatch '^\d+\.\d+\.\d+([-.+][0-9A-Za-z.-]+)?$') {
    throw "Versi tidak valid: '$Version'. Gunakan format 1.2.0 atau v1.2.0."
}
$tag = "v$clean"
$outRel = "releases\$tag"
$outDir = Join-Path $RepoRoot $outRel

Write-Host "== CiteSeek release ==" -ForegroundColor Cyan
Write-Host "Versi    : $clean"
Write-Host "Tag      : $tag"
Write-Host "Target   : $(if ($BumpOnly) { 'bump-only' } else { $Target })"
Write-Host "Output   : $outRel"
Write-Host ""

# --- Helper baca/tulis UTF-8 tanpa BOM --------------------------------------
function Read-Utf8([string]$Path) {
    return [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
}

function Write-Utf8NoBom([string]$Path, [string]$Text) {
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Text, $enc)
}

# Ganti HANYA kemunculan pertama dari pola regex.
function Set-FirstMatch([string]$Path, [string]$Pattern, [string]$Replacement, [string]$Label) {
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "File tidak ditemukan: $Path"
    }
    $text = Read-Utf8 $Path
    $rx = New-Object System.Text.RegularExpressions.Regex($Pattern)
    $m = $rx.Match($text)
    if (-not $m.Success) {
        throw "Pola versi tidak ditemukan di $Label ($Path)"
    }
    $newText = $rx.Replace($text, $Replacement, 1)
    Write-Utf8NoBom $Path $newText
    Write-Host ("  [ok] {0}: {1} -> {2}" -f $Label, $m.Value, $Replacement)
}

# --- Sinkronisasi versi ------------------------------------------------------
Write-Host "Sinkronisasi versi:"

$cargoMain = Join-Path $RepoRoot 'citeseek\Cargo.toml'
$cargoTauri = Join-Path $RepoRoot 'citeseek\src-tauri\Cargo.toml'
$tauriConf = Join-Path $RepoRoot 'citeseek\src-tauri\tauri.conf.json'

Set-FirstMatch $cargoMain  '(?m)^version\s*=\s*"[^"]*"' ("version = `"$clean`"") 'citeseek/Cargo.toml'
Set-FirstMatch $cargoTauri '(?m)^version\s*=\s*"[^"]*"' ("version = `"$clean`"") 'citeseek/src-tauri/Cargo.toml'
# JSON: hanya "version" pertama (di level atas), jangan sentuh field lain.
Set-FirstMatch $tauriConf  '(?m)"version"\s*:\s*"[^"]*"' ("`"version`": `"$clean`"") 'citeseek/src-tauri/tauri.conf.json'

Write-Host ""

# --- Build -------------------------------------------------------------------
$built = @()

if (-not $BumpOnly) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null

    Push-Location -LiteralPath (Join-Path $RepoRoot 'citeseek')
    try {
        if ($Target -eq 'standalone' -or $Target -eq 'all') {
            Write-Host "[standalone] cargo build --release --features embed-static" -ForegroundColor Yellow
            $global:LASTEXITCODE = 0
            & cargo build --release --features embed-static
            if ($LASTEXITCODE -ne 0) {
                throw "cargo build (standalone) gagal dengan exit code $LASTEXITCODE"
            }

            $src = Join-Path (Get-Location) 'target\release\citeseek.exe'
            if (-not (Test-Path -LiteralPath $src)) {
                throw "Binary standalone tidak ditemukan: $src"
            }
            $dstName = "citeseek-v$clean-windows-x64.exe"
            Copy-Item -LiteralPath $src -Destination (Join-Path $outDir $dstName) -Force
            $built += $dstName
            Write-Host "  -> $outRel\$dstName"
        }

        if ($Target -eq 'installer' -or $Target -eq 'all') {
            # Catatan: JANGAN pakai --features embed-static di Tauri; installer
            # mengandalkan bundle.resources untuk folder static/.
            Write-Host "[installer] cargo tauri build --bundles nsis" -ForegroundColor Yellow
            $global:LASTEXITCODE = 0
            & cargo tauri build --bundles nsis
            if ($LASTEXITCODE -ne 0) {
                throw "cargo tauri build (nsis) gagal dengan exit code $LASTEXITCODE"
            }

            $src = Join-Path (Get-Location) "src-tauri\target\release\bundle\nsis\CiteSeek_${clean}_x64-setup.exe"
            if (-not (Test-Path -LiteralPath $src)) {
                throw "Installer NSIS tidak ditemukan: $src (cek versi di tauri.conf.json / nama file bundler)"
            }
            $dstName = "CiteSeek_${clean}_x64-setup.exe"
            Copy-Item -LiteralPath $src -Destination (Join-Path $outDir $dstName) -Force
            $built += $dstName
            Write-Host "  -> $outRel\$dstName"
        }
    }
    finally {
        Pop-Location
    }
    Write-Host ""
}
else {
    Write-Host "BumpOnly: build dilewati. Perubahan versi siap di-commit dan dibangun oleh CI." -ForegroundColor Yellow
    Write-Host ""
}

# --- Ringkasan folder output -------------------------------------------------
if (Test-Path -LiteralPath $outDir) {
    Write-Host "Folder output: $outRel\" -ForegroundColor Green
    $files = Get-ChildItem -LiteralPath $outDir -File | Sort-Object Name
    if ($files.Count -eq 0) {
        Write-Host "  (kosong)"
    }
    else {
        foreach ($f in $files) {
            Write-Host ("  - {0}  ({1:N2} MB)" -f $f.Name, ($f.Length / 1MB))
        }
    }
}
else {
    Write-Host "Folder output: $outRel\ (belum dibuat; jalankan tanpa -BumpOnly untuk build)" -ForegroundColor Yellow
}

Write-Host ""

# --- Saran simpan build lama (opsional, sekali saja) -------------------------
$legacyVersion = '1.1.1'
$legacySrc = Join-Path $RepoRoot "citeseek\src-tauri\target\release\bundle\nsis\CiteSeek_${legacyVersion}_x64-setup.exe"
$legacyDstDir = Join-Path $RepoRoot "releases\v$legacyVersion"
$legacyDst = Join-Path $legacyDstDir "CiteSeek_${legacyVersion}_x64-setup.exe"
if ($clean -ne $legacyVersion -and (Test-Path -LiteralPath $legacySrc) -and -not (Test-Path -LiteralPath $legacyDst)) {
    Write-Host "Build lama v$legacyVersion terdeteksi. Untuk mengarsipkannya ke folder versinya (opsional):" -ForegroundColor Cyan
    Write-Host "  New-Item -ItemType Directory -Force -Path `"releases\v$legacyVersion`" | Out-Null"
    Write-Host "  Copy-Item `"citeseek\src-tauri\target\release\bundle\nsis\CiteSeek_${legacyVersion}_x64-setup.exe`" `"releases\v$legacyVersion\`""
    Write-Host ""
}

# --- Langkah git (TIDAK dijalankan otomatis) ---------------------------------
Write-Host "Langkah berikutnya (jalankan manual, script ini tidak auto-commit/push):" -ForegroundColor Cyan
Write-Host "  git add citeseek/Cargo.toml citeseek/src-tauri/Cargo.toml citeseek/src-tauri/tauri.conf.json release.ps1 .github/workflows/release.yml .gitignore"
Write-Host "  git commit -m `"Release $tag`""
Write-Host "  git tag $tag"
Write-Host "  git push --follow-tags"
