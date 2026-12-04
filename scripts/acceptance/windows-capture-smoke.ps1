#requires -Version 5.1
<#
.SYNOPSIS
  Repeatable Windows capture acceptance smoke test for Kite.

.DESCRIPTION
  Exercises UI-independent Core capabilities through kite-cli:
  capture.sources, capture.image (display/region/window), output.save,
  capture.history.inspect, ocr.recognize, and output.copy.

  Each check is PASS, SKIP, or FAIL. Clipboard checks are skipped when no
  interactive desktop is available. No translation or cloud OCR path is used.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$KiteCli = '',
    [string]$OutputDir = '',
    [switch]$Json,
    [switch]$KeepArtifacts,
    [ValidateRange(10, 600)][int]$TimeoutSeconds = 120,
    [string]$EvidenceLabel = ''
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$script:Checks = New-Object System.Collections.Generic.List[object]
$script:Artifacts = New-Object System.Collections.Generic.List[object]
$script:HadFailure = $false
$script:KiteCliPath = $null
$script:InvocationDirectory = (Get-Location).Path
$script:RunRoot = $null
$script:HistoryPath = $null
$script:OwnsTempRoot = $false
$script:SmokeWindow = $null
$script:CaptureTempFailures = New-Object System.Collections.Generic.List[string]
$script:Cleanup = [ordered]@{
    attempted = $false
    performed = $false
    retained = $false
    path = $null
    reason = $null
}

function Add-Check {
    param(
        [Parameter(Mandatory = $true)][string]$Id,
        [Parameter(Mandatory = $true)][ValidateSet('PASS', 'SKIP', 'FAIL')][string]$Status,
        [Parameter(Mandatory = $true)][string]$IssueId,
        [Parameter(Mandatory = $true)][string]$Platform,
        [Parameter(Mandatory = $true)][string]$Summary,
        $Details = $null
    )

    $entry = [pscustomobject][ordered]@{
        id = $Id
        status = $Status
        issueId = $IssueId
        platform = $Platform
        summary = $Summary
        details = $Details
    }
    $script:Checks.Add($entry)
    if ($Status -eq 'FAIL') {
        $script:HadFailure = $true
    }
}

function Add-Artifact {
    param(
        [Parameter(Mandatory = $true)][string]$Kind,
        [Parameter(Mandatory = $true)][string]$Path,
        $Details = $null
    )
    if (-not [string]::IsNullOrWhiteSpace($Path) -and (Test-Path -LiteralPath $Path -PathType Leaf)) {
        $script:Artifacts.Add([pscustomobject][ordered]@{
            kind = $Kind
            path = $Path
            bytes = (Get-Item -LiteralPath $Path).Length
            sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
            details = $Details
        })
    }
}

function ConvertTo-NativeArgument {
    param([AllowNull()][string]$Value)

    if ($null -eq $Value) { $Value = '' }
    if ($Value.Length -eq 0) { return '""' }
    if ($Value -notmatch '[\s"]') { return $Value }

    $builder = New-Object System.Text.StringBuilder
    [void]$builder.Append('"')
    $backslash = [char]92
    $slashes = 0
    foreach ($character in $Value.ToCharArray()) {
        if ($character -eq $backslash) {
            $slashes++
            continue
        }
        if ($character -eq '"') {
            if ($slashes -gt 0) {
                [void]$builder.Append(''.PadLeft((2 * $slashes) + 1, $backslash))
            } else {
                [void]$builder.Append('\')
            }
            [void]$builder.Append('"')
            $slashes = 0
            continue
        }
        if ($slashes -gt 0) {
            [void]$builder.Append(''.PadLeft($slashes, $backslash))
            $slashes = 0
        }
        [void]$builder.Append($character)
    }
    if ($slashes -gt 0) {
        [void]$builder.Append(''.PadLeft(2 * $slashes, $backslash))
    }
    [void]$builder.Append('"')
    return $builder.ToString()
}

function Invoke-KiteCliProcess {
    param(
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][int]$ProcessTimeoutMs
    )

    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $script:KiteCliPath
    $startInfo.Arguments = (($Arguments | ForEach-Object { ConvertTo-NativeArgument $_ }) -join ' ')
    $startInfo.WorkingDirectory = $script:InvocationDirectory
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
    $startInfo.RedirectStandardOutput = $true
    $startInfo.RedirectStandardError = $true

    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $startInfo
    $timedOut = $false
    try {
        if (-not $process.Start()) { throw 'failed to start kite-cli' }
        $stdoutTask = $process.StandardOutput.ReadToEndAsync()
        $stderrTask = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit($ProcessTimeoutMs)) {
            $timedOut = $true
            try { $process.Kill() } catch { }
            [void]$process.WaitForExit(3000)
        }
        $stdout = $stdoutTask.Result
        $stderr = $stderrTask.Result
        $exitCode = if ($process.HasExited) { $process.ExitCode } else { -1 }
    }
    finally {
        $process.Dispose()
    }

    $parsed = $null
    foreach ($candidate in @($stdout, $stderr)) {
        if ([string]::IsNullOrWhiteSpace($candidate)) { continue }
        try {
            $parsed = $candidate | ConvertFrom-Json -ErrorAction Stop
            break
        } catch { }
    }

    return [pscustomobject][ordered]@{
        exitCode = $exitCode
        success = (-not $timedOut -and $exitCode -eq 0)
        timedOut = $timedOut
        stdout = $stdout
        stderr = $stderr
        json = $parsed
    }
}

