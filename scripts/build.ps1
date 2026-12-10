# Tests and packages the Fliks plugin into dist/aniworld.requests-<version>.fkplugin.
# Packaging uses the Fliks SDK packager, which needs Linux or macOS (on Windows: WSL or the
# GitHub release workflow).
param(
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$projectRoot = Split-Path -Parent $PSScriptRoot
$versionInfo = Get-Content -LiteralPath (Join-Path $projectRoot "version.json") -Raw -Encoding UTF8 | ConvertFrom-Json
$releaseVersion = [string]$versionInfo.version
if ($releaseVersion -notmatch '^\d+\.\d+\.\d+$') {
    throw "version.json contains an invalid semantic version"
}

Push-Location $projectRoot
try {
    if (-not $SkipTests) {
        cargo test -p aniworld-requests
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed with exit code $LASTEXITCODE" }
        node --test (Get-ChildItem -Path "plugin/web/tests" -Filter "*.test.cjs").FullName
        if ($LASTEXITCODE -ne 0) { throw "web tests failed with exit code $LASTEXITCODE" }
    }

    $dist = Join-Path $projectRoot "dist"
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    cargo xtask package plugin --out $dist
    if ($LASTEXITCODE -ne 0) { throw "cargo xtask package failed with exit code $LASTEXITCODE" }

    $archive = Get-ChildItem -LiteralPath $dist -Filter "*.fkplugin" | Where-Object { $_.Name -like "*$releaseVersion*" } | Select-Object -First 1
    if (-not $archive) { throw "No .fkplugin for $releaseVersion in dist" }
    $loader = Join-Path $dist "aniworld-docker-$releaseVersion.zip"
    if (Test-Path -LiteralPath $loader) { Remove-Item -LiteralPath $loader -Force }
    Compress-Archive -Path (Join-Path $projectRoot "docker/*") -DestinationPath $loader -CompressionLevel Optimal

    $checksums = @($archive.FullName, $loader) | ForEach-Object {
        $hash = Get-FileHash -LiteralPath $_ -Algorithm SHA256
        "$($hash.Hash.ToLowerInvariant())  $([IO.Path]::GetFileName($_))"
    }
    Set-Content -LiteralPath (Join-Path $dist "SHA256SUMS.txt") -Value $checksums -Encoding UTF8
    Write-Output "Built $($archive.Name) and $([IO.Path]::GetFileName($loader))"
}
finally {
    Pop-Location
}
