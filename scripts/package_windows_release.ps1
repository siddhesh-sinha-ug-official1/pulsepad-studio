<#
.SYNOPSIS
Deterministic Windows x64 packager for PulsePad Studio (Portable .zip + Inno Setup .exe + SHA256SUMS.txt).
Used identically by local QA and GitHub Actions CI/Release workflows.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [string]$Version = "",
    [switch]$RequireInstaller,
    [switch]$SkipInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$releaseDir = Join-Path $repoRoot 'build\windows\x64\runner\Release'
if (-not (Test-Path (Join-Path $releaseDir 'pulsepad_studio.exe'))) {
    throw "Release binary missing at $releaseDir\pulsepad_studio.exe. Run 'flutter build windows --release' first."
}

if (-not $Version) {
    $pubspec = Get-Content -Path (Join-Path $repoRoot 'pubspec.yaml') -Raw
    if ($pubspec -match '(?m)^version:\s*(\d+\.\d+\.\d+)') {
        $Version = $Matches[1]
    } else {
        throw "Could not parse version from pubspec.yaml"
    }
}

if (-not $OutputDir) {
    $OutputDir = Join-Path $repoRoot 'build\release-artifacts'
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$OutputDir = (Resolve-Path $OutputDir).Path

# Isolated staging directory
$stageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("pulsepad-stage-" + [System.Guid]::NewGuid().ToString('N').Substring(0, 12))
$bundleDir = Join-Path $stageRoot 'PulsePad-Studio'
New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null

function Write-Utf8NoBom {
    param([string]$Path, [string]$Content)
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $enc)
}

function Find-Iscc {
    $cmd = Get-Command 'iscc.exe' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1
    if ($cmd -and (Test-Path $cmd)) { return $cmd }
    $roots = @(
        ${env:ProgramFiles(x86)},
        $env:ProgramFiles,
        $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs' } else { $null })
    ) | Where-Object { $_ }
    foreach ($root in $roots) {
        $c = Join-Path $root 'Inno Setup 6\ISCC.exe'
        if (Test-Path $c) { return $c }
    }
    return $null
}

