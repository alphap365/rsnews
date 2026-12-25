# CLI smoke tour (PowerShell, Windows). Needs internet for live commands.
# Usage: pwsh -File examples/cli.ps1
$ErrorActionPreference = "Continue"
$Bin = if (Test-Path "$PSScriptRoot\..\target\debug\rsnews.exe") { "$PSScriptRoot\..\target\debug\rsnews.exe" }
       elseif (Test-Path "$PSScriptRoot\..\target\release\rsnews.exe") { "$PSScriptRoot\..\target\release\rsnews.exe" }
       else { throw "build first: cargo build (see README)" }

Write-Host "== version =="; & $Bin --version
Write-Host "`n== fetch (live, json) =="; & $Bin fetch --category tech --limit 2 --format json | Select-Object -First 12
Write-Host "`n== search (live) =="; & $Bin search "artificial intelligence" --limit 2
Write-Host "`n== extract (live) =="; & $Bin extract https://example.com
Write-Host "`n== summarize (live) =="; & $Bin summarize https://example.com --sentences 1
Write-Host "`n== export round-trip (offline) =="
$tmp = Join-Path $env:TEMP "rsnews-cli-demo"; New-Item -ItemType Directory -Force $tmp | Out-Null
'{"articles":[{"title":"Demo Story","url":"https://x/1","source":"Wire","description":"A demo."}]}' | Set-Content "$tmp\in.json"
& $Bin export "$tmp\in.json" --md "$tmp\out.md" --json "$tmp\out.json"
Get-Content "$tmp\out.md" -TotalCount 6
Write-Host "`nCLI tour done."
