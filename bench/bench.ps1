# Measures promptpad on Windows: start-up time, idle memory and size.
# Usage: pwsh bench/bench.ps1 [-Pp path\to\promptpad.exe] [-Runs 30]
# The published comparison with the earlier Node.js version is in results-windows.json.
param(
  [string]$Pp = "promptpad.exe",
  [int]$Runs = 30
)
$ErrorActionPreference = "Stop"
$tmp = Join-Path $env:TEMP ("pp-bench-" + [guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
$env:PROMPTPAD_HOME = $tmp

function Time-Command([scriptblock]$cmd) {
  & $cmd | Out-Null   # warm-up
  $ms = @()
  for ($i = 0; $i -lt $Runs; $i++) { $ms += (Measure-Command { & $cmd | Out-Null }).TotalMilliseconds }
  $sorted = $ms | Sort-Object
  [pscustomobject]@{ median = [math]::Round($sorted[[int]($Runs / 2)], 1); min = [math]::Round($sorted[0], 1) }
}

# Idle memory of the full-screen editor, a few seconds after start.
function Idle-Memory([string]$exe, [string]$argList) {
  $p = Start-Process conhost.exe -ArgumentList "$exe $argList" -PassThru
  Start-Sleep -Seconds 3
  $name = [IO.Path]::GetFileNameWithoutExtension($exe)
  $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | Where-Object { $_.Name -like "$name*" } | Select-Object -First 1
  $mb = [math]::Round((Get-Process -Id $child.ProcessId).WorkingSet64 / 1MB, 1)
  Stop-Process -Id $child.ProcessId -Force; Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
  $mb
}

$ppPath = (Get-Command $Pp).Source
$r = [ordered]@{}
$r.rust_version = Time-Command { & $ppPath --version }
$r.rust_agents  = Time-Command { & $ppPath agents }
$r.rust_memory_mb = Idle-Memory $ppPath ""
$r.rust_size_mb = [math]::Round((Get-Item $ppPath).Length / 1MB, 2)

Remove-Item -Recurse -Force $tmp
$r | ConvertTo-Json
