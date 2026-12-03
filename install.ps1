[CmdletBinding()]
param(
    [string]$Version = 'latest',
    [string]$Repo = 'yebisu0529-ship-it/RustEndTask',
    [string]$InstallDir = '',
    [switch]$NoStartup,
    [switch]$NoPath,
    [switch]$NoStart,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$isJa = ([System.Globalization.CultureInfo]::CurrentUICulture.TwoLetterISOLanguageName -eq 'ja')
function Say([string]$En, [string]$Ja) {
    if ($isJa) { Write-Host $Ja } else { Write-Host $En }
}

$prevInstallDir = $env:RET_INSTALL_DIR
$tmpDir = $null

try {
    if (-not [string]::IsNullOrWhiteSpace($InstallDir)) {
        $env:RET_INSTALL_DIR = $InstallDir
    }

    $effectiveRoot = if (-not [string]::IsNullOrWhiteSpace($InstallDir)) {
        $InstallDir
    } else {
        Join-Path $env:LOCALAPPDATA 'RustEndTask'
    }

    if ($Uninstall) {
        $installedRet = Join-Path $effectiveRoot 'bin\ret.exe'
        if (Test-Path -LiteralPath $installedRet) {
            & $installedRet uninstall
            if ($LASTEXITCODE -ne 0) { throw "ret uninstall failed with exit code $LASTEXITCODE" }
            Say 'RustEndTask uninstalled.' 'RustEndTask をアンインストールしました。'
            return
        }
        throw "ret.exe not found at $installedRet"
    }

    $retExe = $null
    $scriptDir = if ($PSScriptRoot) { $PSScriptRoot } else { '' }
    if ($scriptDir) {
        $localRet = Join-Path $scriptDir 'ret.exe'
        $localHost = Join-Path $scriptDir 'ret-host.exe'
        if ((Test-Path -LiteralPath $localRet) -and (Test-Path -LiteralPath $localHost)) {
            $retExe = $localRet
        }
    }

    if (-not $retExe) {
        $apiUrl = if ($Version -eq 'latest') {
            "https://api.github.com/repos/$Repo/releases/latest"
        } else {
            $tag = if ($Version.StartsWith('v')) { $Version } else { "v$Version" }
            "https://api.github.com/repos/$Repo/releases/tags/$tag"
        }

        Say "Fetching RustEndTask release metadata ($Version)..." "RustEndTask のリリース情報を取得しています ($Version)..."
        $headers = @{ 'User-Agent' = 'RustEndTask-Installer' }
        $release = Invoke-RestMethod -Uri $apiUrl -Headers $headers

        $zipAsset = $release.assets | Where-Object { $_.name -like '*x86_64-pc-windows-msvc.zip' } | Select-Object -First 1
        $sumsAsset = $release.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
        if (-not $zipAsset) {
            throw "Release $($release.tag_name) does not contain a Windows x64 zip asset."
        }
        if (-not $sumsAsset) {
            throw "Release $($release.tag_name) does not contain SHA256SUMS.txt."
        }

        $tmpDir = Join-Path ([IO.Path]::GetTempPath()) ('rustendtask-' + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null

        $zipPath = Join-Path $tmpDir $zipAsset.name
        $sumsPath = Join-Path $tmpDir 'SHA256SUMS.txt'
        Say "Downloading $($zipAsset.name)..." "$($zipAsset.name) をダウンロードしています..."
        Invoke-WebRequest -Uri $zipAsset.browser_download_url -OutFile $zipPath -Headers $headers -UseBasicParsing
        Invoke-WebRequest -Uri $sumsAsset.browser_download_url -OutFile $sumsPath -Headers $headers -UseBasicParsing

        $expectedHash = $null
        foreach ($line in (Get-Content -LiteralPath $sumsPath)) {
            if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
                if ($Matches[2] -eq $zipAsset.name) {
                    $expectedHash = $Matches[1].ToLowerInvariant()
                    break
                }
            }
        }
        if (-not $expectedHash) {
            throw "SHA-256 entry for $($zipAsset.name) not found in SHA256SUMS.txt."
        }
        $actualHash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $expectedHash) {
            throw "SHA-256 mismatch for $($zipAsset.name): expected $expectedHash, got $actualHash"
        }
        Say "SHA-256 verified ($($release.tag_name))." "SHA-256 検証に成功しました ($($release.tag_name))。"

        $extractDir = Join-Path $tmpDir 'extracted'
        Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force

        $foundRet = Get-ChildItem -LiteralPath $extractDir -Filter 'ret.exe' -Recurse -File | Select-Object -First 1
        $foundHost = Get-ChildItem -LiteralPath $extractDir -Filter 'ret-host.exe' -Recurse -File | Select-Object -First 1
        if (-not $foundRet -or -not $foundHost) {
            throw 'Downloaded archive is missing ret.exe or ret-host.exe.'
        }
        if ($foundRet.DirectoryName -ne $foundHost.DirectoryName) {
            Copy-Item -LiteralPath $foundHost.FullName -Destination (Join-Path $foundRet.DirectoryName 'ret-host.exe') -Force
        }
        $retExe = $foundRet.FullName
    }

    $installArgs = @('install')
    if ($NoStartup) { $installArgs += '--no-startup' }
    if ($NoPath) { $installArgs += '--no-path' }
    if ($NoStart) { $installArgs += '--no-start' }

    & $retExe @installArgs
    if ($LASTEXITCODE -ne 0) {
        throw "ret install failed with exit code $LASTEXITCODE"
    }

    $binDir = Join-Path $effectiveRoot 'bin'
    if (-not $NoPath) {
        $parts = ($env:Path -split ';') | Where-Object { $_ }
        if ($parts -notcontains $binDir) {
            $env:Path = "$env:Path;$binDir"
        }
    }

    Say 'Done! Right-click any running app on your taskbar to use End task.' '完了しました！タスクバー上のアプリを右クリックすると「タスクを終了」がすぐ使えます。'
} finally {
    if ($null -eq $prevInstallDir) {
        Remove-Item Env:RET_INSTALL_DIR -ErrorAction SilentlyContinue
    } else {
        $env:RET_INSTALL_DIR = $prevInstallDir
    }
    if ($tmpDir -and (Test-Path -LiteralPath $tmpDir)) {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
