param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version
)

$ErrorActionPreference = "Stop"
$projectRoot = Split-Path -Parent $PSScriptRoot
$utf8 = New-Object System.Text.UTF8Encoding($false)

$versionFile = Join-Path $projectRoot "version.json"
[IO.File]::WriteAllText($versionFile, "{`n  `"version`": `"$Version`"`n}`n", $utf8)

$cargoFile = Join-Path $projectRoot "plugin/Cargo.toml"
$cargo = [IO.File]::ReadAllText($cargoFile)
$updated = [regex]::Replace($cargo, '(?m)^version = "\d+\.\d+\.\d+"', "version = `"$Version`"", 1)
[IO.File]::WriteAllText($cargoFile, $updated, $utf8)

$appFile = Join-Path $projectRoot "plugin/web/app.js"
$app = [IO.File]::ReadAllText($appFile)
$app = [regex]::Replace($app, "export const version = '\d+\.\d+\.\d+';", "export const version = '$Version';")
[IO.File]::WriteAllText($appFile, $app, $utf8)

Write-Output "Version set to $Version (version.json, plugin/Cargo.toml, plugin/web/app.js). Run cargo build once to update Cargo.lock."
