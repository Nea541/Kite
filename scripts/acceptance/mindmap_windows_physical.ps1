param(
    [Parameter(Mandatory = $true)]
    [string]$KiteExe,
    [string]$OutputDir = "target\mindmap-acceptance\windows-release",
    [string]$XMindExe = "$env:LOCALAPPDATA\Programs\Xmind\Xmind.exe",
    [string[]]$XMindScreenshots = @(),
    [switch]$BuildCore,
    [switch]$Force
)

$ErrorActionPreference = "Stop"
if ($env:OS -ne "Windows_NT") {
    throw "This script must run on native Windows."
}
if ($env:GITHUB_ACTIONS -eq "true" -or $env:CI -eq "true") {
    throw "Hosted CI can never produce physical-windows release evidence."
}

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Set-Location $repo
$kite = (Resolve-Path $KiteExe).Path
$output = Join-Path $repo $OutputDir
$screenshots = Join-Path $output "screenshots"
New-Item -ItemType Directory -Force -Path $output, $screenshots | Out-Null

Write-Host "Physical Windows attestation"
Write-Host "This script will record the current Windows machine as physical hardware evidence."
Write-Host "Do not run it in UTM, Parallels, VMware, Hyper-V, VirtualBox, QEMU, or a hosted runner."
if (-not $Force) {
    $answer = Read-Host "Type EXACTLY 'PHYSICAL WINDOWS' to continue"
    if ($answer -ne "PHYSICAL WINDOWS") {
        throw "Physical Windows attestation was not confirmed."
    }
}

python -m pip install --disable-pip-version-check pillow psutil pywin32
if ($BuildCore) {
    cargo build --locked --bin kite-mindmap-acceptance
}
if (-not (Test-Path "target\debug\kite-mindmap-acceptance.exe")) {
    throw "target\debug\kite-mindmap-acceptance.exe is missing; rerun with -BuildCore."
}

python scripts/acceptance/mindmap_screenshots.py `
    --repo-root $repo `
    --kite-exe $kite `
    --output-dir $screenshots `
    --evidence-class physical-windows `
    --skip-xmind
if ($LASTEXITCODE -ne 0) { throw "Kite screenshot capture failed." }

$shots = @(Get-ChildItem $screenshots -Filter "windows-capability-editor.png" -File | ForEach-Object { $_.FullName })
if ($shots.Count -eq 0) {
    throw "The 3,019-node capability editor screenshot is missing."
}

$pythonArgs = @(
    "scripts/acceptance/mindmap_release_gate.py",
    "windows",
    "--kite-exe", $kite,
    "--output", $output,
    "--screenshots-dir", $screenshots,
    "--physical-attestation", "I confirm this is physical hardware, not a VM or hosted runner."
)
if ($BuildCore) { $pythonArgs += "--build-core" }
foreach ($shot in $XMindScreenshots) {
    $resolved = (Resolve-Path $shot).Path
    $pythonArgs += @("--xmind-screenshot", $resolved)
}

python @pythonArgs
if ($LASTEXITCODE -ne 0) {
    Write-Host "Release manifest is incomplete. See $output\release-manifest.json"
    exit $LASTEXITCODE
}

Write-Host "Physical Windows evidence written to $output\release-manifest.json"
Write-Host "Required XMind 27.01 readback screenshots:"
Write-Host "  1. capability fixture opened by XMind 27.01"
Write-Host "  2. advanced-objects fixture opened by XMind 27.01"
Write-Host "Pass them with -XMindScreenshots after dismissing XMind's first-run overlay."
