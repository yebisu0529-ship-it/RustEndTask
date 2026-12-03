[CmdletBinding()]
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $repoRoot
try {
    $cargoToml = Get-Content -LiteralPath (Join-Path $repoRoot 'Cargo.toml') -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $version = $Matches[1]
    } else {
        throw 'Could not parse workspace version from Cargo.toml'
    }

    if (-not $SkipBuild) {
        & cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }

    $releaseDir = Join-Path $repoRoot 'target\release'
    $retExe = Join-Path $releaseDir 'ret.exe'
    $hostExe = Join-Path $releaseDir 'ret-host.exe'
    if (-not (Test-Path -LiteralPath $retExe) -or -not (Test-Path -LiteralPath $hostExe)) {
        throw 'Missing release binaries ret.exe or ret-host.exe'
    }

    $distDir = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null

    $archiveName = "RustEndTask-v$version-x86_64-pc-windows-msvc.zip"
    $archivePath = Join-Path $distDir $archiveName
    $stageDir = Join-Path $distDir "stage-v$version"
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force
    }
    if (Test-Path -LiteralPath $archivePath) {
        Remove-Item -LiteralPath $archivePath -Force
    }

    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
    Copy-Item -LiteralPath $retExe -Destination $stageDir
    Copy-Item -LiteralPath $hostExe -Destination $stageDir
    Copy-Item -LiteralPath (Join-Path $repoRoot 'install.ps1') -Destination $stageDir
    Copy-Item -LiteralPath (Join-Path $repoRoot 'uninstall.ps1') -Destination $stageDir
    Copy-Item -LiteralPath (Join-Path $repoRoot 'LICENSE') -Destination $stageDir
    Copy-Item -LiteralPath (Join-Path $repoRoot 'README.md') -Destination $stageDir
    Copy-Item -LiteralPath (Join-Path $repoRoot 'README.ja.md') -Destination $stageDir

    Compress-Archive -Path (Join-Path $stageDir '*') -DestinationPath $archivePath -Force
    Remove-Item -LiteralPath $stageDir -Recurse -Force

    $hash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumsPath = Join-Path $distDir 'SHA256SUMS.txt'
    "$hash  $archiveName" | Set-Content -LiteralPath $sumsPath -Encoding ascii

    Write-Host "Packaged: $archivePath"
    Write-Host "Checksum: $sumsPath ($hash)"
} finally {
    Pop-Location
}
