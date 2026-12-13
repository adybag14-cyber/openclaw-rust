# Canonical UTF-8/LF output independent of host OS and shell defaults.
function Write-ParityText {
  param([string]$Path, [string]$Text)
  $resolved = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
  $lf = [string][char]10
  $value = $Text.Replace([string][char]13, "").TrimEnd([char]10) + $lf
  [IO.File]::WriteAllText($resolved, $value, [Text.UTF8Encoding]::new($false))
}