try {
    # 1. Stage runtime files explicitly (excluding *.pdb, *.lib, *.exp)
    Get-ChildItem -Path $releaseDir | Where-Object {
        $_.PSIsContainer -or ($_.Extension.ToLowerInvariant() -notin @('.pdb', '.lib', '.exp', '.ilk'))
    } | ForEach-Object {
        Copy-Item -Path $_.FullName -Destination $bundleDir -Recurse -Force
    }

    # 2. Bundle legal files & offline Quick Start README.txt
    Copy-Item -Path (Join-Path $repoRoot 'LICENSE') -Destination $bundleDir -Force
    Copy-Item -Path (Join-Path $repoRoot 'NOTICE') -Destination $bundleDir -Force
    Copy-Item -Path (Join-Path $repoRoot 'THIRD_PARTY_NOTICES.md') -Destination $bundleDir -Force

    $readmeTxt = @"
PulsePad Studio v$Version (Windows x64)
==================================================

Quick Start
-----------
1. If you downloaded the Portable .zip, extract ALL files into a normal folder
   (for example: C:\Users\<You>\Apps\PulsePadStudio) before running.
   Do NOT launch pulsepad_studio.exe directly from inside the .zip preview.
2. Double-click pulsepad_studio.exe to launch.
   (For screen-reader UI Automation support, launch with: pulsepad_studio.exe --enable-accessibility)
3. Connect a Sony DualSense / DualSense Edge, DualShock 4, or Xbox controller
   over Bluetooth or USB.

Prerequisites & SmartScreen
---------------------------
- Windows 10 or Windows 11 (x64).
- Microsoft Visual C++ Redistributable (x64) — already installed on most gaming PCs;
  if Windows reports VCRUNTIME140.dll or MSVCP140.dll missing, install:
  https://aka.ms/vs/17/release/vc_redist.x64.exe
- Unsigned binary note: Windows SmartScreen may prompt on first run. Verify SHA256SUMS.txt
  from the official GitHub Release, then select "More info -> Run anyway".

Optional WHQL Drivers & Built-In Component Manager
--------------------------------------------------
- Native Passthrough (NativeOnly) works with ZERO extra drivers.
- Open Devices & System -> Components, Drivers & Updates inside PulsePad Studio
  to inspect installed versions, check for updates on demand, install/update/uninstall
  WHQL ViGEmBus or HidHide safely, or self-update PulsePad Studio in place.
- Emergency Recovery: If a crash ever leaves a controller hidden from games, open
  HidHide Configuration Client -> Devices -> uncheck your controller and reconnect it.

Settings, Diagnostics & Uninstall
---------------------------------
- User profiles are saved in: %LOCALAPPDATA%\PulsePadStudio\profiles.json
- Local crash log (if a fault ever occurs): %LOCALAPPDATA%\PulsePadStudio\last_crash.log (review for personal paths/MACs before sharing)
- Diagnostic CLI: .\pulsepad-hil.exe probe, .\pulsepad-hil.exe components, .\pulsepad-hil.exe driver-probe, and .\pulsepad-hil.exe lighting-verify
- Uninstall: Use Devices & System -> Components, Drivers & Updates -> Uninstall App (Installed mode),
  Windows Settings -> Apps (Installer), or delete this folder (Portable).
  To remove saved profiles too, delete %LOCALAPPDATA%\PulsePadStudio.

Project, License & Contact
--------------------------
https://github.com/siddhesh-sinha-ug-official1/pulsepad-studio
Dual-licensed under GNU AGPL-3.0 (see LICENSE and NOTICE) or a separate Commercial License.
Commercial / collaboration inquiries: siddhesh.sinha.ug.official1@gmail.com
See THIRD_PARTY_NOTICES.md in this folder for third-party dependency attributions.
"@
    Write-Utf8NoBom -Path (Join-Path $bundleDir 'README.txt') -Content ($readmeTxt -replace "`r`n", "`n" -replace "`n", "`r`n")

    # 3. Verify staged runtime manifest before archiving
    $requiredRelPaths = @(
        'pulsepad_studio.exe',
        'pulsepad_engine.dll',
        'pulsepad-hil.exe',
        'flutter_windows.dll',
        'data\icudtl.dat',
        'data\app.so',
        'data\flutter_assets\assets\icon\pulsepad_icon.png',
        'LICENSE',
        'NOTICE',
        'THIRD_PARTY_NOTICES.md',
        'README.txt'
    )
    foreach ($rel in $requiredRelPaths) {
        $full = Join-Path $bundleDir $rel
        if (-not (Test-Path $full)) {
            throw "Missing required staged runtime file: $rel"
        }
    }
    $straySymbols = @(Get-ChildItem -Path $bundleDir -Recurse -File -Include '*.pdb', '*.lib', '*.exp', '*.ilk')
    if ($straySymbols.Count -gt 0) {
        throw "Found stray debug/link artifacts in bundle: $($straySymbols.Name -join ', ')"
    }

    # 4. Build Portable Zip
    $zipName = 'PulsePad-Studio-Windows-x64.zip'
    $zipPath = Join-Path $OutputDir $zipName
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    Compress-Archive -Path (Join-Path $bundleDir '*') -DestinationPath $zipPath -CompressionLevel Optimal -Force
    Write-Output "Created Portable Zip: $zipPath"

    $emittedFiles = @($zipPath)

    # 5. Build Per-User Inno Setup Installer (.exe) if available / required
    $setupName = 'PulsePad-Studio-Windows-x64-Setup.exe'
    $setupPath = Join-Path $OutputDir $setupName
    if (Test-Path $setupPath) { Remove-Item -Force $setupPath }

    if (-not $SkipInstaller) {
        $iscc = Find-Iscc
        if (-not $iscc -and $RequireInstaller) {
            throw "Inno Setup 6 (ISCC.exe) is required (-RequireInstaller) but was not found."
        }
        if ($iscc) {
            Write-Output "Compiling Windows Installer via $iscc (Version=$Version)..."
            $issFile = Join-Path $repoRoot 'scripts\windows_installer.iss'
            & $iscc "/DAppVersion=$Version" "/DStageDir=$bundleDir" "/DOutputDir=$OutputDir" "/DOutputBaseName=PulsePad-Studio-Windows-x64-Setup" $issFile
            if ($LASTEXITCODE -ne 0) {
                throw "ISCC.exe failed with exit code $LASTEXITCODE"
            }
            if (-not (Test-Path $setupPath)) {
                throw "Expected installer was not produced at $setupPath"
            }
            Write-Output "Created Windows Installer: $setupPath"
            $emittedFiles += $setupPath
        } else {
            Write-Output "Inno Setup 6 (ISCC.exe) not installed locally; skipping Setup.exe (portable zip built)."
        }
    }

    # 6. Write BOM-free SHA256SUMS.txt covering ONLY emitted artifacts
    $sumLines = @()
    foreach ($file in $emittedFiles) {
        $hash = (Get-FileHash -Path $file -Algorithm SHA256).Hash.ToLowerInvariant()
        $leaf = Split-Path -Path $file -Leaf
        $sumLines += "$hash  $leaf"
    }
    $sumsPath = Join-Path $OutputDir 'SHA256SUMS.txt'
    Write-Utf8NoBom -Path $sumsPath -Content (($sumLines -join "`n") + "`n")
    Write-Output "Wrote $sumsPath`:"
    Get-Content $sumsPath | ForEach-Object { Write-Output "  $_" }

    # 7. Hermetic stripped-PATH extraction & smoke verification on the Portable Zip
    $verifyDir = Join-Path $stageRoot 'verify-extract'
    Expand-Archive -Path $zipPath -DestinationPath $verifyDir -Force
    foreach ($rel in $requiredRelPaths) {
        if (-not (Test-Path (Join-Path $verifyDir $rel))) {
            throw "Extracted portable zip missing required file: $rel"
        }
    }

    # Verify SHA256SUMS.txt matches actual files on disk
    foreach ($line in (Get-Content -Path $sumsPath)) {
        if (-not $line.Trim()) { continue }
        $parts = $line -split '\s+', 2
        $expected = $parts[0].ToLowerInvariant()
        $target = Join-Path $OutputDir $parts[1]
        $actual = (Get-FileHash -Path $target -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "SHA256 mismatch for $($parts[1]): expected $expected, got $actual"
        }
    }

    # Stripped-PATH execution of extracted pulsepad-hil.exe (--help, probe, and components)
    foreach ($hilArgs in @('--help', 'probe', 'components')) {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = Join-Path $verifyDir 'pulsepad-hil.exe'
        $psi.Arguments = $hilArgs
        $psi.WorkingDirectory = $verifyDir
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.EnvironmentVariables.Clear()
        $psi.EnvironmentVariables['SYSTEMROOT'] = $env:SYSTEMROOT
        $psi.EnvironmentVariables['WINDIR'] = $env:WINDIR
        $psi.EnvironmentVariables['PATH'] = "$env:SYSTEMROOT\System32;$env:SYSTEMROOT"
        $proc = [System.Diagnostics.Process]::Start($psi)
        try {
            $outTask = $proc.StandardOutput.ReadToEndAsync()
            $errTask = $proc.StandardError.ReadToEndAsync()
            if (-not $proc.WaitForExit(15000)) {
                try { $proc.Kill() } catch {}
                throw "pulsepad-hil.exe $hilArgs timed out in stripped-PATH smoke test"
            }
            $stdout = $outTask.GetAwaiter().GetResult()
            $stderr = $errTask.GetAwaiter().GetResult()
            if ($proc.ExitCode -ne 0) {
                throw "pulsepad-hil.exe $hilArgs exited with $($proc.ExitCode): $stderr"
            }
            $majorMinor = if ($Version -match '^(\d+\.\d+)') { [regex]::Escape($Matches[1]) } else { throw "Invalid version format: $Version" }
            if ($hilArgs -eq '--help' -and $stdout -notmatch "v$majorMinor") {
                throw "pulsepad-hil.exe --help did not report v$majorMinor banner: $stdout"
            }
            if ($hilArgs -eq 'probe' -and $stdout -notmatch "PulsePad Studio v$majorMinor(?:\.\d+)? Hardware") {
                throw "pulsepad-hil.exe probe did not report v$majorMinor header: $stdout"
            }
            if ($hilArgs -eq 'components' -and $stdout -notmatch "Offline Component Inventory") {
                throw "pulsepad-hil.exe components did not report Offline Component Inventory: $stdout"
            }
        } finally {
            $proc.Dispose()
        }
    }
    Write-Output "Hermetic Portable Zip smoke check PASSED (stripped PATH, manifest, SHA256, HIL v$Version)."
} finally {
    if (Test-Path $stageRoot) {
        Remove-Item -Recurse -Force $stageRoot -ErrorAction SilentlyContinue
    }
}
