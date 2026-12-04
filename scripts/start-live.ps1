param([string]$Dotnet = 'dotnet', [string]$ConfigurationFile = '', [string]$DeploymentDirectory = '')
$ErrorActionPreference = 'Stop'
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$liveDirectory = Join-Path $projectRoot '.private\live'
New-Item -ItemType Directory -Force -Path $liveDirectory | Out-Null
$configPath = if ($ConfigurationFile) { [IO.Path]::GetFullPath($ConfigurationFile) } else { Join-Path $liveDirectory 'settings.json' }
if (-not (Test-Path -LiteralPath $configPath)) { throw 'Private live settings are required.' }
$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
$logDirectory = Split-Path $configPath
$processManifest = Join-Path $logDirectory 'process.json'
if (Test-Path -LiteralPath $processManifest) {
    $previous = Get-Content -LiteralPath $processManifest -Raw | ConvertFrom-Json
    $existing = Get-Process -Id $previous.id -ErrorAction SilentlyContinue
    if ($existing -and $existing.ProcessName -eq 'dotnet' -and
        $existing.StartTime.ToUniversalTime().Ticks -eq ([datetime]$previous.started).ToUniversalTime().Ticks) {
        throw 'This private deployment is already running. Stop its instance and owned process before restarting.'
    }
}
$env:TONG_BOT_DATA = $config.data
$env:TONG_BOT_SIGN_URL = $config.url
$env:TONG_BOT_SIGN_TOKEN_FILE = $config.tokenFile
$env:TONG_BOT_ADMIN_USERNAME = $config.username
$env:TONG_BOT_ADMIN_PASSWORD = $config.password
$env:TONG_BOT_ADMIN_ORIGIN = $config.origin
$env:TONG_BOT_ONEBOT_TOKEN = $config.onebotToken
$env:ASPNETCORE_URLS = $config.origin
$processDirectory = if ($DeploymentDirectory) { [IO.Path]::GetFullPath($DeploymentDirectory) } else { Join-Path $projectRoot 'src\Tong.Bot' }
$assemblyPath = if ($DeploymentDirectory) { 'Tong.Bot.dll' } else { 'bin/Release/net10.0/Tong.Bot.dll' }
$process = Start-Process -FilePath $Dotnet -ArgumentList @($assemblyPath) -WorkingDirectory $processDirectory -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $logDirectory 'stdout.log') -RedirectStandardError (Join-Path $logDirectory 'stderr.log')
@{id=$process.Id;started=$process.StartTime.ToUniversalTime().ToString('o')} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $logDirectory 'process.json')
Write-Output ('Live backend starting on ' + $config.origin)
