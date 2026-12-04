param(
    [Parameter(Mandatory = $true)]
    [string]$KiteExe,
    [string]$OutputDir = "target\mindmap-acceptance\windows-release",
    [string[]]$XMindScreenshots = @(),
    [string]$NativeUIEvidence = "",
    [string]$XMindExe = "$env:LOCALAPPDATA\Programs\Xmind\Xmind.exe",
    [string]$XMindInstaller = "target\downloads\xmind\Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe",
    [string]$XMindVersion = "27.01.05089",
    [string]$XMindBuild = "202611160719",
    [string]$XMindOverlayAttestation = "I confirm XMind quick-start, repair, compatibility, and upgrade overlays were dismissed before every readback capture.",
    [switch]$BuildCore,
    [switch]$RunGpuNativeTests,
    [switch]$RunKeyboard,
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
$expectedXMindVersion = "27.01.05089"
$expectedXMindBuild = "202611160719"
$expectedXMindSha256 = "f7ce67bbfbcaf3552197a1a1efd8671b66892b488056bb3e5fe766b3f72926e5"
if ($XMindVersion -ne $expectedXMindVersion -or $XMindBuild -ne $expectedXMindBuild) {
    throw "Windows acceptance requires XMind $expectedXMindVersion build $expectedXMindBuild."
}
$XMindExe = (Resolve-Path $XMindExe).Path
$actualXMindSha256 = (Get-FileHash -LiteralPath $XMindExe -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualXMindSha256 -ne $expectedXMindSha256) {
    throw "XMind executable SHA-256 mismatch: expected $expectedXMindSha256, observed $actualXMindSha256."
}
$kite = (Resolve-Path $KiteExe).Path
$output = Join-Path $repo $OutputDir
$screenshots = Join-Path $output "screenshots"
$installer = (Resolve-Path $XMindInstaller).Path
$installerHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $installer).Hash.ToLowerInvariant()
if ($installerHash -ne "4aa219de610ba2040ff9f634afa8ec5b34dceecc8a728722f1409b2a1b21050c") {
    throw "XMind installer SHA-256 mismatch: $installerHash"
}
$installerVersion = (Get-Item -LiteralPath $installer).VersionInfo.FileVersion
if ($installerVersion -ne "27.1.5089.202611160719") {
    throw "XMind installer FileVersion mismatch: $installerVersion"
}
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

if ($RunGpuNativeTests) {
    $env:CARGO_PROFILE_TEST_DEBUG = "0"
    $env:CARGO_PROFILE_TEST_OPT_LEVEL = "0"
    $env:RUST_MIN_STACK = "33554432"
    cargo test --locked --features windows-ui --bin kite-explorer mindmap_window::keyboard_tests -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "Windows GPUI keyboard routing tests failed." }
}

if ($RunKeyboard) {
    python scripts/acceptance/mindmap_windows_keyboard.py `
        --repo-root $repo `
        --kite-exe $kite `
        --fixture "tests\fixtures\mindmap\xmind-zen-multisheet.xmind" `
        --output-dir (Join-Path $output "keyboard") `
        --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner."
    if ($LASTEXITCODE -ne 0) { throw "Physical Windows keyboard acceptance failed." }
}

$coreAcceptance = (Resolve-Path "target\debug\kite-mindmap-acceptance.exe").Path
$generatedCapability = Join-Path $output "kite-capability-output.xmind"
$generatedAdvanced = Join-Path $output "kite-advanced-objects-output.xmind"

& $coreAcceptance `
    "tests\fixtures\mindmap\kite-rust-gpui-capability.xmind" `
    $generatedCapability `
    --output (Join-Path $output "core\capability.core.json") `
    --expected-topics 3019
if ($LASTEXITCODE -ne 0) { throw "Kite Rust Core capability acceptance failed." }

& $coreAcceptance `
    "tests\fixtures\mindmap\acceptance\kite-mindmap-advanced-objects.xmind" `
    $generatedAdvanced `
    --output (Join-Path $output "core\advanced.core.json") `
    --advanced-required
if ($LASTEXITCODE -ne 0) { throw "Kite Rust Core advanced-object acceptance failed." }

python scripts/acceptance/mindmap_screenshots.py `
    --repo-root $repo `
    --kite-exe $kite `
    --output-dir $screenshots `
    --capability-fixture $generatedCapability `
    --advanced-fixture $generatedAdvanced `
    --xmind-exe $XMindExe `
    --xmind-installer $installer `
    --xmind-version $XMindVersion `
    --xmind-build $XMindBuild `
    --xmind-overlay-attestation $XMindOverlayAttestation `
    --xmind-capability-input $generatedCapability `
    --xmind-advanced-input $generatedAdvanced `
    --evidence-class physical-windows `
    --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner." `
    --xmind-close-existing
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
    "--screenshots-manifest", (Join-Path $screenshots "manifest.json"),
    "--reuse-core",
    "--physical-attestation", "I confirm this is physical hardware, not a VM or hosted runner."
)
if (-not [string]::IsNullOrWhiteSpace($NativeUIEvidence)) {
    $pythonArgs += @("--native-ui-evidence", (Resolve-Path $NativeUIEvidence).Path)
}
if (-not [string]::IsNullOrWhiteSpace($XMindExe)) {
    $pythonArgs += @("--xmind-exe", (Resolve-Path $XMindExe).Path)
}
if (-not [string]::IsNullOrWhiteSpace($XMindInstaller)) {
    $pythonArgs += @("--xmind-installer", $installer)
}
if (-not [string]::IsNullOrWhiteSpace($XMindVersion)) {
    $pythonArgs += @("--xmind-version", $XMindVersion)
}
if (-not [string]::IsNullOrWhiteSpace($XMindBuild)) {
    $pythonArgs += @("--xmind-build", $XMindBuild)
}
if (-not [string]::IsNullOrWhiteSpace($XMindOverlayAttestation)) {
    $pythonArgs += @("--xmind-overlay-attestation", $XMindOverlayAttestation)
}
$readbackRoles = @("kite-capability-output", "kite-advanced-objects-output")
for ($i = 0; $i -lt $XMindScreenshots.Count; $i++) {
    $shot = $XMindScreenshots[$i]
    $resolved = (Resolve-Path $shot).Path
    $role = $readbackRoles[[Math]::Min($i, $readbackRoles.Count - 1)]
    $pythonArgs += @("--xmind-readback", "$role=$resolved")
}

python @pythonArgs
if ($LASTEXITCODE -ne 0) {
    Write-Host "Release manifest is incomplete. See $output\release-manifest.json"
    exit $LASTEXITCODE
}

Write-Host "Physical Windows evidence written to $output\release-manifest.json"
Write-Host "XMind 27.01 readbacks were captured from Kite-written outputs:"
Write-Host "  1. XMind 27.01 opening $generatedCapability"
Write-Host "  2. XMind 27.01 opening $generatedAdvanced"
Write-Host "If first-run UI blocks automation, rerun with -XMindScreenshots using images of these same outputs."
