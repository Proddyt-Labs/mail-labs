# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Tries the built Windows programs with planted libraries (DASA-1.5.2): a copy of the program in a
# folder of its own, and beside it a library under every name packaging/windows/mailcraft.manifest
# lists and every name the program is seen to load, each of which writes its name down when it is
# loaded. None may be. A small program without the protection shows first that the trap works.
#
#   packaging/ci/planted-dll.ps1 -Bin target/x86_64-pc-windows-msvc/release
#
# For a throwaway computer (a CI runner): needs Visual Studio's C compiler, and opens a window on
# the sample mailbox. The programs run as they are; only the planted libraries are made here.
#
# With -Released <folder>, the program of an earlier release there is started when this one's window
# doesn't stay open, to tell what this build broke from what this computer can't do.
param([Parameter(Mandatory)] [string] $Bin, [string] $Released)
$ErrorActionPreference = 'Stop'

$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$work = Join-Path ([IO.Path]::GetTempPath()) "planted-$PID"
New-Item -ItemType Directory $work | Out-Null
$env:PLANTED_LOG = Join-Path $work 'loaded.txt'

@'
#include <windows.h>
BOOL WINAPI DllMain(HINSTANCE self, DWORD why, LPVOID kept) {
  if (why == DLL_PROCESS_ATTACH) {
    char log[MAX_PATH], me[MAX_PATH + 2];
    DWORD n = GetModuleFileNameA(self, me, MAX_PATH), wrote;
    if (n && GetEnvironmentVariableA("PLANTED_LOG", log, MAX_PATH)) {
      HANDLE f = CreateFileA(log, FILE_APPEND_DATA, 7, 0, OPEN_ALWAYS, 0, 0);
      me[n] = '\r'; me[n + 1] = '\n';
      if (f != INVALID_HANDLE_VALUE) { WriteFile(f, me, n + 2, &wrote, 0); CloseHandle(f); }
    }
  }
  return TRUE;
}
'@ | Set-Content -Encoding ascii (Join-Path $work 'planted.c')
@'
#include <windows.h>
int main(void) { return LoadLibraryA("vulkan-1.dll") ? 0 : 1; }
'@ | Set-Content -Encoding ascii (Join-Path $work 'open.c')

