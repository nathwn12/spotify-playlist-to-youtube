param(
  [switch]$SkipTests,
  [switch]$NoDesktop,
  [switch]$Smoke
)
$ErrorActionPreference = 'Stop'

function New-SmokeProfile {
  $tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
  $profile = Join-Path $tempRoot ('sp2yt-smoke-' + [guid]::NewGuid().ToString('N'))
  $appData = Join-Path $profile 'AppData\sp2yt'
  New-Item -ItemType Directory -Path $appData -Force -ErrorAction Stop | Out-Null
  $probe = Join-Path $appData '.sp2yt-write-probe'
  try {
    [IO.File]::WriteAllText($probe, 'ok')
  } catch {
    throw "smoke profile is not writable: $appData"
  } finally {
    if (Test-Path -LiteralPath $probe) { Remove-Item -LiteralPath $probe -Force -ErrorAction SilentlyContinue }
  }
  [pscustomobject]@{ Root = $profile; AppData = $appData }
}

function Start-IsolatedProcess {
  param(
    [string]$FilePath,
    [string[]]$ArgumentList,
    [string]$ProfileRoot,
    [string]$ProfileAppData,
    [string]$RedirectStandardOutput,
    [string]$RedirectStandardError
  )
  $startArgs = @{
    FilePath = $FilePath
    ArgumentList = $ArgumentList
    PassThru = $true
  }
  if ($RedirectStandardOutput) { $startArgs['RedirectStandardOutput'] = $RedirectStandardOutput }
  if ($RedirectStandardError) { $startArgs['RedirectStandardError'] = $RedirectStandardError }
  $saved = @{
    APPDATA = $env:APPDATA
    USERPROFILE = $env:USERPROFILE
    HOME = $env:HOME
  }
  try {
    $env:APPDATA = $ProfileAppData
    $env:USERPROFILE = $ProfileRoot
    $env:HOME = $ProfileRoot
    return Start-Process @startArgs
  } finally {
    $env:APPDATA = $saved.APPDATA
    $env:USERPROFILE = $saved.USERPROFILE
    $env:HOME = $saved.HOME
  }
}

function Invoke-Sp2ytProbe {
  param(
    [string]$Exe,
    [switch]$Isolated,
    [string]$ProfileRoot,
    [string]$ProfileAppData,
    [int]$TimeoutMs = 15000
  )
  $p = $null
  if ($Isolated) {
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-IsolatedProcess -FilePath $Exe -ArgumentList @('--smoke') -ProfileRoot $ProfileRoot -ProfileAppData $ProfileAppData
    if (-not $p.WaitForExit($TimeoutMs)) {
      Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
      throw "smoke timeout after $TimeoutMs ms; stopped only child pid $($p.Id)"
    }
    if ($p.ExitCode -ne 0) { throw "smoke exited with code $($p.ExitCode)" }
    return [pscustomobject]@{ WindowMs = -1; SmokeMs = [math]::Round($t0.Elapsed.TotalMilliseconds); Pid = $p.Id }
  } else {
    Get-Process sp2yt -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    $sig = '[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);'
    $ut = Add-Type -MemberDefinition $sig -Name 'W' -Namespace 'sp2ytprobe' -PassThru
    $p = Start-Process $exe -PassThru
    $ms = -1
    for ($i = 0; $i -lt 600; $i++) {
      $p.Refresh()
      if ($p.MainWindowHandle -ne 0 -and $ut::IsWindowVisible($p.MainWindowHandle)) { $ms = [math]::Round($t0.Elapsed.TotalMilliseconds); break }
      if ($p.HasExited) { break }
      Start-Sleep -Milliseconds 10
    }
    Start-Sleep -Milliseconds 400
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    return [pscustomobject]@{ WindowMs = $ms; SmokeMs = -1; Pid = $p.Id }
  }
}

if ($Smoke -and -not $NoDesktop) {
  throw '-Smoke requires -NoDesktop: isolated smoke must never install to the Desktop'
}
$smokeProfile = $null
if ($Smoke) {
  $smokeProfile = New-SmokeProfile
  Write-Host "smoke profile: $($smokeProfile.Root)"
}

$repo = Split-Path -Parent $PSScriptRoot
$native = Join-Path $repo 'native'
Push-Location $native
try {
  if (-not $SkipTests) {
    Write-Host '[1/6] cargo test'
    cargo test --release 2>&1 | Select-Object -Last 6
    if ($LASTEXITCODE -ne 0) { throw 'tests red' }
  }
  Write-Host '[2/6] cargo build --release'
  $sw = [Diagnostics.Stopwatch]::StartNew()
  cargo build --release 2>&1 | Select-Object -Last 3
  if ($LASTEXITCODE -ne 0) { throw 'build red' }
  $buildS = [math]::Round($sw.Elapsed.TotalSeconds, 1)
  $exe = Join-Path $native 'target\release\sp2yt.exe'
  if (-not (Test-Path $exe)) { throw "missing $exe" }

  Write-Host '[3/6] resources'
  $want = (Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
  $vi = [Diagnostics.FileVersionInfo]::GetVersionInfo($exe)
  if (-not $vi.FileVersion) { throw 'exe has no version resource (app.rc not compiled)' }
  if ($vi.FileVersion -ne $want) { throw "version drift: exe $($vi.FileVersion), Cargo.toml $want" }
  Add-Type -AssemblyName System.Drawing
  $ico = [System.Drawing.Icon]::ExtractAssociatedIcon($exe)
  if (-not $ico) { throw 'exe has no icon resource' }
  Write-Host ("version {0}, icon {1}x{2}" -f $vi.FileVersion, $ico.Width, $ico.Height)

  if ($Smoke) { Write-Host '[4/6] isolated smoke probe' } else { Write-Host '[4/6] startup probe' }
  $probe = Invoke-Sp2ytProbe -Exe $exe -Isolated:$Smoke -ProfileRoot $smokeProfile.Root -ProfileAppData $smokeProfile.AppData
  $mb = [math]::Round((Get-Item $exe).Length / 1MB, 2)
  if ($Smoke) {
    Write-Host ("exe {0} MB - smoke {1} ms - build {2} s" -f $mb, $probe.SmokeMs, $buildS)
  } else {
    Write-Host ("exe {0} MB - window {1} ms - build {2} s" -f $mb, $probe.WindowMs, $buildS)
    if ($probe.WindowMs -lt 0 -or $probe.WindowMs -gt 1000) { throw "startup probe failed or too slow ($($probe.WindowMs) ms)" }
  }

  if (-not $NoDesktop -and -not $Smoke) {
    Write-Host '[5/6] install to Desktop'
    $dest = Join-Path $env:USERPROFILE 'Desktop\sp2yt.exe'
    if (Test-Path $dest) { Copy-Item $dest ($dest -replace '\.exe$', '.prev.exe') -Force }
    Copy-Item $exe $dest -Force
    $h = (Get-FileHash $exe).Hash
    $h2 = (Get-FileHash $dest).Hash
    if ($h -ne $h2) { throw 'desktop copy hash mismatch' }
    Write-Host "desktop: $dest ($mb MB, hash ok)"
  }
  if ($Smoke) { Write-Host '[6/6] SMOKE GREEN' } else { Write-Host '[6/6] BUILD GREEN' }
} finally { Pop-Location }