function Invoke-Capability {
    param(
        [Parameter(Mandatory = $true)][string]$Capability,
        [hashtable]$Arguments = @{},
        [switch]$ReadOnly,
        [switch]$Confirm,
        [int]$ProcessTimeoutMs = 0
    )

    if ($ProcessTimeoutMs -le 0) { $ProcessTimeoutMs = $TimeoutSeconds * 1000 }
    $argumentsJson = $Arguments | ConvertTo-Json -Depth 30 -Compress
    $cliArgs = @('--deadline-ms', [string]$ProcessTimeoutMs)
    if ($ReadOnly) { $cliArgs += '--read-only' }
    if ($Confirm) { $cliArgs += '--confirm' }
    $cliArgs += @('call', $Capability, '--args', $argumentsJson, '--compact')
    return Invoke-KiteCliProcess -Arguments $cliArgs -ProcessTimeoutMs ($ProcessTimeoutMs + 15000)
}

function Get-CoreError {
    param($Response)
    if ($null -ne $Response.json -and $null -ne $Response.json.PSObject.Properties['code']) {
        return [pscustomobject][ordered]@{
            code = [string]$Response.json.code
            kind = [string]$Response.json.kind
            message = [string]$Response.json.message
        }
    }
    return [pscustomobject][ordered]@{
        code = $null
        kind = $null
        message = if (-not [string]::IsNullOrWhiteSpace($Response.stderr)) { $Response.stderr.Trim() } elseif (-not [string]::IsNullOrWhiteSpace($Response.stdout)) { $Response.stdout.Trim() } else { 'no structured error returned' }
    }
}

function Get-PngInfo {
    param([Parameter(Mandatory = $true)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw "PNG does not exist: $Path" }
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 24) { throw "PNG is too short: $Path" }
    $signature = [byte[]](0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
    for ($index = 0; $index -lt $signature.Length; $index++) {
        if ($bytes[$index] -ne $signature[$index]) { throw "file is not a PNG: $Path" }
    }
    if ([System.Text.Encoding]::ASCII.GetString($bytes, 12, 4) -ne 'IHDR') { throw "PNG has no leading IHDR chunk: $Path" }
    $width = ([int]$bytes[16] -shl 24) -bor ([int]$bytes[17] -shl 16) -bor ([int]$bytes[18] -shl 8) -bor [int]$bytes[19]
    $height = ([int]$bytes[20] -shl 24) -bor ([int]$bytes[21] -shl 16) -bor ([int]$bytes[22] -shl 8) -bor [int]$bytes[23]
    if ($width -le 0 -or $height -le 0) { throw "PNG has invalid dimensions ${width}x${height}: $Path" }
    return [pscustomobject][ordered]@{
        path = $Path
        width = $width
        height = $height
        byteLen = $bytes.Length
        sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

function Assert-CaptureAssetPng {
    param(
        [Parameter(Mandatory = $true)]$Asset,
        [int]$ExpectedWidth = 0,
        [int]$ExpectedHeight = 0
    )
    foreach ($field in @('tempPath', 'assetId', 'width', 'height', 'format', 'byteLen', 'contentSha256')) {
        if ($null -eq $Asset.PSObject.Properties[$field]) { throw "capture asset is missing $field" }
    }
    if ([string]$Asset.format -ne 'png') { throw "capture asset format is '$($Asset.format)', expected png" }
    $png = Get-PngInfo -Path ([string]$Asset.tempPath)
    if ([int]$Asset.width -ne $png.width -or [int]$Asset.height -ne $png.height) {
        throw "capture asset metadata $($Asset.width)x$($Asset.height) does not match PNG $($png.width)x$($png.height)"
    }
    if ([long]$Asset.byteLen -ne $png.byteLen) { throw "capture asset byteLen $($Asset.byteLen) does not match file $($png.byteLen)" }
    if ([string]$Asset.contentSha256 -ne $png.sha256) { throw 'capture asset SHA-256 does not match file' }
    if ($ExpectedWidth -gt 0 -and $png.width -ne $ExpectedWidth) { throw "PNG width $($png.width) does not match expected $ExpectedWidth" }
    if ($ExpectedHeight -gt 0 -and $png.height -ne $ExpectedHeight) { throw "PNG height $($png.height) does not match expected $ExpectedHeight" }
    return $png
}

function Copy-CaptureEvidence {
    param(
        [Parameter(Mandatory = $true)]$Asset,
        [Parameter(Mandatory = $true)][string]$Name
    )
    $captureDir = Join-Path $script:RunRoot 'captures'
    [void](New-Item -ItemType Directory -Path $captureDir -Force)
    $safeName = ($Name -replace '[^A-Za-z0-9._-]', '-')
    $destination = Join-Path $captureDir ($safeName + '.png')
    Copy-Item -LiteralPath ([string]$Asset.tempPath) -Destination $destination -Force
    $sourceHash = (Get-FileHash -LiteralPath ([string]$Asset.tempPath) -Algorithm SHA256).Hash.ToLowerInvariant()
    $destinationHash = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($sourceHash -ne $destinationHash) { throw "capture evidence copy hash mismatch for $Name" }
    $sourcePath = [System.IO.Path]::GetFullPath([string]$Asset.tempPath)
    $tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath())
    if ($sourcePath.StartsWith($tempRoot, [System.StringComparison]::OrdinalIgnoreCase) -and (Split-Path -Leaf $sourcePath) -match '^capture-.*\.png$') {
        try { [System.IO.File]::Delete($sourcePath) }
        catch { $script:CaptureTempFailures.Add("$sourcePath : $($_.Exception.Message)") }
    }
    Add-Artifact -Kind 'capture' -Path $destination -Details @{ assetId = [string]$Asset.assetId; source = [string]$Name }
    return $destination
}

function Test-InteractiveDesktop {
    if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
        return [pscustomobject]@{ interactive = $false; reason = 'not running on Windows' }
    }
    if (-not [System.Environment]::UserInteractive) {
        return [pscustomobject]@{ interactive = $false; reason = 'Environment.UserInteractive is false' }
    }
    try {
        $sessionId = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
        if ($sessionId -eq 0) {
            return [pscustomobject]@{ interactive = $false; reason = 'session 0 does not expose an interactive desktop' }
        }
    } catch {
        return [pscustomobject]@{ interactive = $false; reason = "cannot query Windows session: $($_.Exception.Message)" }
    }
    $explorer = Get-Process -Name explorer -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $explorer) {
        return [pscustomobject]@{ interactive = $false; reason = 'explorer.exe is not running; desktop/clipboard interaction is unavailable' }
    }
    return [pscustomobject]@{ interactive = $true; reason = 'interactive Windows desktop detected' }
}

