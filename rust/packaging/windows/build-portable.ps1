[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$BuildInstaller,
    [switch]$BuildMsi,
    [string]$Version = "",
    [string]$Arch = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RustRoot = (Resolve-Path (Join-Path $ScriptDir '..\..')).Path
$RepoRoot = (Resolve-Path (Join-Path $RustRoot '..')).Path

# Auto-detect host architecture (x64 or arm64) unless explicitly overridden via -Arch
if ([string]::IsNullOrWhiteSpace($Arch)) {
    $OsArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    $Arch = if ($OsArch -eq 'arm64') { 'arm64' } else { 'x64' }
} else {
    $Arch = $Arch.ToLowerInvariant()
}
$ArtifactArch = if ($Arch -eq 'arm64') { 'win-arm64' } else { 'win64' }
$WixArch = if ($Arch -eq 'arm64') { 'arm64' } else { 'x64' }
$DisplayArch = if ($Arch -eq 'arm64') { 'Windows ARM64' } else { 'Windows x64' }

# Parse workspace version from rust/Cargo.toml unless overridden via -Version
if ([string]::IsNullOrWhiteSpace($Version)) {
    $CargoToml = Get-Content (Join-Path $RustRoot 'Cargo.toml') -Raw
    $VersionMatch = [regex]::Match($CargoToml, '(?m)^\s*version\s*=\s*"([^"]+)"')
    $Version = if ($VersionMatch.Success) { $VersionMatch.Groups[1].Value } else { '0.7.0' }
} else {
    $Version = $Version.TrimStart('v', 'V')
}

Write-Host "==> Building Antigravity Usage Monitor v$Version ($DisplayArch)" -ForegroundColor Cyan

Push-Location $RustRoot
try {
    if (-not $SkipTests) {
        Write-Host "==> Running workspace tests..." -ForegroundColor Cyan
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) {
            throw "cargo test failed with exit code $LASTEXITCODE"
        }
    }

    Write-Host "==> Compiling release binary (pure Rust + GPUI)..." -ForegroundColor Cyan
    cargo build --release --bin antigravity-usage-monitor
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

$ExePath = Join-Path $RustRoot 'target\release\antigravity-usage-monitor.exe'
if (-not (Test-Path $ExePath)) {
    throw "Release binary not found at $ExePath"
}

$DistRoot = Join-Path $RustRoot 'dist'
$StageName = "AntigravityUsageMonitor-v$Version-$ArtifactArch-portable"
$StageDir = Join-Path $DistRoot $StageName
$ZipPath = Join-Path $DistRoot "$StageName.zip"
$ChecksumPath = Join-Path $DistRoot "SHA256SUMS-$ArtifactArch.txt"

New-Item -ItemType Directory -Force -Path $DistRoot | Out-Null
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item $ExePath (Join-Path $StageDir 'antigravity-usage-monitor.exe')

$LicensePath = Join-Path $RepoRoot 'LICENSE'
if (Test-Path $LicensePath) {
    Copy-Item $LicensePath (Join-Path $StageDir 'LICENSE')
}

$ReadmeText = @"
Antigravity Usage Monitor v$Version ($DisplayArch Portable)
==========================================================

纯 Rust + GPUI 原生跨平台桌面客户端（单文件便携版，零第三方运行时依赖）。

快速开始
--------
1. 直接双击 `antigravity-usage-monitor.exe` 启动。
2. 默认在 Windows 11 任务栏右侧显示双行额度停靠条、系统托盘图标与桌面悬浮胶囊。
3. 右键任务栏停靠条 / 托盘图标可打开“设置中心”、切换悬浮球/悬浮胶囊、或执行后台无感同步官方配额。

常用命令行参数
--------------
- `antigravity-usage-monitor.exe --open-panel`       启动并展开主面板
- `antigravity-usage-monitor.exe --open-settings`    启动并打开设置中心
- `antigravity-usage-monitor.exe --sync-quota-once`  执行一次静默官方配额同步并退出
- `antigravity-usage-monitor.exe --bar-json`         输出紧凑状态栏 JSON（供外部脚本使用）
- `antigravity-usage-monitor.exe --uninstall-bridge` 安全可逆卸载 agy CLI statusLine 桥接

数据与隐私说明
--------------
- 官方配额严格来自本机 `agy` CLI 官方 `statusLine` 快照，绝不伪造百分比。
- 本地统计仅只读解析本机元数据、token 与数值枚举，绝不读取对话正文、绝不抓包或调用未公开接口。
- 卸载或删除前可运行 `--uninstall-bridge` 自动还原原始 `settings.json`。
"@
Set-Content -Path (Join-Path $StageDir 'README-Windows.txt') -Value $ReadmeText -Encoding UTF8

Write-Host "==> Packaging portable ZIP: $ZipPath" -ForegroundColor Cyan
Compress-Archive -Path (Join-Path $StageDir '*') -DestinationPath $ZipPath -CompressionLevel Optimal

$ShaExe = (Get-FileHash -Path $ExePath -Algorithm SHA256).Hash.ToLowerInvariant()
$ShaZip = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$ChecksumLines = @(
    "$ShaZip  $StageName.zip"
    "$ShaExe  antigravity-usage-monitor.exe"
)

if ($BuildInstaller) {
    $Makensis = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if (-not $Makensis) {
        Write-Warning "makensis.exe not found on PATH; skipping NSIS installer build."
    } else {
        $NsiScript = Join-Path $ScriptDir 'installer.nsi'
        $InstallerOut = Join-Path $DistRoot "AntigravityUsageMonitor-v$Version-$ArtifactArch-setup.exe"
        Write-Host "==> Building NSIS per-user installer: $InstallerOut" -ForegroundColor Cyan
        & $Makensis.Source "/DAPP_VERSION=$Version" "/DEXE_PATH=$ExePath" "/DOUT_FILE=$InstallerOut" $NsiScript
        if ($LASTEXITCODE -ne 0) {
            throw "makensis failed with exit code $LASTEXITCODE"
        }
        $ShaSetup = (Get-FileHash -Path $InstallerOut -Algorithm SHA256).Hash.ToLowerInvariant()
        $ChecksumLines += "$ShaSetup  AntigravityUsageMonitor-v$Version-$ArtifactArch-setup.exe"
    }
}

if ($BuildMsi) {
    $Wix = Get-Command wix.exe -ErrorAction SilentlyContinue
    if (-not $Wix) {
        $DotnetWix = Join-Path $env:USERPROFILE '.dotnet\tools\wix.exe'
        if (Test-Path $DotnetWix) { $Wix = Get-Command $DotnetWix }
    }
    if (-not $Wix) {
        Write-Warning "wix.exe not found on PATH; skipping MSI installer build."
    } else {
        $WxsPath = Join-Path $ScriptDir 'installer.wxs'
        $IconPath = Join-Path $RustRoot 'crates\app\assets\app.ico'
        $MsiOut = Join-Path $DistRoot "AntigravityUsageMonitor-v$Version-$ArtifactArch.msi"
        $MsiNumericVersion = ($Version -split '[-+]')[0]
        Write-Host "==> Building Windows MSI per-user installer ($WixArch): $MsiOut" -ForegroundColor Cyan
        & $Wix.Source build -arch $WixArch -d "AppVersion=$MsiNumericVersion" -d "ExePath=$ExePath" -d "IconPath=$IconPath" -o $MsiOut $WxsPath
        if ($LASTEXITCODE -ne 0) {
            throw "wix build failed with exit code $LASTEXITCODE"
        }
        $ShaMsi = (Get-FileHash -Path $MsiOut -Algorithm SHA256).Hash.ToLowerInvariant()
        $ChecksumLines += "$ShaMsi  AntigravityUsageMonitor-v$Version-$ArtifactArch.msi"
    }
}

Set-Content -Path $ChecksumPath -Value ($ChecksumLines -join "`r`n") -Encoding Ascii

$ExeSizeMb = ((Get-Item $ExePath).Length / 1MB).ToString('F2')
$ZipSizeMb = ((Get-Item $ZipPath).Length / 1MB).ToString('F2')
Write-Host ""
Write-Host "Build succeeded!" -ForegroundColor Green
Write-Host "  Release EXE : $ExePath ($ExeSizeMb MB)"
Write-Host "  Portable ZIP: $ZipPath ($ZipSizeMb MB)"
Write-Host "  Checksums   : $ChecksumPath"
