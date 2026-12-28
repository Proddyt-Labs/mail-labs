# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Starts the built Windows program on the sample mailbox and says how its start ended, on a computer
# that may have only Windows' software graphics (a CI runner):
#
#   packaging/ci/window-start.ps1 -Exe target/i686-pc-windows-msvc/release/mailcraft.exe -Expect window
#
#   window   the window opens, draws (it answers `ui.screenshot`) and stays open
#   refused  no graphics system works: MailCraft says so in a message, and exits with code 1 once
#            that is closed
#
# A panic, or any other end, fails. For a throwaway computer: it opens windows and presses Enter.
param(
  [Parameter(Mandatory)] [string] $Exe,
  [ValidateSet('window', 'refused')] [string] $Expect = 'window',
  [int] $Port = 7993
)
$ErrorActionPreference = 'Stop'

$Exe = (Resolve-Path $Exe).Path
$said = Join-Path ([IO.Path]::GetTempPath()) "window-start-$PID-$Port.txt"
$shot = Join-Path ([IO.Path]::GetTempPath()) "window-start-$PID-$Port.png"
$env:MAILCRAFT_NO_PREFS = '1' # (Everything it logs goes to standard error, and it keeps nothing.)

function Get-Said { if (Test-Path $said) { @(Get-Content $said) } else { @() } }

# One request to the window's control port: its answer, or nothing while there is none.
function Send-Request([string] $method, [hashtable] $params) {
  $key = Join-Path $env:APPDATA "MailCraft\control-key.local-$Port"
  if (-not (Test-Path $key)) { return $null }
  $client = [Net.Sockets.TcpClient]::new()
  try {
    $client.ReceiveTimeout = 10000
    $client.Connect('127.0.0.1', $Port)
    $stream = $client.GetStream()
    $line = @{ id = 1; key = (Get-Content -Raw $key).Trim(); method = $method; params = $params } | ConvertTo-Json -Compress -Depth 5
    $bytes = [Text.Encoding]::UTF8.GetBytes("$line`n")
    $stream.Write($bytes, 0, $bytes.Length)
    return [IO.StreamReader]::new($stream).ReadLine() | ConvertFrom-Json
  } catch {
    return $null
  } finally {
    $client.Dispose()
  }
}

$p = Start-Process $Exe -ArgumentList '--sample', '--control', $Port -PassThru -RedirectStandardError $said
[void]$p.Handle # (Kept, or its exit code can't be read.)
$ended = $null
$until = (Get-Date).AddSeconds(60)
while (-not $ended -and (Get-Date) -lt $until) {
  Start-Sleep -Milliseconds 300
  if ($p.HasExited) { $ended = "closed by itself ($($p.ExitCode))"; break }
  if ((Get-Said) -match "the window can't be drawn on this computer") { $ended = 'refused'; break }
  $status = Send-Request 'app.status' @{}
  if ($status.ok -and $status.result.mailbox -eq 'open' -and (Send-Request 'ui.screenshot' @{ path = $shot }).ok -and (Test-Path $shot)) {
    $ended = 'window'
    if ($p.WaitForExit(5000)) { $ended = "drew, then closed by itself ($($p.ExitCode))" }
  }
}
if (-not $ended) { $ended = 'neither a window that draws nor a message' }

if ($ended -eq 'refused') {
  # The message is up: close it, as its reader would, and the program ends.
  $shell = New-Object -ComObject WScript.Shell
  foreach ($try in 1..10) {
    if ($p.WaitForExit(1000)) { break }
    if ($shell.AppActivate($p.Id)) { $shell.SendKeys('{ENTER}') }
    $p.Refresh()
    [void]$p.CloseMainWindow()
  }
  if (-not $p.HasExited) { $ended = 'refused, but its message would not close' }
  elseif ($p.ExitCode -ne 1) { $ended = "refused, then ended with $($p.ExitCode) instead of 1" }
}
if (-not $p.HasExited) {
  Stop-Process -Id $p.Id -Force
  $p.WaitForExit()
}

# (On the sample mailbox, so nothing it says is anybody's.)
$lines = Get-Said
$lines | Where-Object { $_ -match 'graphics|ERROR|WARN|panic' } | Select-Object -First 30 | ForEach-Object { Write-Host "  it said: $_" }
if ($lines -match 'panic at|panicked at') { $ended = "a panic ($ended)" }
if ($ended -ne $Expect) {
  Write-Output "::error::the start ended with: $ended (wanted: $Expect)"
  exit 1
}
Write-Output "ok $ended"
