Param(
    [string]$TargetDir = "target\release",
    [string]$OutDir = "dist\windows"
)

$ErrorActionPreference = "Stop"

$exeName = "videounbox.exe"
$sourceExe = Join-Path $TargetDir $exeName

if (!(Test-Path $sourceExe)) {
    throw "未找到 $sourceExe，请先在 Windows 上执行 cargo build --release"
}

$packageRoot = Join-Path $OutDir "VideoUnbox"
$zipPath = Join-Path $OutDir "VideoUnbox-windows-x64.zip"

if (Test-Path $packageRoot) {
    Remove-Item $packageRoot -Recurse -Force
}

if (Test-Path $zipPath) {
    Remove-Item $zipPath -Force
}

New-Item -ItemType Directory -Force -Path $packageRoot | Out-Null

Copy-Item $sourceExe (Join-Path $packageRoot "VideoUnbox.exe")

if (Test-Path "README.md") {
    Copy-Item "README.md" (Join-Path $packageRoot "README.md")
}

Compress-Archive -Path (Join-Path $packageRoot "*") -DestinationPath $zipPath

Write-Host "Windows 打包完成：$zipPath"