function Start-SmokeWindow {
    $powershellExe = Join-Path $PSHOME 'powershell.exe'
    if (-not (Test-Path -LiteralPath $powershellExe -PathType Leaf)) {
        $powershellExe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    }
    if (-not (Test-Path -LiteralPath $powershellExe -PathType Leaf)) {
        throw 'Windows PowerShell executable not found for the smoke-window helper'
    }

    $title = 'Kite Capture Smoke ' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $helperLines = @(
        'Add-Type -AssemblyName System.Windows.Forms',
        'Add-Type -AssemblyName System.Drawing',
        '[System.Windows.Forms.Application]::EnableVisualStyles()',
        '$form = New-Object System.Windows.Forms.Form',
        '$form.Text = [Environment]::GetEnvironmentVariable("KITE_SMOKE_WINDOW_TITLE")',
        '$form.StartPosition = [System.Windows.Forms.FormStartPosition]::CenterScreen',
        '$form.Width = 520',
        '$form.Height = 360',
        '$form.BackColor = [System.Drawing.Color]::White',
        '$label = New-Object System.Windows.Forms.Label',
        '$label.Text = "Kite Windows Capture Smoke"',
        '$label.AutoSize = $true',
        '$label.Location = New-Object System.Drawing.Point(24, 24)',
        '$form.Controls.Add($label)',
        '$timer = New-Object System.Windows.Forms.Timer',
        '$timer.Interval = 45000',
        '$timer.Add_Tick({ $form.Close() })',
        '$timer.Start()',
        '[System.Windows.Forms.Application]::Run($form)'
    )
    $helperScript = $helperLines -join "`r`n"
    $encoded = [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($helperScript))

    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = $powershellExe
    $startInfo.Arguments = "-NoProfile -STA -EncodedCommand $encoded"
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.WindowStyle = [System.Diagnostics.ProcessWindowStyle]::Hidden
    $startInfo.EnvironmentVariables['KITE_SMOKE_WINDOW_TITLE'] = $title
    $process = [System.Diagnostics.Process]::Start($startInfo)
    Start-Sleep -Milliseconds 1200
    return [pscustomobject]@{ process = $process; title = $title }
}

function Stop-SmokeWindow {
    if ($null -eq $script:SmokeWindow) { return }
    $process = $script:SmokeWindow.process
    if ($null -ne $process -and -not $process.HasExited) {
        try { [void]$process.CloseMainWindow() } catch { }
        try {
            if (-not $process.WaitForExit(3000)) {
                $process.Kill()
                [void]$process.WaitForExit(3000)
            }
        } catch { }
    }
    if ($null -ne $process) { $process.Dispose() }
    $script:SmokeWindow = $null
}

function Remove-SmokeTempRoot {
    param([Parameter(Mandatory = $true)][string]$Path)
    $fullPath = [System.IO.Path]::GetFullPath($Path)
    $tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath())
    $leaf = Split-Path -Leaf $fullPath
    $withinTemp = $fullPath.StartsWith($tempRoot, [System.StringComparison]::OrdinalIgnoreCase)
    $ownedName = $leaf -like 'kite-windows-capture-smoke-*'
    if (-not $withinTemp -or -not $ownedName) { throw "refusing to remove non-smoke temp path: $fullPath" }
    Remove-Item -LiteralPath $fullPath -Recurse -Force
}

function New-DocumentForAsset {
    param([Parameter(Mandatory = $true)]$Asset)
    return [ordered]@{
        schemaVersion = 1
        assetId = [string]$Asset.assetId
        baseWidth = [int]$Asset.width
        baseHeight = [int]$Asset.height
        operations = @()
    }
}

$startedAt = (Get-Date).ToUniversalTime()
$dryRun = [bool]$WhatIfPreference
$oldHistoryPathPresent = Test-Path Env:\KITE_CAPTURE_HISTORY_PATH
$oldHistoryPath = if ($oldHistoryPathPresent) { $env:KITE_CAPTURE_HISTORY_PATH } else { $null }

