# Bundle the GPUI app for release on this machine, as the installed Keitora (it replaces a
# Tauri install, published as Keitora_<v>_x64-setup.exe): the NSIS installer on Windows, the app and DMG on macOS (run under pwsh there). Signed only as far as
# the environment's signing settings allow; with none, an unsigned local bundle.
#
#   pwsh scripts/bundle.ps1                        # build, package, publish
#   pwsh scripts/bundle.ps1 -SkipBuild             # package the release build that's there
#   pwsh scripts/bundle.ps1 -SidecarDir target\keitora-herdr\<id>\sidecar   # ship keitora-herdr
#       (the folder scripts/herdr-fork-build.py writes; it lands in the install's herdr\ folder)
#   pwsh scripts/bundle.ps1 -NoSidecar   # bundle without keitora-herdr (a dry run only)
#   pwsh scripts/bundle.ps1 -UpdaterPubkey <key or file>   # check the updater signatures
#       against this key instead of the app's (the release dry run's throwaway key)
#
# The result lands in target/keitora-bundle/<version>/ with bundle-summary.json. This script only
# runs the keitora-bundle binary (tools/keitora-bundle); see packaging/README.md. It never installs
# or runs what it builds.

param(
    [ValidateRange(1, 64)][int]$Jobs = 4,
    [switch]$SkipBuild,
    [string]$SidecarDir = '',
    [switch]$NoSidecar,
    [string]$UpdaterPubkey = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

$bundleArgs = @('--jobs', $Jobs)
if ($SkipBuild) { $bundleArgs += '--skip-build' }
if ($SidecarDir) { $bundleArgs += @('--sidecar-dir', $SidecarDir) }
if ($NoSidecar) { $bundleArgs += '--no-sidecar' }
if ($UpdaterPubkey) { $bundleArgs += @('--updater-pubkey', $UpdaterPubkey) }

Push-Location $root
try {
    cargo run -q --locked -j $Jobs -p keitora-bundle -- @bundleArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
