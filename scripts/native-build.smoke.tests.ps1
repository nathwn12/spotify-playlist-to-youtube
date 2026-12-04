param([string]$Target = (Join-Path $PSScriptRoot 'native-build.ps1'))
$ErrorActionPreference = 'Stop'
$tokens = $null
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($Target, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -gt 0) {
  throw ('parser errors: ' + (($parseErrors | ForEach-Object { $_.Message }) -join '; '))
}

$script:checks = 0
$script:failures = [System.Collections.Generic.List[string]]::new()
function Assert-Condition {
  param([bool]$Condition, [string]$Message)
  $script:checks++
  if (-not $Condition) { $script:failures.Add($Message) }
}

$text = $ast.Extent.Text
function Get-IfConditionText {
  param($Node)
  if ($Node.Clauses.Count -gt 0) { return (@($Node.Clauses | ForEach-Object { $_.Item1.Extent.Text }) -join ' ') }
  return ''
}
$functionPredicate = { param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] }
$functions = @{}
foreach ($fn in $ast.FindAll($functionPredicate, $true)) { $functions[$fn.Name] = $fn }
foreach ($name in @('Start-IsolatedProcess', 'New-SmokeProfile', 'Invoke-Sp2ytProbe')) {
  Assert-Condition ($functions.ContainsKey($name)) "missing function $name"
}

$paramBlock = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.ParamBlockAst] }, $true)
$paramNames = @($paramBlock.Parameters.Name.VariablePath.UserPath)
foreach ($name in @('SkipTests', 'NoDesktop', 'Smoke')) {
  Assert-Condition ($paramNames -contains $name) "missing parameter $name"
}
Assert-Condition ($paramNames.Count -eq 3) "unexpected parameter set: $($paramNames -join ',')"
Assert-Condition ($ast.Extent.Text -notmatch 'SmokeProfileRoot') 'external smoke profile root parameter is still accepted'

$ifPredicate = { param($node) $node -is [System.Management.Automation.Language.IfStatementAst] }
$ifStatements = @($ast.FindAll($ifPredicate, $true))
$noDesktopGuard = @($ifStatements | Where-Object {
  (Get-IfConditionText $_) -match '\$Smoke' -and
  (Get-IfConditionText $_) -match '-not\s+\$NoDesktop' -and
  $_.Extent.Text -match 'requires -NoDesktop'
})
Assert-Condition ($noDesktopGuard.Count -ge 1) '-Smoke/-NoDesktop guard missing'

$tryPredicate = { param($node) $node -is [System.Management.Automation.Language.TryStatementAst] }
$restoreTry = @($ast.FindAll($tryPredicate, $true) | Where-Object {
  $null -ne $_.Finally -and
  $_.Finally.Extent.Text -match '\$env:APPDATA\s*=' -and
  $_.Finally.Extent.Text -match '\$env:USERPROFILE\s*=' -and
  $_.Finally.Extent.Text -match '\$env:HOME\s*='
})
Assert-Condition ($restoreTry.Count -ge 1) 'APPDATA/USERPROFILE/HOME not restored in finally'

Assert-Condition ($text -match 'Start-IsolatedProcess\s+-FilePath\s+\$Exe\s+-ArgumentList\s+@\(''--smoke''\)') 'smoke child not launched with --smoke'
Assert-Condition ($text -match 'Start-Process\s+@startArgs') 'isolated child launch does not use Start-Process'
Assert-Condition ($text -match 'WaitForExit\(\$TimeoutMs\)') 'smoke timeout wait missing'
Assert-Condition ($text -match 'Stop-Process\s+-Id\s+\$p\.Id') 'child-only termination missing'
Assert-Condition ($text -match 'smoke timeout') 'timeout not reported'
Assert-Condition ($text -match 'GetTempPath\(\)') 'temp root not used'

$commandPredicate = { param($node) $node -is [System.Management.Automation.Language.CommandAst] }
$kill = @($ast.FindAll($commandPredicate, $true) | Where-Object { $_.Extent.Text -match 'Get-Process\s+sp2yt' })
Assert-Condition ($kill.Count -eq 1) "expected one process-wide kill, found $($kill.Count)"
if ($kill.Count -eq 1) {
  $isolatedIf = @($ifStatements | Where-Object { (Get-IfConditionText $_) -match '\$Isolated' -and $null -ne $_.ElseClause })
  Assert-Condition ($isolatedIf.Count -eq 1) "expected one isolated if/else, found $($isolatedIf.Count)"
  if ($isolatedIf.Count -eq 1) {
    $elseBody = $isolatedIf[0].ElseClause
    $trueBodies = @($isolatedIf[0].Clauses | ForEach-Object { $_.Item2 })
    $node = $kill[0]
    $nearestBlock = $null
    while ($null -ne $node.Parent) {
      $node = $node.Parent
      if ($node -is [System.Management.Automation.Language.StatementBlockAst]) { $nearestBlock = $node; break }
    }
    Assert-Condition ([object]::ReferenceEquals($nearestBlock, $elseBody)) 'process-wide kill must be in the nonisolated else branch'
    foreach ($body in $trueBodies) {
      Assert-Condition (-not [object]::ReferenceEquals($nearestBlock, $body)) 'process-wide kill found in the isolated branch'
    }
  }
}

