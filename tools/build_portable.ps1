param(
    [string]$Python = ""
)

[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = [Console]::OutputEncoding
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
if (-not $Python) {
    $Python = Join-Path $Root ".venv\Scripts\python.exe"
}
if (-not (Test-Path -LiteralPath $Python)) {
    throw "未找到 Python 环境：$Python"
}

Push-Location $Root
try {
    & $Python -m PyInstaller `
        --noconfirm `
        --clean `
        --windowed `
        --name DeskNest `
        --icon (Join-Path $Root "assets\icon.ico") `
        --paths (Join-Path $Root "src") `
        --add-data ((Join-Path $Root "assets") + ";assets") `
        (Join-Path $Root "run.py")
    if ($LASTEXITCODE -ne 0) {
        throw "PyInstaller 构建失败，退出码：$LASTEXITCODE"
    }

    $Dist = Join-Path $Root "dist\DeskNest"
    Copy-Item -LiteralPath (Join-Path $Root "README.md") -Destination (Join-Path $Dist "README.md") -Force
    $Zip = Join-Path $Root "dist\DeskNest-v1.0.0-win-portable.zip"
    if (Test-Path -LiteralPath $Zip) {
        Remove-Item -LiteralPath $Zip -Force
    }
    Compress-Archive -Path $Dist -DestinationPath $Zip -CompressionLevel Optimal
    Write-Host "Portable package created: $Zip"
}
finally {
    Pop-Location
}
