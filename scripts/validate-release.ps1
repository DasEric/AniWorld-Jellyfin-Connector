param(
    [Parameter(Mandatory = $true)]
    [string]$Tag
)

$ErrorActionPreference = "Stop"
$projectRoot = Split-Path -Parent $PSScriptRoot
$version = [string](Get-Content -LiteralPath (Join-Path $projectRoot "version.json") -Raw -Encoding UTF8 | ConvertFrom-Json).version
$expectedTag = "v$version"
if ($Tag -ne $expectedTag) {
    throw "Release tag '$Tag' does not match $expectedTag from version.json"
}

$cargo = Get-Content -LiteralPath (Join-Path $projectRoot "plugin/Cargo.toml") -Raw -Encoding UTF8
if ($cargo -notmatch ('(?m)^version = "' + [regex]::Escape($version) + '"')) {
    throw "plugin/Cargo.toml does not carry version $version"
}

$app = Get-Content -LiteralPath (Join-Path $projectRoot "plugin/web/app.js") -Raw -Encoding UTF8
if ($app -notmatch ("export const version = '" + [regex]::Escape($version) + "';")) {
    throw "plugin/web/app.js does not carry version $version"
}

$changelog = Get-Content -LiteralPath (Join-Path $projectRoot "CHANGELOG.md") -Raw -Encoding UTF8
if ($changelog -notmatch ('(?m)^## ' + [regex]::Escape($version) + '\s*$')) {
    throw "CHANGELOG.md has no entry for $version"
}

Write-Output "Release metadata is consistent for $expectedTag"