$copy = @($ast.FindAll($commandPredicate, $true) | Where-Object { $_.Extent.Text -match 'Copy-Item\s+\$exe\s+\$dest' })
Assert-Condition ($copy.Count -eq 1) "expected one desktop copy, found $($copy.Count)"
if ($copy.Count -eq 1) {
  $node = $copy[0]
  $guarded = $false
  while ($null -ne $node.Parent) {
    $node = $node.Parent
    if ($node -is [System.Management.Automation.Language.IfStatementAst] -and (Get-IfConditionText $node) -match '-not\s+\$NoDesktop' -and (Get-IfConditionText $node) -match '-not\s+\$Smoke') { $guarded = $true; break }
  }
  Assert-Condition $guarded 'desktop copy is not guarded by both smoke and NoDesktop'
}

foreach ($needle in @('cargo test --release', 'cargo build --release', 'GetVersionInfo($exe)', 'ExtractAssociatedIcon($exe)')) {
  Assert-Condition ($text.Contains($needle)) "missing build gate: $needle"
}

. ([scriptblock]::Create($functions['New-SmokeProfile'].Extent.Text))
$created = New-SmokeProfile
Assert-Condition (Test-Path -LiteralPath $created.AppData -PathType Container) 'smoke APPDATA directory missing'
Assert-Condition (-not (Test-Path -LiteralPath (Join-Path $created.AppData '.sp2yt-write-probe'))) 'write probe left behind'
Assert-Condition ($created.Root.StartsWith([IO.Path]::GetFullPath([IO.Path]::GetTempPath()), [StringComparison]::OrdinalIgnoreCase)) 'smoke profile not under temp root'

. ([scriptblock]::Create($functions['Start-IsolatedProcess'].Extent.Text))
$outFile = Join-Path $created.Root 'child-out.txt'
$errFile = Join-Path $created.Root 'child-err.txt'
$childCommand = "if (`$env:APPDATA -eq '$($created.AppData)') { 'APPDATA_ISOLATED' } else { 'APPDATA_MISMATCH' }; if (`$env:USERPROFILE -eq '$($created.Root)') { 'USERPROFILE_ISOLATED' } else { 'USERPROFILE_MISMATCH' }; if (`$env:HOME -eq '$($created.Root)') { 'HOME_ISOLATED' } else { 'HOME_MISMATCH' }"
$parentBefore = @{ APPDATA = $env:APPDATA; USERPROFILE = $env:USERPROFILE; HOME = $env:HOME }
$child = Start-IsolatedProcess -FilePath ((Get-Command pwsh).Source) -ArgumentList @('-NoProfile', '-Command', $childCommand) -ProfileRoot $created.Root -ProfileAppData $created.AppData -RedirectStandardOutput $outFile -RedirectStandardError $errFile
$parentAfter = @{ APPDATA = $env:APPDATA; USERPROFILE = $env:USERPROFILE; HOME = $env:HOME }
Assert-Condition ($parentAfter.APPDATA -ceq $parentBefore.APPDATA -and $parentAfter.USERPROFILE -ceq $parentBefore.USERPROFILE -and $parentAfter.HOME -ceq $parentBefore.HOME) 'parent environment not restored'
Assert-Condition $child.WaitForExit(15000) 'benign child did not exit'
$childOutput = (Get-Content -LiteralPath $outFile -Raw).Trim()
Assert-Condition ($child.ExitCode -eq 0) 'benign child exited nonzero'
Assert-Condition ($childOutput -notmatch 'MISMATCH') "child saw wrong environment: $childOutput"
Assert-Condition ($childOutput -match 'APPDATA_ISOLATED') 'child did not see isolated APPDATA'
Assert-Condition ($childOutput -match 'USERPROFILE_ISOLATED') 'child did not see isolated USERPROFILE'
Assert-Condition ($childOutput -match 'HOME_ISOLATED') 'child did not see isolated HOME'

if ($script:failures.Count -gt 0) {
  throw ('native-build smoke tests failed: ' + ($script:failures -join ' | '))
}
Write-Host ("native-build smoke tests: {0}/{0} green (parser clean)" -f $script:checks)
Write-Host "test smoke profile (left in place): $($created.Root)"