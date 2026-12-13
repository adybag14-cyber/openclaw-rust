param(
  [string]$RustGatewayPath = "src/gateway.rs",
  [string]$UpstreamRepoPath = "..\\openclaw",
  [ValidateSet("base", "handlers", "both")]
  [string]$Surface = "both",
  [string]$OutDir = "parity/generated",
  [switch]$IncludeGeneratedAt
)

. (Join-Path $PSScriptRoot "write-parity-text.ps1")
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

# PowerShell accepts .\repo on Unix; native node and git treat that
# backslash as a literal character. Resolve before crossing that boundary.
$UpstreamRepoPath = (Resolve-Path -LiteralPath $UpstreamRepoPath -ErrorAction Stop).ProviderPath

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path

if (-not (Test-Path -LiteralPath $OutDir)) {
  New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
}

$rustOut = Join-Path $OutDir "rust-methods.json"
$upstreamBaseOut = Join-Path $OutDir "upstream-methods.base.json"
$upstreamHandlersOut = Join-Path $OutDir "upstream-methods.handlers.json"
$diffOut = Join-Path $OutDir "method-surface-diff.json"
$reportOut = Join-Path "parity" "method-surface-report.md"

& (Join-Path $scriptDir "extract-rust-methods.ps1") -RustGatewayPath $RustGatewayPath -OutFile $rustOut | Out-Null
if ($Surface -eq "base" -or $Surface -eq "both") {
  & (Join-Path $scriptDir "extract-upstream-methods.ps1") -UpstreamRepoPath $UpstreamRepoPath -Mode "base" -OutFile $upstreamBaseOut | Out-Null
}
if ($Surface -eq "handlers" -or $Surface -eq "both") {
  & (Join-Path $scriptDir "extract-upstream-methods.ps1") -UpstreamRepoPath $UpstreamRepoPath -Mode "handlers" -OutFile $upstreamHandlersOut | Out-Null
}

[string[]]$rustMethods = Get-Content -LiteralPath $rustOut -Raw | ConvertFrom-Json

function Compare-Surfaces {
  param(
    [string[]]$UpstreamMethods,
    [string[]]$RustMethods
  )
  $rustSet = New-Object 'System.Collections.Generic.HashSet[string]'
  foreach ($method in $RustMethods) {
    [void]$rustSet.Add([string]$method)
  }
  $upstreamSet = New-Object 'System.Collections.Generic.HashSet[string]'
  foreach ($method in $UpstreamMethods) {
    [void]$upstreamSet.Add([string]$method)
  }

  $intersection = New-Object 'System.Collections.Generic.List[string]'
  foreach ($method in $UpstreamMethods) {
    if ($rustSet.Contains([string]$method)) {
      $intersection.Add([string]$method) | Out-Null
    }
  }
  $missingInRust = New-Object 'System.Collections.Generic.List[string]'
  foreach ($method in $UpstreamMethods) {
    if (-not $rustSet.Contains([string]$method)) {
      $missingInRust.Add([string]$method) | Out-Null
    }
  }
  $rustOnly = New-Object 'System.Collections.Generic.List[string]'
  foreach ($method in $RustMethods) {
    if (-not $upstreamSet.Contains([string]$method)) {
      $rustOnly.Add([string]$method) | Out-Null
    }
  }

  $upstreamCount = @($UpstreamMethods).Count
  $intersectionCount = @($intersection).Count
  $coverage = if ($upstreamCount -eq 0) { 0.0 } else { [Math]::Round(($intersectionCount * 100.0) / $upstreamCount, 2) }

  return [ordered]@{
    upstreamCount = $upstreamCount
    rustCount = @($RustMethods).Count
    intersectionCount = $intersectionCount
    coveragePercent = $coverage
    missingInRust = @($missingInRust)
    rustOnly = @($rustOnly)
  }
}

$surfaces = [ordered]@{}
if ($Surface -in @("base", "both")) {
  [string[]]$upstreamBase = Get-Content -LiteralPath $upstreamBaseOut -Raw | ConvertFrom-Json
  $surfaces["base"] = Compare-Surfaces -UpstreamMethods $upstreamBase -RustMethods $rustMethods
}
if ($Surface -in @("handlers", "both")) {
  [string[]]$upstreamHandlers = Get-Content -LiteralPath $upstreamHandlersOut -Raw | ConvertFrom-Json
  $surfaces["handlers"] = Compare-Surfaces -UpstreamMethods $upstreamHandlers -RustMethods $rustMethods
}

$revision = $null
if (Test-Path -LiteralPath (Join-Path $UpstreamRepoPath ".git")) {
  $revision = (& git -C $UpstreamRepoPath rev-parse HEAD)
  if ($LASTEXITCODE -ne 0) { throw "Cannot resolve upstream revision" }
}
$result = [ordered]@{
  rustGatewayPath = $RustGatewayPath
  upstreamRevision = $revision
  rustCount = @($rustMethods).Count
  surfaces = $surfaces
}
if ($IncludeGeneratedAt) {
  $result["generatedAtUtc"] = [DateTime]::UtcNow.ToString("o")
}

Write-ParityText -Path $diffOut -Text ($result | ConvertTo-Json -Depth 5)

function Format-List {
  param([string[]]$Items)
  if (@($Items).Count -eq 0) {
    return "- _None_"
  }
  return (@($Items) | ForEach-Object { "- ``$_``" }) -join "`n"
}

$sections = New-Object 'System.Collections.Generic.List[string]'
foreach ($surfaceName in $surfaces.Keys) {
  $surfaceInfo = $surfaces[$surfaceName]
  $section = @"
## Surface: $surfaceName

- Upstream method count: $($surfaceInfo.upstreamCount)
- Rust method count: $($surfaceInfo.rustCount)
- Shared methods: $($surfaceInfo.intersectionCount)
- Coverage vs upstream: $($surfaceInfo.coveragePercent)%

### Missing In Rust

$(Format-List -Items @($surfaceInfo.missingInRust))

### Rust-only Methods

$(Format-List -Items @($surfaceInfo.rustOnly))
"@
  $sections.Add($section) | Out-Null
}

$report = @"
# RPC Method Surface Diff

Generated (UTC): $(if ($result.Contains("generatedAtUtc")) { $result.generatedAtUtc } else { "deterministic" })

## Summary

This is an exact method-name comparison, not behavioral parity. For current
registries, base is the advertised core list; handlers includes hidden and
centrally registered core methods. Runtime plugin additions are not counted.

- Upstream revision: $revision
- Rust method count: $($result.rustCount)
- Surfaces compared: $(@($surfaces.Keys).Count)

$($sections -join "`n`n")
"@

Write-ParityText -Path $reportOut -Text $report

Write-Output ($result | ConvertTo-Json -Depth 5)
