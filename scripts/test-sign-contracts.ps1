[CmdletBinding()]
param(
    [string]$Dotnet = 'dotnet',
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Release',
    [switch]$NoRestore
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$testRoot = Join-Path $repo 'tests/Tong.Sign.Adapter.Tests'
$project = Join-Path $testRoot 'Tong.Sign.Adapter.Tests.csproj'
$artifacts = Join-Path $testRoot '.artifacts'
if (-not (Test-Path -LiteralPath $Dotnet -PathType Leaf)) {
    $resolved = Get-Command $Dotnet -CommandType Application -ErrorAction SilentlyContinue
    if (-not $resolved) { throw "SDK not found: $Dotnet (use -Dotnet to supply an installed .NET 10 SDK)" }
    $Dotnet = $resolved.Source
}

# Keep build outputs (including referenced projects) within the owned test tree.
# The SDK is only executed; no install/update or production configuration is used.
$savedEnvironment = @{}
$environment = @{
    DOTNET_CLI_HOME = (Join-Path $testRoot '.dotnet-home')
    DOTNET_CLI_TELEMETRY_OPTOUT = '1'
    DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
    DOTNET_NOLOGO = '1'
}
try {
    foreach ($name in $environment.Keys) {
        $savedEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $environment[$name], 'Process')
    }
    $buildArgs = @('build', $project, '--configuration', $Configuration,
        '--artifacts-path', $artifacts, '--nologo', '--verbosity', 'minimal')
    if ($NoRestore) { $buildArgs += '--no-restore' }
    & $Dotnet @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "Sign contract build failed (exit $LASTEXITCODE)." }
    $assembly = Join-Path $artifacts "bin/Tong.Sign.Adapter.Tests/$($Configuration.ToLowerInvariant())/Tong.Adapter.Tests.dll"
    if (-not (Test-Path -LiteralPath $assembly -PathType Leaf)) { throw "Test assembly missing: $assembly" }
    Write-Host 'Running synthetic HTTP and loopback SSO contracts; no real QQ acceptance.'
    & $Dotnet $assembly
    if ($LASTEXITCODE -ne 0) { throw "Sign contract checks failed (exit $LASTEXITCODE)." }
}
finally {
    foreach ($name in $savedEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($name, $savedEnvironment[$name], 'Process')
    }
}
