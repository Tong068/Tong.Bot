$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$manifestPath = Join-Path $root '.private\test-deployments.json'
if (-not (Test-Path -LiteralPath $manifestPath)) { return }
$state = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
foreach ($entry in $state.processes) {
    $process = Get-Process -Id $entry.id -ErrorAction SilentlyContinue
    if ($process -and $process.ProcessName -eq 'tong-server' -and $process.StartTime.ToUniversalTime().Ticks -eq ([datetime]$entry.started).ToUniversalTime().Ticks) {
        Stop-Process -Id $process.Id
    }
}
if ($state.fixture) {
    $process = Get-Process -Id $state.fixture.id -ErrorAction SilentlyContinue
    if ($process -and $process.ProcessName -eq $state.fixture.name -and $process.StartTime.ToUniversalTime().Ticks -eq ([datetime]$state.fixture.started).ToUniversalTime().Ticks) {
        Stop-Process -Id $process.Id
    }
}
Remove-Item -LiteralPath $manifestPath
Write-Output 'Stopped owned test deployment processes. Test artifacts remain in ignored .private directory.'
