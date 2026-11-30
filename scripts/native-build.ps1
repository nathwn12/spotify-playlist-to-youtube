param([switch]$SkipTests, [switch]$NoDesktop)
$ErrorActionPreference = 'Stop'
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

  Write-Host '[4/6] startup probe'
  Get-Process sp2yt -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep -Milliseconds 300
  $sig = '[DllImport("user32.dll")] public static extern bool IsWindowVisible(System.IntPtr h);'
  $ut = Add-Type -MemberDefinition $sig -Name 'W' -Namespace 'sp2ytprobe' -PassThru
  $t0 = [Diagnostics.Stopwatch]::StartNew()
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
  $mb = [math]::Round((Get-Item $exe).Length / 1MB, 2)
  Write-Host ("exe {0} MB - window {1} ms - build {2} s" -f $mb, $ms, $buildS)
  if ($ms -lt 0 -or $ms -gt 1000) { throw "startup probe failed or too slow ($ms ms)" }

  if (-not $NoDesktop) {
    Write-Host '[5/6] install to Desktop'
    $dest = Join-Path $env:USERPROFILE 'Desktop\sp2yt.exe'
    if (Test-Path $dest) { Copy-Item $dest ($dest -replace '\.exe$', '.prev.exe') -Force }
    Copy-Item $exe $dest -Force
    $h = (Get-FileHash $exe).Hash
    $h2 = (Get-FileHash $dest).Hash
    if ($h -ne $h2) { throw 'desktop copy hash mismatch' }
    Write-Host "desktop: $dest ($mb MB, hash ok)"
  }
  Write-Host '[6/6] BUILD GREEN'
} finally { Pop-Location }
