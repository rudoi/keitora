# Rerun every GPUI perf baseline and fail on a regression (see tools/keitora-perf/README.md).
#
#   pwsh scripts/perf.ps1                      # all mock suites, 5 runs each
#   pwsh scripts/perf.ps1 --only 'board,rail-drag' --runs 3
#   pwsh scripts/perf.ps1 --update-baselines
#
# Builds the harness (release, perf feature) and the perf runner in one cargo call,
# then runs the runner with these arguments. Exit: 0 pass, 1 regression, 2 broken run
# or bad usage; a failed build passes cargo's code through.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# Windows can't replace a running exe, and a stray instance would skew the numbers. A
# running Keitora (keitora-app) is the user's and doesn't block a run.
$running = @(Get-Process -Name 'keitora-harness' -ErrorAction SilentlyContinue)
if ($running.Count -gt 0) {
    $pids = ($running | ForEach-Object { $_.Id }) -join ', '
    Write-Error "keitora-harness is running (PID $pids); close it first." -ErrorAction Continue
    exit 2
}

# Called from PowerShell, an unquoted `--only board,rail-drag` arrives as an array,
# which would reach the harness as separate arguments: join it back with commas.
$passed = @(foreach ($a in $args) {
    if ($a -is [array]) { $a -join ',' } else { "$a" }
})

$code = 0
Push-Location $root
try {
    cargo build --release -j 4 -p keitora-harness -p keitora-perf --features keitora-harness/perf
    $code = $LASTEXITCODE
    if ($code -eq 0) {
        & (Join-Path $root "target/release/keitora-perf.exe") @passed
        $code = $LASTEXITCODE
    }
}
finally {
    Pop-Location
}
exit $code
