# A local, Windows-only dry run of the release (.github/workflows/release.yml's tag build): the
# same steps, in order, producing every Windows file a tag would publish, then checked as the
# updater would check them. Nothing is published, tagged, pushed or installed.
# The Mac dry run is the macos-build job's steps in release.yml, run by hand on a Mac.
#
#   pwsh scripts/release-dry-run.ps1 -Fork <a keitora-herdr checkout or URL>
#   pwsh scripts/release-dry-run.ps1 -NoSidecar          # bundle without keitora-herdr
#   pwsh scripts/release-dry-run.ps1 -SkipBuild -NoSidecar   # reuse the release build
#
# The bundle is the installed Keitora; the check is Keitora_<v>_x64-setup.exe and its
# .sig verified with the updater's own code (keitora-bundle check-release), then the publish
# job's files and flags (scripts/release-version.ts --check-release).
#
# The updater files are signed with a THROWAWAY minisign key made in a temp folder (password
# `dry-run`) and deleted when the run ends, never the release key; the check runs against that
# key's public half. Authenticode is skipped: the Windows signing variables are cleared for the
# run, so the app, its keitora-herdr and the installer stay unsigned.
#
# Steps, as the workflow: build the sidecar (scripts/herdr-fork-build.py) -> bundle and sign the
# installer (scripts/bundle.ps1) -> keitora-bundle check-release -> the publish check. The
# result is target/keitora-bundle/<version>/.

param(
    [ValidateRange(1, 64)][int]$Jobs = 4,
    [string]$Fork = '',
    [switch]$NoSidecar,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'the dry run is Windows-only, as the release is' }

$root = Split-Path -Parent $PSScriptRoot
# The app crate's version, which the bundle ships at.
$cargo = Get-Content (Join-Path $root 'crates/keitora-app/Cargo.toml') -Raw
if ($cargo -notmatch '(?ms)^\[package\][^\[]*?^version\s*=\s*"([^"]+)"') {
    throw "crates/keitora-app/Cargo.toml has no package version"
}
$version = $Matches[1]
$publish = Join-Path $root "target/keitora-bundle/$version"

function Invoke-Step([string]$what, [scriptblock]$run) {
    Write-Host "==> $what"
    & $run
    if ($LASTEXITCODE) { throw "$what failed (exit $LASTEXITCODE)" }
}

function Invoke-BundleTool([string[]]$cmd) {
    cargo run -q --locked -j $Jobs -p keitora-bundle -- @cmd
}

# Every signing variable the bundle reads, cleared for the run and put back after it.
$signingVars = @(
    'KEITORA_WINDOWS_CERT_THUMBPRINT', 'KEITORA_WINDOWS_SIGN_COMMAND', 'KEITORA_WINDOWS_TIMESTAMP_URL',
    'TAURI_SIGNING_PRIVATE_KEY', 'TAURI_SIGNING_PRIVATE_KEY_PASSWORD', 'KEITORA_SIDECAR_DIR'
)
$saved = @{}
foreach ($v in $signingVars) {
    $saved[$v] = [Environment]::GetEnvironmentVariable($v)
    # Removed, not set to $null: PowerShell passes $null to a string parameter as "", which leaves
    # the variable defined and empty for the bundle (an empty sidecar folder, say).
    Remove-Item -Path "Env:$v" -ErrorAction SilentlyContinue
}

$keyDir = Join-Path ([IO.Path]::GetTempPath()) "keitora-dry-run-$([guid]::NewGuid().ToString('N'))"
Push-Location $root
try {
    Invoke-Step 'a throwaway updater key' { Invoke-BundleTool @('keygen', '--out', $keyDir) }
    $pub = Join-Path $keyDir 'updater.pub'

    $bundleArgs = @{ Jobs = $Jobs; SkipBuild = $SkipBuild; UpdaterPubkey = $pub }
    if (-not $NoSidecar) {
        $forkArgs = @('--jobs', $Jobs)
        if ($Fork) { $forkArgs += @('--fork', $Fork) }
        Invoke-Step 'the keitora-herdr sidecar' { python scripts/herdr-fork-build.py @forkArgs }
        $id = (Get-Content scripts/herdr-fork.json -Raw | ConvertFrom-Json).build_id
        $bundleArgs.SidecarDir = Join-Path $root "target/keitora-herdr/$id/sidecar"
    }
    if ($NoSidecar) { $bundleArgs.NoSidecar = $true }

    $env:TAURI_SIGNING_PRIVATE_KEY = Join-Path $keyDir 'updater.key'
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = 'dry-run'
    Invoke-Step 'bundle and sign the installer' { & (Join-Path $root 'scripts/bundle.ps1') @bundleArgs }

    # The bundle refuses any keitora-herdr but the pinned one; check it shipped one at all.
    $shipped = (Get-Content (Join-Path $publish 'bundle-summary.json') -Raw | ConvertFrom-Json).keitora_herdr
    if (-not $NoSidecar -and -not $shipped) { throw 'the installer ships no keitora-herdr' }
    Invoke-Step 'check the release as the updater would' {
        Invoke-BundleTool @('check-release', $publish, $version, '--platform', 'windows', '--updater-pubkey', $pub)
    }
    Invoke-Step 'what the publish job uploads' {
        yarn --silent tsx scripts/release-version.ts --check-release $publish --version $version --platform windows
    }
    Write-Host "dry run: every file is in $publish (Authenticode is owed to a real run)"
} finally {
    Pop-Location
    Remove-Item -Recurse -Force $keyDir -ErrorAction SilentlyContinue
    foreach ($v in $signingVars) {
        Remove-Item -Path "Env:$v" -ErrorAction SilentlyContinue
        if ($null -ne $saved[$v]) { Set-Item -Path "Env:$v" -Value $saved[$v] }
    }
}