try {
    if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
        Add-Check -Id 'preflight.windows' -Status 'FAIL' -IssueId '#272' -Platform 'Windows' -Summary 'This smoke entry point requires Windows.'
    } else {
        Add-Check -Id 'preflight.windows' -Status 'PASS' -IssueId '#272' -Platform 'Windows' -Summary 'Windows host detected.' -Details @{ version = [System.Environment]::OSVersion.VersionString; sessionId = [System.Diagnostics.Process]::GetCurrentProcess().SessionId }
    }

    if ([string]::IsNullOrWhiteSpace($KiteCli)) {
        $KiteCli = Join-Path $script:InvocationDirectory 'target\debug\kite-cli.exe'
    }
    if (-not (Test-Path -LiteralPath $KiteCli -PathType Leaf)) {
        Add-Check -Id 'preflight.cli' -Status 'FAIL' -IssueId '#263' -Platform 'Windows' -Summary "kite-cli not found: $KiteCli"
    } else {
        $script:KiteCliPath = (Resolve-Path -LiteralPath $KiteCli).Path
        Add-Check -Id 'preflight.cli' -Status 'PASS' -IssueId '#263' -Platform 'Windows' -Summary "kite-cli found: $($script:KiteCliPath)" -Details @{ path = $script:KiteCliPath; bytes = (Get-Item -LiteralPath $script:KiteCliPath).Length }
    }

    if ($dryRun) {
        foreach ($planned in @(
            @('capture.sources', '#265', 'Enumerate display/window sources'),
            @('capture.image.display', '#265', 'Capture and validate display PNG'),
            @('capture.image.region', '#265', 'Capture and validate region PNG'),
            @('capture.image.window', '#265', 'Capture and validate window PNG'),
            @('output.save', '#264', 'Save annotated PNG and verify history recording'),
            @('capture.history.inspect', '#264', 'Read isolated history and verify saved artifact'),
            @('ocr.recognize', '#270', 'Invoke local OCR and accept a structured result or error'),
            @('output.copy', '#270', 'Copy image to clipboard on an interactive desktop'),
            @('cleanup', '#272', 'Clean the temporary run directory')
        )) {
            Add-Check -Id $planned[0] -Status 'SKIP' -IssueId $planned[1] -Platform 'Windows' -Summary ('WhatIf: ' + $planned[2])
        }
        $script:Cleanup.reason = 'WhatIf: no files or capabilities were touched'
    } elseif ($null -eq $script:KiteCliPath) {
        Add-Check -Id 'execution' -Status 'SKIP' -IssueId '#272' -Platform 'Windows' -Summary 'Capability checks were not started because preflight failed.'
    } else {
        if ([string]::IsNullOrWhiteSpace($OutputDir)) {
            $script:RunRoot = Join-Path ([System.IO.Path]::GetTempPath()) ('kite-windows-capture-smoke-' + [guid]::NewGuid().ToString('N'))
            $script:OwnsTempRoot = $true
        } else {
            $outputParent = [System.IO.Path]::GetFullPath($OutputDir)
            if (-not (Test-Path -LiteralPath $outputParent -PathType Container)) {
                [void](New-Item -ItemType Directory -Path $outputParent -Force)
            }
            $script:RunRoot = Join-Path $outputParent ('run-' + (Get-Date).ToUniversalTime().ToString('yyyyMMddTHHmmssfffZ') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
            [void](New-Item -ItemType Directory -Path $script:RunRoot -Force)
        }
        $script:HistoryPath = Join-Path $script:RunRoot 'history\history.json'
        [void](New-Item -ItemType Directory -Path (Split-Path -Parent $script:HistoryPath) -Force)
        $env:KITE_CAPTURE_HISTORY_PATH = $script:HistoryPath

        $desktop = Test-InteractiveDesktop
        $smokeWindow = $null
        if ($desktop.interactive) {
            try {
                $smokeWindow = Start-SmokeWindow
                $script:SmokeWindow = $smokeWindow
                Add-Check -Id 'window.helper' -Status 'PASS' -IssueId '#265' -Platform 'Windows' -Summary 'Started a deterministic smoke-owned window.' -Details @{ title = $smokeWindow.title; pid = $smokeWindow.process.Id }
            } catch {
                Add-Check -Id 'window.helper' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary 'Smoke-owned window could not be started; window capture may use an existing source.' -Details @{ error = $_.Exception.Message }
            }
        } else {
            Add-Check -Id 'window.helper' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary ('Smoke-owned window skipped: ' + $desktop.reason)
        }

        $registryResponse = Invoke-KiteCliProcess -Arguments @('list-tools', '--compact') -ProcessTimeoutMs ([Math]::Min($TimeoutSeconds * 1000, 60000))
        $requiredCapabilities = @('capture.sources', 'capture.image', 'output.save', 'output.copy', 'capture.history', 'capture.history.inspect', 'ocr.recognize', 'ocr.languages')
        if (-not $registryResponse.success -or $null -eq $registryResponse.json) {
            $errorInfo = Get-CoreError -Response $registryResponse
            Add-Check -Id 'preflight.registry' -Status 'FAIL' -IssueId '#263' -Platform 'Windows' -Summary 'list-tools did not return a valid registry snapshot.' -Details $errorInfo
        } else {
            $names = @($registryResponse.json | ForEach-Object { [string]$_.name })
            $missing = @($requiredCapabilities | Where-Object { $names -notcontains $_ })
            if ($missing.Count -gt 0) {
                Add-Check -Id 'preflight.registry' -Status 'FAIL' -IssueId '#263' -Platform 'Windows' -Summary ('kite-cli is stale or incomplete; missing: ' + ($missing -join ', ')) -Details @{ required = $requiredCapabilities; found = $names }
            } else {
                Add-Check -Id 'preflight.registry' -Status 'PASS' -IssueId '#263' -Platform 'Windows' -Summary 'Required capture, history, output, and OCR capabilities are registered.' -Details @{ capabilityCount = $names.Count }
            }
        }

        if ($script:HadFailure) {
            Add-Check -Id 'execution' -Status 'SKIP' -IssueId '#272' -Platform 'Windows' -Summary 'Capability checks were not started because preflight failed.'
        } else {
            $sourcesResponse = Invoke-Capability -Capability 'capture.sources' -Arguments @{ includeThumbnails = $false } -ReadOnly
            $displaySources = @()
            $windowSources = @()
            if (-not $sourcesResponse.success) {
                $errorInfo = Get-CoreError -Response $sourcesResponse
                Add-Check -Id 'capture.sources' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'capture.sources failed.' -Details $errorInfo
            } else {
                $sources = @($sourcesResponse.json.data.sources)
                $displaySources = @($sources | Where-Object { $_.kind -eq 'display' -and $null -ne $_.displayBounds -and [double]$_.displayBounds.width -gt 0 -and [double]$_.displayBounds.height -gt 0 })
                $windowSources = @($sources | Where-Object { $_.kind -eq 'window' -and $null -ne $_.displayBounds -and [double]$_.displayBounds.width -gt 0 -and [double]$_.displayBounds.height -gt 0 })
                if ($displaySources.Count -eq 0) {
                    Add-Check -Id 'capture.sources' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'capture.sources returned no usable display.' -Details @{ sourceCount = $sources.Count; windowCount = $windowSources.Count }
                } elseif ($desktop.interactive -and $windowSources.Count -eq 0) {
                    Add-Check -Id 'capture.sources' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'capture.sources returned displays but no window source on an interactive desktop.' -Details @{ sourceCount = $sources.Count; displayCount = $displaySources.Count }
                } else {
                    Add-Check -Id 'capture.sources' -Status 'PASS' -IssueId '#265' -Platform 'Windows' -Summary ("Enumerated $($displaySources.Count) display(s) and $($windowSources.Count) window(s).") -Details @{ displayCount = $displaySources.Count; windowCount = $windowSources.Count; firstDisplay = $displaySources[0].id }
                }
            }

            $regionEvidence = $null
            if ($displaySources.Count -gt 0) {
                $display = $displaySources | Select-Object -First 1
                $displayWidth = [int]$display.displayBounds.width
                $displayHeight = [int]$display.displayBounds.height

                $displayResponse = Invoke-Capability -Capability 'capture.image' -Arguments @{ sourceId = [string]$display.id; includeCursor = $false }
                if (-not $displayResponse.success) {
                    $errorInfo = Get-CoreError -Response $displayResponse
                    Add-Check -Id 'capture.image.display' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Display capture failed.' -Details $errorInfo
                } else {
                    try {
                        $asset = $displayResponse.json.data.asset
                        $png = Assert-CaptureAssetPng -Asset $asset -ExpectedWidth $displayWidth -ExpectedHeight $displayHeight
                        $path = Copy-CaptureEvidence -Asset $asset -Name 'display'
                        Add-Check -Id 'capture.image.display' -Status 'PASS' -IssueId '#265' -Platform 'Windows' -Summary "Display PNG decoded at $($png.width)x$($png.height)." -Details @{ sourceId = [string]$display.id; path = $path; sha256 = $png.sha256 }
                    } catch {
                        Add-Check -Id 'capture.image.display' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Display capture did not produce a valid PNG.' -Details @{ error = $_.Exception.Message }
                    }
                }

                $regionWidth = [Math]::Min(320, $displayWidth)
                $regionHeight = [Math]::Min(200, $displayHeight)
                $regionX = [Math]::Min(10, [Math]::Max(0, $displayWidth - $regionWidth))
                $regionY = [Math]::Min(10, [Math]::Max(0, $displayHeight - $regionHeight))
                $regionResponse = Invoke-Capability -Capability 'capture.image' -Arguments @{ sourceId = [string]$display.id; region = @{ x = $regionX; y = $regionY; width = $regionWidth; height = $regionHeight }; includeCursor = $false }
                if (-not $regionResponse.success) {
                    $errorInfo = Get-CoreError -Response $regionResponse
                    Add-Check -Id 'capture.image.region' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Region capture failed.' -Details $errorInfo
                } else {
                    try {
                        $asset = $regionResponse.json.data.asset
                        $png = Assert-CaptureAssetPng -Asset $asset -ExpectedWidth $regionWidth -ExpectedHeight $regionHeight
                        $path = Copy-CaptureEvidence -Asset $asset -Name 'region'
                        $regionEvidence = [pscustomobject]@{ asset = $asset; path = $path; width = $png.width; height = $png.height; sha256 = $png.sha256 }
                        Add-Check -Id 'capture.image.region' -Status 'PASS' -IssueId '#265' -Platform 'Windows' -Summary "Region PNG decoded at $($png.width)x$($png.height)." -Details @{ sourceId = [string]$display.id; region = @{ x = $regionX; y = $regionY; width = $regionWidth; height = $regionHeight }; path = $path; sha256 = $png.sha256 }
                    } catch {
                        Add-Check -Id 'capture.image.region' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Region capture did not produce a valid PNG.' -Details @{ error = $_.Exception.Message }
                    }
                }
            } else {
                Add-Check -Id 'capture.image.display' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary 'No usable display source.'
                Add-Check -Id 'capture.image.region' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary 'No usable display source.'
            }

            $windowChoice = $null
            if ($null -ne $smokeWindow) {
                $windowChoice = $windowSources | Where-Object { $_.name -eq $smokeWindow.title } | Select-Object -First 1
                if ($null -eq $windowChoice) {
                    Start-Sleep -Milliseconds 700
                    $refresh = Invoke-Capability -Capability 'capture.sources' -Arguments @{ includeThumbnails = $false } -ReadOnly
                    if ($refresh.success) {
                        $windowSources = @($refresh.json.data.sources | Where-Object { $_.kind -eq 'window' -and $null -ne $_.displayBounds })
                        $windowChoice = $windowSources | Where-Object { $_.name -eq $smokeWindow.title } | Select-Object -First 1
                    }
                }
            }
            if ($null -eq $windowChoice -and $windowSources.Count -gt 0) {
                $windowChoice = $windowSources | Select-Object -First 1
            }

            if ($null -eq $windowChoice) {
                Add-Check -Id 'capture.image.window' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary 'No window source available for capture.'
            } else {
                $windowResponse = Invoke-Capability -Capability 'capture.image' -Arguments @{ sourceId = [string]$windowChoice.id; includeCursor = $false }
                if (-not $windowResponse.success) {
                    $errorInfo = Get-CoreError -Response $windowResponse
                    if ($errorInfo.code -in @('protected_content', 'capture_permission_denied', 'capture_source_not_found')) {
                        Add-Check -Id 'capture.image.window' -Status 'SKIP' -IssueId '#265' -Platform 'Windows' -Summary "Window capture skipped after structured error '$($errorInfo.code)'." -Details @{ sourceId = [string]$windowChoice.id; code = $errorInfo.code; kind = $errorInfo.kind }
                    } else {
                        Add-Check -Id 'capture.image.window' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Window capture failed.' -Details $errorInfo
                    }
                } else {
                    try {
                        $asset = $windowResponse.json.data.asset
                        $png = Assert-CaptureAssetPng -Asset $asset
                        $path = Copy-CaptureEvidence -Asset $asset -Name 'window'
                        $expectedWidth = [int]$windowChoice.displayBounds.width
                        $expectedHeight = [int]$windowChoice.displayBounds.height
                        Add-Check -Id 'capture.image.window' -Status 'PASS' -IssueId '#265' -Platform 'Windows' -Summary "Window PNG decoded at $($png.width)x$($png.height)." -Details @{ sourceId = [string]$windowChoice.id; name = [string]$windowChoice.name; expectedBounds = "${expectedWidth}x${expectedHeight}"; path = $path; sha256 = $png.sha256 }
                    } catch {
                        Add-Check -Id 'capture.image.window' -Status 'FAIL' -IssueId '#265' -Platform 'Windows' -Summary 'Window capture did not produce a valid PNG.' -Details @{ error = $_.Exception.Message }
                    }
                }
            }

            if ($null -eq $regionEvidence) {
                Add-Check -Id 'output.save' -Status 'SKIP' -IssueId '#264' -Platform 'Windows' -Summary 'No region capture asset available for save/history verification.'
                Add-Check -Id 'capture.history.inspect' -Status 'SKIP' -IssueId '#264' -Platform 'Windows' -Summary 'No saved output available for history verification.'
            } else {
                $historyInitResponse = Invoke-Capability -Capability 'capture.history' -Confirm -Arguments @{
                    action = 'save'
                    path = $script:HistoryPath
                    history = @{
                        schemaVersion = 1
                        config = @{ maxEntries = 20; maxTotalBytes = 20971520; maxAgeMs = 86400000; enabled = $true }
                        entries = @()
                    }
                }
                if (-not $historyInitResponse.success) {
                    $errorInfo = Get-CoreError -Response $historyInitResponse
                    Add-Check -Id 'output.save' -Status 'FAIL' -IssueId '#264' -Platform 'Windows' -Summary 'Isolated history store could not be initialized.' -Details $errorInfo
                } else {
                    $outputDirectory = Join-Path $script:RunRoot 'outputs'
                    [void](New-Item -ItemType Directory -Path $outputDirectory -Force)
                    $saveResponse = Invoke-Capability -Capability 'output.save' -Arguments @{
                        assetPath = [string]$regionEvidence.path
                        document = (New-DocumentForAsset -Asset $regionEvidence.asset)
                        format = 'png'
                        destination = @{ kind = 'directory'; path = $outputDirectory }
                        fileName = 'capture-smoke-saved.png'
                        conflictPolicy = 'error'
                    }
                    if (-not $saveResponse.success) {
                        $errorInfo = Get-CoreError -Response $saveResponse
                        Add-Check -Id 'output.save' -Status 'FAIL' -IssueId '#264' -Platform 'Windows' -Summary 'output.save failed.' -Details $errorInfo
                    } else {
                        try {
                            $artifact = $saveResponse.json.data.artifact
                            $png = Get-PngInfo -Path ([string]$artifact.path)
                            if ($png.width -ne [int]$artifact.width -or $png.height -ne [int]$artifact.height) { throw 'saved artifact dimensions do not match its PNG' }
                            if ($saveResponse.json.data.historyRecorded -ne $true) { throw 'output.save reported historyRecorded=false' }
                            Add-Artifact -Kind 'output' -Path ([string]$artifact.path) -Details @{ width = $png.width; height = $png.height }
                            Add-Check -Id 'output.save' -Status 'PASS' -IssueId '#264' -Platform 'Windows' -Summary "Saved PNG at $($png.width)x$($png.height) and recorded it in isolated history." -Details @{ path = [string]$artifact.path; historyRecorded = $true; sha256 = $png.sha256 }
                        } catch {
                            Add-Check -Id 'output.save' -Status 'FAIL' -IssueId '#264' -Platform 'Windows' -Summary 'output.save returned an invalid artifact or history result.' -Details @{ error = $_.Exception.Message }
                        }

                        $historyResponse = Invoke-Capability -Capability 'capture.history.inspect' -ReadOnly -Arguments @{ action = 'load'; path = $script:HistoryPath }
                        if (-not $historyResponse.success) {
                            $errorInfo = Get-CoreError -Response $historyResponse
                            Add-Check -Id 'capture.history.inspect' -Status 'FAIL' -IssueId '#264' -Platform 'Windows' -Summary 'capture.history.inspect failed.' -Details $errorInfo
                        } else {
                            try {
                                $entries = @($historyResponse.json.data.history.entries)
                                $entry = $entries | Where-Object { [string]$_.entryId -eq [string]$regionEvidence.asset.assetId } | Select-Object -First 1
                                if ($null -eq $entry) { throw 'saved capture asset is absent from history' }
                                $outputPaths = @($entry.outputPaths | ForEach-Object { [System.IO.Path]::GetFullPath([string]$_) })
                                $expectedPath = [System.IO.Path]::GetFullPath([string]$saveResponse.json.data.artifact.path)
                                if (-not ($outputPaths | Where-Object { $_ -ieq $expectedPath })) { throw 'history entry does not reference the saved artifact' }
                                if ($historyResponse.json.data.changed -ne $false) { throw 'capture.history.inspect changed=true; inspect must be read-only' }
                                Add-Check -Id 'capture.history.inspect' -Status 'PASS' -IssueId '#264' -Platform 'Windows' -Summary 'Read-only history inspection found the saved artifact.' -Details @{ historyPath = [string]$historyResponse.json.data.path; entryCount = $entries.Count; entryId = [string]$entry.entryId; outputPath = $expectedPath }
                            } catch {
                                Add-Check -Id 'capture.history.inspect' -Status 'FAIL' -IssueId '#264' -Platform 'Windows' -Summary 'History did not contain the expected saved artifact.' -Details @{ error = $_.Exception.Message }
                            }
                        }
                    }
                }
            }

            if ($null -eq $regionEvidence) {
                Add-Check -Id 'ocr.recognize' -Status 'SKIP' -IssueId '#270' -Platform 'Windows' -Summary 'No capture asset available for local OCR.'
            } else {
                $ocrLanguages = $null
                $languageResponse = Invoke-Capability -Capability 'ocr.languages' -ReadOnly
                if ($languageResponse.success) {
                    $ocrLanguages = @($languageResponse.json.data.languages)
                }
                $ocrResponse = Invoke-Capability -Capability 'ocr.recognize' -ReadOnly -Arguments @{ assetPath = [string]$regionEvidence.path; languages = @() }
                if ($ocrResponse.success) {
                    try {
                        $ocr = $ocrResponse.json.data
                        if ($ocr.localOnly -ne $true) { throw 'OCR result did not assert localOnly=true' }
                        foreach ($field in @('text', 'lines', 'regions', 'confidence', 'language')) {
                            if ($null -eq $ocr.PSObject.Properties[$field]) { throw "OCR result is missing $field" }
                        }
                        Add-Check -Id 'ocr.recognize' -Status 'PASS' -IssueId '#270' -Platform 'Windows' -Summary ("Local OCR returned a structured result with $(@($ocr.lines).Count) line(s).") -Details @{ outcome = 'result'; localOnly = $true; language = [string]$ocr.language; languageCount = if ($null -eq $ocrLanguages) { $null } else { $ocrLanguages.Count }; textLength = ([string]$ocr.text).Length }
                    } catch {
                        Add-Check -Id 'ocr.recognize' -Status 'FAIL' -IssueId '#270' -Platform 'Windows' -Summary 'Local OCR returned a malformed result.' -Details @{ error = $_.Exception.Message }
                    }
                } else {
                    $errorInfo = Get-CoreError -Response $ocrResponse
                    $structuredCodes = @('ocr_engine_unavailable', 'ocr_language_unsupported', 'ocr_permission_denied', 'ocr_recognition_failed', 'ocr_image_stream_failed', 'unsupported_platform_backend')
                    if (-not [string]::IsNullOrWhiteSpace($errorInfo.code) -and $structuredCodes -contains $errorInfo.code) {
                        Add-Check -Id 'ocr.recognize' -Status 'PASS' -IssueId '#270' -Platform 'Windows' -Summary "Local OCR executed and returned structured error '$($errorInfo.code)'." -Details @{ outcome = 'structured_error'; code = $errorInfo.code; kind = $errorInfo.kind; message = $errorInfo.message }
                    } else {
                        Add-Check -Id 'ocr.recognize' -Status 'FAIL' -IssueId '#270' -Platform 'Windows' -Summary 'Local OCR failed without a recognized structured error.' -Details $errorInfo
                    }
                }
            }

            if (-not $desktop.interactive) {
                Add-Check -Id 'output.copy' -Status 'SKIP' -IssueId '#270' -Platform 'Windows' -Summary ('Clipboard path skipped: ' + $desktop.reason)
            } elseif ($null -eq $regionEvidence) {
                Add-Check -Id 'output.copy' -Status 'SKIP' -IssueId '#270' -Platform 'Windows' -Summary 'No capture asset available for clipboard verification.'
            } else {
                $copyResponse = $null
                for ($attempt = 1; $attempt -le 2; $attempt++) {
                    $copyResponse = Invoke-Capability -Capability 'output.copy' -Arguments @{ assetPath = [string]$regionEvidence.path; format = 'png' }
                    if ($copyResponse.success) { break }
                    Start-Sleep -Milliseconds 300
                }
                if (-not $copyResponse.success) {
                    $errorInfo = Get-CoreError -Response $copyResponse
                    Add-Check -Id 'output.copy' -Status 'FAIL' -IssueId '#270' -Platform 'Windows' -Summary 'Interactive clipboard image copy failed.' -Details @{ code = $errorInfo.code; kind = $errorInfo.kind; message = $errorInfo.message }
                } else {
                    try {
                        if ($copyResponse.json.data.copied -ne $true) { throw 'output.copy returned copied=false' }
                        $mimeType = [string]$copyResponse.json.data.mimeType
                        if ([string]::IsNullOrWhiteSpace($mimeType)) { throw 'output.copy returned no MIME type' }
                        Add-Check -Id 'output.copy' -Status 'PASS' -IssueId '#270' -Platform 'Windows' -Summary "Clipboard image copy completed with MIME '$mimeType'." -Details @{ mimeType = $mimeType; copied = $true; clipboardModified = $true }
                    } catch {
                        Add-Check -Id 'output.copy' -Status 'FAIL' -IssueId '#270' -Platform 'Windows' -Summary 'Clipboard copy returned an invalid result.' -Details @{ error = $_.Exception.Message }
                    }
                }
            }
        }
    }
}
catch {
    Add-Check -Id 'internal' -Status 'FAIL' -IssueId '#272' -Platform 'Windows' -Summary 'The smoke script hit an unexpected internal error.' -Details @{ error = $_.Exception.Message; stack = $_.ScriptStackTrace }
}
finally {
    try { Stop-SmokeWindow } catch { }
    if ($oldHistoryPathPresent) {
        $env:KITE_CAPTURE_HISTORY_PATH = $oldHistoryPath
    } else {
        Remove-Item Env:\KITE_CAPTURE_HISTORY_PATH -ErrorAction SilentlyContinue
    }

    $cleanupFailed = $false
    $cleanupDetails = $null
    if ($null -ne $script:RunRoot) {
        $script:Cleanup.attempted = $true
        $script:Cleanup.path = $script:RunRoot
        if ($script:OwnsTempRoot -and -not $KeepArtifacts) {
            try {
                Remove-SmokeTempRoot -Path $script:RunRoot
                $script:Cleanup.performed = $true
                $script:Cleanup.reason = 'temporary run directory removed'
            } catch {
                $cleanupFailed = $true
                $script:Cleanup.reason = "temporary cleanup failed: $($_.Exception.Message)"
                $cleanupDetails = @{ path = $script:RunRoot; error = $_.Exception.Message }
            }
        } else {
            $script:Cleanup.retained = $true
            $script:Cleanup.reason = if ($KeepArtifacts) { 'KeepArtifacts requested' } else { 'OutputDir evidence is retained' }
        }
    } else {
        $script:Cleanup.reason = 'no run directory was created'
    }

    if ($script:CaptureTempFailures.Count -gt 0) {
        $cleanupFailed = $true
        $captureFailures = @($script:CaptureTempFailures | ForEach-Object { $_ })
        if ($null -eq $cleanupDetails) {
            $cleanupDetails = @{}
        }
        $cleanupDetails['captureTempFailures'] = $captureFailures
        $script:Cleanup.reason = $script:Cleanup.reason + '; one or more Kite capture temp files could not be removed'
    }

    if (-not $dryRun) {
        if ($cleanupFailed) {
            Add-Check -Id 'cleanup' -Status 'FAIL' -IssueId '#272' -Platform 'Windows' -Summary 'Smoke temporary files could not be fully removed.' -Details $cleanupDetails
        } elseif ($null -ne $script:RunRoot -and $script:OwnsTempRoot -and -not $KeepArtifacts) {
            Add-Check -Id 'cleanup' -Status 'PASS' -IssueId '#272' -Platform 'Windows' -Summary 'Temporary run directory and captured temp files were removed.' -Details @{ path = $script:Cleanup.path }
        } else {
            Add-Check -Id 'cleanup' -Status 'SKIP' -IssueId '#272' -Platform 'Windows' -Summary ('Artifacts retained intentionally: ' + $script:Cleanup.reason)
        }
    }
}

