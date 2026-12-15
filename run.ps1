# Builds (if needed) and runs usdview-rs.
#   .\run.ps1 path\to\asset.usd [--viewer] [--renderer Arnold] [--select /prim/path]
# Set $env:HFS (or USD_ROOT) before building to use another USD install.
param([Parameter(ValueFromRemainingArguments = $true)] $Rest)

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo build --release -p usdview-rs -p usdview-rs-launcher
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& "$PSScriptRoot\target\release\usdview-rs.exe" @Rest
