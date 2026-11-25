param(
    [string]$Configuration = "debug"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root "Cargo.toml"
$reports = Join-Path $root "reports"
$exe = Join-Path $root "target\$Configuration\kite-plico-shell.exe"

New-Item -ItemType Directory -Force -Path $reports | Out-Null

cargo build --manifest-path $manifest
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed"
}

$states = @(
    @{ Name = "regular-light"; Args = @() },
    @{ Name = "clear-light"; Args = @("--clear") },
    @{ Name = "regular-dark"; Args = @("--dark") },
    @{ Name = "clear-dark"; Args = @("--dark", "--clear") },
    @{ Name = "regular-light-200"; Args = @("--scale", "2") },
    @{ Name = "regular-dark-200"; Args = @("--dark", "--scale", "2") },
    @{ Name = "compact-dark"; Args = @("--dark", "--compact") },
    @{ Name = "islands-light"; Args = @("--islands") },
    @{ Name = "islands-dark"; Args = @("--dark", "--islands") },
    @{ Name = "opaque-light"; Args = @("--opaque") },
    @{ Name = "narrow-light"; Args = @("--width", "1280", "--height", "800") },
    @{ Name = "narrow-dark"; Args = @("--dark", "--width", "1280", "--height", "800") }
)

foreach ($state in $states) {
    $output = Join-Path $reports ($state.Name + ".png")
    $arguments = @("--capture", $output, "--width", "1920", "--height", "1080") + $state.Args
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "capture failed: $($state.Name)"
    }
    $file = Get-Item -LiteralPath $output
    if ($file.Length -lt 10000) {
        throw "capture looks invalid: $($state.Name) ($($file.Length) bytes)"
    }
    Write-Output ("{0}: {1} bytes" -f $state.Name, $file.Length)
}

$bench = Join-Path $reports "glass-bench-regular.png"
cargo run --quiet --bin glass_bench --manifest-path $manifest -- --capture $bench
if ($LASTEXITCODE -ne 0) {
    throw "glass bench capture failed"
}
Write-Output ("glass-bench-regular: {0} bytes" -f (Get-Item -LiteralPath $bench).Length)

Write-Output "Captured $($states.Count) states in $reports"
