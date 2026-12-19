param(
    [string]$TargetDir = "",
    [switch]$SkipBuild
)

# Builds the GPUI Kit (Rust) version of DeskNest and assembles the portable
# package in dist\DeskNest plus dist\DeskNest-v<version>-win-portable.zip.

[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

Push-Location $Root
try {
    if (-not $SkipBuild) {
        $env:CARGO_TARGET_DIR = if ($TargetDir) { $TargetDir } else { Join-Path $Root "target" }
        cargo build --release -p desknest
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build 失败，退出码：$LASTEXITCODE"
        }
    }
    if (-not $env:CARGO_TARGET_DIR) {
        $env:CARGO_TARGET_DIR = if ($TargetDir) { $TargetDir } else { Join-Path $Root "target" }
    }
    $Exe = Join-Path $env:CARGO_TARGET_DIR "release\desknest.exe"
    if (-not (Test-Path -LiteralPath $Exe)) {
        throw "未找到构建产物：$Exe"
    }

    $Version = (Select-String -LiteralPath (Join-Path $Root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
    $Dist = Join-Path $Root "dist\DeskNest"
    if (Test-Path -LiteralPath $Dist) {
        Remove-Item -LiteralPath $Dist -Recurse -Force
    }
    New-Item -ItemType Directory -Path (Join-Path $Dist "assets") -Force | Out-Null
    Copy-Item -LiteralPath $Exe -Destination (Join-Path $Dist "DeskNest.exe") -Force
    Copy-Item -LiteralPath (Join-Path $Root "assets\icon.png") -Destination (Join-Path $Dist "assets\icon.png") -Force
    Copy-Item -LiteralPath (Join-Path $Root "assets\icon.ico") -Destination (Join-Path $Dist "assets\icon.ico") -Force
    Copy-Item -LiteralPath (Join-Path $Root "README.md") -Destination (Join-Path $Dist "README.md") -Force

    Get-ChildItem -LiteralPath (Join-Path $Root "dist") -Filter "DeskNest-v*-win-portable.zip" -ErrorAction SilentlyContinue |
        Remove-Item -Force
    $Zip = Join-Path $Root "dist\DeskNest-v$Version-win-portable.zip"
    Compress-Archive -Path $Dist -DestinationPath $Zip -CompressionLevel Optimal
    Write-Host "Portable package created: $Zip"
}
finally {
    Pop-Location
}