# The compiler for the programs' own architecture (x64 and x86 run here).
$pe = [IO.File]::ReadAllBytes((Join-Path $Bin 'mailcraft.exe'))
$machine = [BitConverter]::ToUInt16($pe, [BitConverter]::ToInt32($pe, 0x3C) + 4)
$arch = switch ($machine) { 0x8664 { 'x64' } 0x14C { 'x86' } default { throw "a program for machine $machine can't run here" } }
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
$setup = Join-Path $vs 'VC\Auxiliary\Build\vcvarsall.bat'
Push-Location $work
cmd /c "`"$setup`" $arch >nul && cl /nologo /LD /MT planted.c /link /OUT:planted.dll && cl /nologo /MT open.c /link /OUT:open.exe"
if ($LASTEXITCODE) { throw 'the planted library could not be built' }
Pop-Location

function Get-Loaded { if (Test-Path $env:PLANTED_LOG) { @(Get-Content $env:PLANTED_LOG | Sort-Object -Unique) } else { @() } }

# Starts <folder>\mailcraft.exe on the sample and gives it time to draw: whether the window stays
# open, and every library seen in it. A runner has no graphics card, and its software one doesn't
# always do what the window asks, which ends the program: so up to three starts.
function Start-Window([string] $dir) {
  $said = Join-Path $work "$(Split-Path -Leaf $dir).txt"
  $modules = @{}
  foreach ($try in 1..3) {
    $p = Start-Process (Join-Path $dir 'mailcraft.exe') -ArgumentList '--sample' -WorkingDirectory $work -PassThru -RedirectStandardError $said
    [void]$p.Handle # (Kept, or its exit code can't be read.)
    $until = (Get-Date).AddSeconds(25)
    while (-not $p.WaitForExit(200) -and (Get-Date) -lt $until) {
      # (It may be starting, or ending, just now.)
      try { $p.Refresh(); $p.Modules | ForEach-Object { $modules[$_.FileName] = 1 } } catch { }
    }
    if (-not $p.HasExited) {
      Stop-Process -Id $p.Id -Force
      $p.WaitForExit()
      # (Still running isn't enough: it may be showing the message that it can't draw its window.)
      if (-not (Select-String -Quiet -SimpleMatch "the window can't be drawn" $said)) {
        return @{ Open = $true; Modules = @($modules.Keys) }
      }
      Write-Host "start $try from '$(Split-Path -Leaf $dir)': it says it can't draw its window"
      continue
    }
    # (On the sample mailbox, so nothing it says is anybody's.)
    Write-Host "start $try from '$(Split-Path -Leaf $dir)': it closed by itself ($($p.ExitCode))"
    Get-Content $said | Where-Object { $_ -match 'ERROR|panic|error' } | Select-Object -Last 6 | ForEach-Object { Write-Host "  it said: $_" }
  }
  return @{ Open = $false; Modules = @($modules.Keys) }
}

# Of the planted names, one that by itself keeps the window from staying open, though it isn't seen
# to be loaded (it may be read, or be found and refused).
function Find-Culprit([string[]] $names) {
  $n = 0
  while ($names.Count -gt 1) {
    $half = [int][Math]::Floor($names.Count / 2)
    $closes = $null
    foreach ($part in @(, $names[0..($half - 1)]) + @(, $names[$half..($names.Count - 1)])) {
      $n++
      if (-not (Start-Window (New-Copy "part$n" $part)).Open) { $closes = $part; break }
    }
    if (-not $closes) { return "none by itself, but these together: $($names -join ' ')" }
    $names = @($closes)
  }
  return $names[0]
}

function New-Copy([string] $name, [string[]] $plant) {
  $dir = Join-Path $work $name
  New-Item -ItemType Directory $dir | Out-Null
  foreach ($p in 'mailcraft.exe', 'mailcraft-cli.exe') { Copy-Item (Join-Path $Bin $p) $dir }
  foreach ($n in $plant) { Copy-Item (Join-Path $work 'planted.dll') (Join-Path $dir $n) }
  return $dir
}

# The trap works.
Copy-Item (Join-Path $work 'planted.dll') (Join-Path $work 'vulkan-1.dll')
& (Join-Path $work 'open.exe')
if (@(Get-Loaded).Count -ne 1) { throw 'a program without the protection did not load the planted library: this check proves nothing' }
Remove-Item $env:PLANTED_LOG
Write-Output 'ok a program without the protection loads the planted library'

# What the window loads when nothing is planted.
$clean = New-Copy 'clean' @()
$plain = Start-Window $clean
$modules = $plain.Modules
if (-not $plain.Open) {
  if (-not $Released) { throw 'the window does not stay open with nothing planted' }
  $earlier = Join-Path $work 'released'
  New-Item -ItemType Directory $earlier | Out-Null
  Copy-Item $Released\* $earlier -Recurse
  if ((Start-Window $earlier).Open) { throw 'the window does not stay open with nothing planted, and the last release''s does: this build broke it' }
  Write-Output '::warning::the window does not stay open on this computer, nor does the last release''s: tried as far as it gets'
}
$graphics = @($modules | Where-Object { $_ -match '\\(d3d12|dxgi|opengl32|vulkan-1)\.dll$' })
if (-not $graphics) { throw 'the window loaded no graphics library: it did not get far enough to try' }
Write-Output "loaded: $((@($modules | ForEach-Object { Split-Path -Leaf $_ }) | Sort-Object -Unique) -join ' ')"
Write-Output "the window loaded $($modules.Count) modules; graphics: $($graphics -join ', ')"

$listed = @(([xml](Get-Content -Raw (Join-Path $root 'packaging\windows\mailcraft.manifest'))).assembly.file | ForEach-Object { $_.name })
$seen = @($modules | Where-Object { $_ -like "$env:SystemRoot\*" } | ForEach-Object { Split-Path -Leaf $_ })
# ntdll and kernel32 are in every process before it starts, and are never looked for.
$names = @($listed + $seen | ForEach-Object { $_.ToLowerInvariant() } | Where-Object { $_ -match '\.(dll|drv)$' -and $_ -notin 'ntdll.dll', 'kernel32.dll' } | Sort-Object -Unique)

$trap = New-Copy 'trap' $names
$loaded = @()
& (Join-Path $trap 'mailcraft-cli.exe') --version
if ($LASTEXITCODE) { $loaded += "mailcraft-cli.exe did not start ($LASTEXITCODE)" }
$tried = Start-Window $trap
if ($plain.Open -and -not $tried.Open) {
  $loaded += 'the window closes by itself'
  if (-not (Get-Loaded)) { $loaded += "nothing was loaded, but the window closes with this beside it: $(Find-Culprit $names)" }
}
if (-not @($tried.Modules | Where-Object { $_ -match '\\(d3d12|dxgi|opengl32|vulkan-1)\.dll$' })) { $loaded += 'no graphics library was seen, so it did not get far enough to try' }
$loaded += Get-Loaded
$loaded += @($tried.Modules | Where-Object { $_ -like "$trap\*" -and $_ -notlike '*\mailcraft.exe' })
if ($loaded) {
  $loaded | Sort-Object -Unique | ForEach-Object { Write-Output "::error::with planted libraries beside the program: $_" }
  exit 1
}
Write-Output "ok $($names.Count) planted libraries, none loaded ($arch)"