$checksArray = @($script:Checks | ForEach-Object { $_ })
$passCount = @($checksArray | Where-Object { $_.status -eq 'PASS' }).Count
$skipCount = @($checksArray | Where-Object { $_.status -eq 'SKIP' }).Count
$failCount = @($checksArray | Where-Object { $_.status -eq 'FAIL' }).Count
$overallStatus = if ($failCount -gt 0) { 'FAIL' } elseif ($dryRun) { 'SKIP' } else { 'PASS' }
$finishedAt = (Get-Date).ToUniversalTime()
$result = [ordered]@{
    schemaVersion = 1
    tool = 'windows-capture-smoke'
    generatedAtUtc = $finishedAt.ToString('o')
    startedAtUtc = $startedAt.ToString('o')
    dryRun = $dryRun
    evidenceLabel = $EvidenceLabel
    status = $overallStatus
    platform = 'windows'
    kiteCli = $script:KiteCliPath
    runRoot = $script:RunRoot
    historyPath = $script:HistoryPath
    summary = [ordered]@{ pass = $passCount; skip = $skipCount; fail = $failCount; total = $checksArray.Count }
    checks = $checksArray
    artifacts = @($script:Artifacts | ForEach-Object { $_ })
    cleanup = $script:Cleanup
}

if ($Json) {
    $result | ConvertTo-Json -Depth 20
} else {
    Write-Host ''
    Write-Host ('Kite Windows Capture Smoke: ' + $overallStatus)
    Write-Host ('PASS={0} SKIP={1} FAIL={2}' -f $passCount, $skipCount, $failCount)
    foreach ($check in $checksArray) {
        $prefix = switch ($check.status) { 'PASS' { '[PASS]' } 'SKIP' { '[SKIP]' } default { '[FAIL]' } }
        Write-Host ('{0} {1} ({2}) - {3}' -f $prefix, $check.id, $check.issueId, $check.summary)
        if ($null -ne $check.details -and $check.status -eq 'FAIL') {
            Write-Host ('       ' + ($check.details | ConvertTo-Json -Compress -Depth 10))
        }
    }
    if ($null -ne $script:RunRoot) {
        Write-Host ('Run root: ' + $script:RunRoot)
        Write-Host ('Cleanup: ' + $script:Cleanup.reason)
    }
    Write-Host ''
}

if ($overallStatus -eq 'FAIL') { exit 1 }
exit 0
