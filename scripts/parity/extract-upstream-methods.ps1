param(
  [string]$UpstreamRepoPath = "..\\openclaw",
  [ValidateSet("base", "handlers")]
  [string]$Mode = "base",
  [string]$OutFile = ""
)

. (Join-Path $PSScriptRoot "write-parity-text.ps1")
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

# PowerShell accepts .\repo on Unix; native node and git treat that
# backslash as a literal character. Resolve before crossing that boundary.
$UpstreamRepoPath = (Resolve-Path -LiteralPath $UpstreamRepoPath -ErrorAction Stop).ProviderPath

function Extract-BaseMethods {
  param([string]$RepoPath)
  $methodsFile = Join-Path $RepoPath "src/gateway/server-methods-list.ts"
  if (-not (Test-Path -LiteralPath $methodsFile)) {
    throw "Upstream methods file not found: $methodsFile"
  }

  $lines = Get-Content -LiteralPath $methodsFile
  $start = $null
  for ($i = 0; $i -lt $lines.Length; $i++) {
    if ($lines[$i] -match '^const BASE_METHODS = \[$') {
      $start = $i + 1
      break
    }
  }
  if ($null -eq $start) {
    throw "Unable to locate BASE_METHODS in $methodsFile"
  }

  $methods = New-Object 'System.Collections.Generic.List[string]'
  for ($i = $start; $i -lt $lines.Length; $i++) {
    $line = $lines[$i]
    if ($line -match '^\];\s*$') {
      break
    }
    if ($line -match '^\s*"([^"]+)",\s*$') {
      $methods.Add($matches[1]) | Out-Null
    }
  }
  return $methods
}

function Extract-HandlerMethods {
  param([string]$RepoPath)
  $handlersDir = Join-Path $RepoPath "src/gateway/server-methods"
  if (-not (Test-Path -LiteralPath $handlersDir)) {
    throw "Upstream handlers directory not found: $handlersDir"
  }

  $files = Get-ChildItem -LiteralPath $handlersDir -File -Filter "*.ts" |
    Where-Object { $_.Name -notlike "*.test.ts" }

  $methods = New-Object 'System.Collections.Generic.HashSet[string]'
  $simpleMethods = @("agent", "connect", "health", "poll", "send", "status", "wake")
  foreach ($file in $files) {
    $lines = Get-Content -LiteralPath $file.FullName
    foreach ($line in $lines) {
      $candidate = $null
      if ($line -match '^\s*"([A-Za-z0-9_.-]+)"\s*:\s*(?:async\s*)?(?:\(|[A-Za-z_][A-Za-z0-9_]*)') {
        $candidate = $matches[1]
      } elseif ($line -match '^\s*([A-Za-z_][A-Za-z0-9_]*)\s*:\s*(?:async\s*)?(?:\(|[A-Za-z_][A-Za-z0-9_]*)') {
        $candidate = $matches[1]
      }
      if (-not $candidate) {
        continue
      }
      if ($candidate.Contains(".") -or $candidate.Contains("-") -or $simpleMethods -contains $candidate) {
        [void]$methods.Add($candidate)
      }
    }
  }

  return @($methods)
}

$registry = Join-Path $UpstreamRepoPath "src/gateway/methods/core-descriptors.ts"
if (Test-Path -LiteralPath $registry -PathType Leaf) {
  $script = Join-Path $PSScriptRoot "gateway-registry.mjs"
  $raw = & node $script $UpstreamRepoPath $Mode
  if ($LASTEXITCODE -ne 0) { throw "Unable to parse upstream core gateway descriptors" }
  $methods = @($raw | ConvertFrom-Json)
} else {
  # Legacy checkouts before the gateway descriptor migration.
  $methods = switch ($Mode) {
    "base" { Extract-BaseMethods -RepoPath $UpstreamRepoPath; break }
    "handlers" { Extract-HandlerMethods -RepoPath $UpstreamRepoPath; break }
    default { throw "Unsupported mode: $Mode" }
  }
}

if (@($methods).Count -eq 0) { throw "Upstream $Mode registry unexpectedly empty" }
$sorted = @($methods | Sort-Object -CaseSensitive -Unique)
$json = ConvertTo-Json -InputObject $sorted

if ($OutFile -and $OutFile.Trim().Length -gt 0) {
  $parent = Split-Path -Parent $OutFile
  if ($parent -and -not (Test-Path -LiteralPath $parent)) {
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
  }
  Write-ParityText -Path $OutFile -Text $json
}

Write-Output $json
