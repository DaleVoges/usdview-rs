# Builds usdview-rs against a stock OpenUSD and copies it into one folder that
# runs on any Windows machine (on Houdini's USD when Houdini is installed):
#   dist\usdview-rs\
#     usdview-rs.exe, usdview-rs-app.exe   (double-click usdview-rs.exe)
#     usdview-rs-app-houdini.exe           (the same viewer on Houdini's USD; the launcher
#                                           picks it when that Houdini is installed)
#     resources\                           (the default dome light's HDRI)
#     renderers.json                       (Arnold here; Karma/HtoA restart on Houdini's USD)
#     usd\                                 (OpenUSD: bin, lib, plugin, libraries)
#     arnold-usd\                          (Arnold's Hydra plugin, if built)
# Arnold's SDK itself (ai.dll, licensing) stays where it is installed: set its
# folder in renderers.json or in File > Settings.
#
# The shipped renderers.json starts from config\renderers.local.json when there
# is one (a site's own paths, not in git), else from config\renderers.json.
#
#   .\package.ps1 [-UsdRoot C:\dev\usd\26.05] [-ArnoldUsd C:\dev\usd\arnold-usd-install-26] [-ArnoldSdk <folder>] [-ConfigFile <renderers.json>] [-Out dist\usdview-rs]
param(
    [string]$UsdRoot = "C:\dev\usd\26.05",
    [string]$ArnoldUsd = "C:\dev\usd\arnold-usd-install-26",
    [string]$ArnoldSdk = "",
    [string]$ConfigFile = "",
    [string]$Out = "$PSScriptRoot\dist\usdview-rs"
)
if (-not (Test-Path "$UsdRoot\include\pxr\pxr.h")) { throw "No OpenUSD at $UsdRoot (see README: Building OpenUSD)." }

# Built into its own target folder so the Houdini build in target\ stays usable.
$env:USD_ROOT = $UsdRoot
Remove-Item Env:PYTHON_ROOT -ErrorAction SilentlyContinue
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target-usd"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$UsdRoot\bin;$UsdRoot\lib;$env:PATH"
cargo build --release -p usdview-rs -p usdview-rs-launcher
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
# Set after cargo: Windows PowerShell treats its progress output as errors.
$ErrorActionPreference = "Stop"

if (Test-Path $Out) { Remove-Item $Out -Recurse -Force }
New-Item -ItemType Directory -Force $Out | Out-Null
Copy-Item "$env:CARGO_TARGET_DIR\release\usdview-rs.exe", "$env:CARGO_TARGET_DIR\release\usdview-rs-app.exe" $Out
# The default dome light's HDRI, shipped so the viewer never reads it off a share.
# Leave out the .rat/.tx caches renderers write next to the HDRI.
New-Item -ItemType Directory -Force "$Out\resources" | Out-Null
Copy-Item "$PSScriptRoot\resources\*" "$Out\resources" -Exclude *.rat, *.tx
# The Houdini build (target\), for renderers tied to Houdini's USD (Karma).
if (Test-Path "$PSScriptRoot\target\release\usdview-rs-app.exe") {
    Copy-Item "$PSScriptRoot\target\release\usdview-rs-app.exe" "$Out\usdview-rs-app-houdini.exe"
    # The USD version it was built for: the launcher runs on Houdini's USD
    # only when the installed Houdini has the same one.
    $buildHfs = if ($env:HFS) { $env:HFS } else { "C:\Program Files\Side Effects Software\Houdini 22.0.508" }
    $pxr = Select-String -Path "$buildHfs\toolkit\include\pxr\pxr.h" -Pattern "^#define PXR_VERSION (\d+)" | ForEach-Object { $_.Matches[0].Groups[1].Value }
    [IO.File]::WriteAllText("$Out\usdview-rs-app-houdini.usd-version", "$pxr")
} else {
    Write-Warning "No Houdini build in target\release: Karma won't be offered. Build it with .\run.ps1 first."
}

# USD finds its plugins (lib\usd\*\plugInfo.json) relative to its DLLs, so the
# install is copied whole, minus what only building needs.
$usd = "$Out\usd"
robocopy $UsdRoot $usd /E /NFL /NDL /NJH /NJS /NP /XD include cmake share pkgconfig /XF *.lib *.pdb *.exp | Out-Null
if ($LASTEXITCODE -ge 8) { throw "copying $UsdRoot failed" }

# The shipped config: everything, each marked with the USD it needs. Karma
# and HtoA need Houdini's USD: choosing them restarts on the Houdini build.
if (-not $ConfigFile) {
    $ConfigFile = if (Test-Path "$PSScriptRoot\config\renderers.local.json") { "$PSScriptRoot\config\renderers.local.json" } else { "$PSScriptRoot\config\renderers.json" }
}
"Renderer config: $ConfigFile"
$config = Get-Content $ConfigFile -Raw | ConvertFrom-Json
if ($ArnoldSdk) { $config.vars | Add-Member -Force NoteProperty ARNOLD_SDK $ArnoldSdk }
$config.vars | Add-Member -Force NoteProperty ARNOLD_USD_ROOT '${APP_DIR}/arnold-usd'
if (Test-Path "$ArnoldUsd\plugin") {
    robocopy $ArnoldUsd "$Out\arnold-usd" /E /NFL /NDL /NJH /NJS /NP /XD include /XF *.lib *.pdb | Out-Null
} else {
    $config.renderers = @($config.renderers | Where-Object { $_.usd -ne "bundled" })
}
# No BOM: the JSON reader refuses one.
[IO.File]::WriteAllText("$Out\renderers.json", ($config | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding $false))
"Packaged into $Out ($([int]((Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB)) MB)"
