# Rerun every GPUI perf baseline and fail on a regression (see tools/keitora-perf/README.md).
#
#   pwsh scripts/perf.ps1                      # all mock suites, 5 runs each
#   pwsh scripts/perf.ps1 --only 'board,rail-drag' --runs 3
#   pwsh scripts/perf.ps1 --update-baselines
#   pwsh scripts/perf.ps1 --live scale-home --scale-home D:/scratch/scale   # needs the go-ahead
#   pwsh scripts/perf.ps1 --load cpu:2xcores --confirm-quiet --out D:/scratch/loaded  # quiet machine only
#
# Runs under pwsh on Windows, macOS and Linux. Builds the harness (release, perf feature),
# the perf runner and the load generator in one cargo call (with keitora-test-home when
# --churn is given, and the fake agents when --load is), then runs the runner (keitora-perf,
# with .exe on Windows only) with these arguments, passed through unchanged (a --load
# profile's `:` included). keitora-perf, never this script, starts and stops the load.
# On Windows a --live run is bracketed by scripts/live-snapshot.ps1 before and after; a
# failed before snapshot (or one with no live herdr server) stops it, and a dirty compare
# fails it. Exit: 0 pass, 1 regression or a dirty compare, 2 broken run or bad usage; a
# failed build passes cargo's code through.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = if ($env:OS -eq 'Windows_NT') { '.exe' } else { '' }

# Windows can't replace a running exe, and elsewhere a stray instance skews the numbers.
# 'keitora-harness' is 15 characters, the Linux process-name limit, so the -Name match is
# not truncated. A running Keitora (keitora-app) is the user's and doesn't block a run.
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

# --churn runs keitora-test-home beside every app run: build it too. --load's isolated
# redraw suite launches the fake agents from a throwaway Test home: build them beside it.
$packages = @('-p', 'keitora-harness', '-p', 'keitora-perf', '-p', 'keitora-loadgen')
if (@($passed | Where-Object { $_ -eq '--churn' -or $_ -like '--churn=*' }).Count -gt 0) {
    $packages += @('-p', 'keitora-test-home')
}
if (@($passed | Where-Object { $_ -eq '--load' -or $_ -like '--load=*' }).Count -gt 0) {
    $packages += @('-p', 'keitora-fake-agents')
}

# A --live run (`--live X` or `--live=X`) on Windows is bracketed by a live snapshot: the
# live herdr server and the Keitora home are recorded before, the runner is told it is
# bracketed (KEITORA_PERF_BRACKETED is set here and nowhere else), and the after snapshot
# must compare clean. macOS and Linux have no snapshot; runs without --live are not
# bracketed.
$live = @($passed | Where-Object { $_ -eq '--live' -or $_ -like '--live=*' }).Count -gt 0
$bracket = $live -and $env:OS -eq 'Windows_NT'

$code = 0
Push-Location $root
try {
    cargo build --release @packages --features keitora-harness/perf
    $code = $LASTEXITCODE
    if ($code -eq 0 -and -not $bracket) {
        & (Join-Path $root "target/release/keitora-perf$exe") @passed
        $code = $LASTEXITCODE
    } elseif ($code -eq 0) {
        $snap = Join-Path $PSScriptRoot 'live-snapshot.ps1'
        $dir = Join-Path $env:TEMP "keitora-perf-bracket-$PID-$([DateTime]::UtcNow.ToString('yyyyMMddHHmmss'))"
        New-Item -ItemType Directory -Path $dir | Out-Null
        $before = Join-Path $dir 'before.json'
        $after = Join-Path $dir 'after.json'
        & pwsh -NoProfile -File $snap -Out $before
        if ($LASTEXITCODE -ne 0) {
            Write-Error "the live snapshot before the run failed (exit $LASTEXITCODE); not running" -ErrorAction Continue
            exit 2
        }
        $servers = @((Get-Content -LiteralPath $before -Raw | ConvertFrom-Json).processes |
            Where-Object { $_.server })
        if ($servers.Count -eq 0) {
            Write-Error 'no live herdr server in the before snapshot: nothing to check the run against; not running' -ErrorAction Continue
            exit 2
        }
        $compare = 0
        try {
            $env:KEITORA_PERF_BRACKETED = '1'
            & (Join-Path $root "target/release/keitora-perf$exe") @passed
            $code = $LASTEXITCODE
        }
        finally {
            Remove-Item Env:KEITORA_PERF_BRACKETED -ErrorAction SilentlyContinue
            & pwsh -NoProfile -File $snap -Out $after
            if ($LASTEXITCODE -ne 0) {
                $compare = 1
            } else {
                & pwsh -NoProfile -File $snap -Compare $before $after
                $compare = $LASTEXITCODE
            }
            Write-Output "keitora-perf bracket: snapshots in $dir"
        }
        # A dirty compare fails the run even when keitora-perf passed; a keitora-perf
        # failure keeps its own code.
        if ($compare -ne 0) {
            Write-Error "the live snapshot compare failed (exit $compare): see the findings above" -ErrorAction Continue
            if ($code -eq 0) { $code = 1 }
        }
    }
}
finally {
    Pop-Location
}
exit $code
