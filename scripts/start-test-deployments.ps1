param([string]$Dotnet = 'dotnet')
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$private = Join-Path $root '.private'
$manifestPath = Join-Path $private 'test-deployments.json'
if (Test-Path -LiteralPath $manifestPath) { throw 'Test deployment manifest exists. Stop the recorded processes before starting new deployments.' }
$assembly = Join-Path $root 'src\Tong.Bot\bin\Release\net10.0\Tong.Bot.dll'
if (-not (Test-Path -LiteralPath $assembly)) { throw 'Build the backend first.' }
$nonce = [Guid]::NewGuid().ToString('N')
$runDirectory = Join-Path $private ('http-check-' + $nonce)
New-Item -ItemType Directory -Force -Path $runDirectory | Out-Null
$names = @('TONG_BOT_DATA','TONG_BOT_ADMIN_USERNAME','TONG_BOT_ADMIN_PASSWORD','TONG_BOT_ADMIN_ORIGIN','TONG_BOT_SIGN_URL','TONG_BOT_SIGN_TOKEN','TONG_BOT_SIGN_TOKEN_FILE','TONG_BOT_ONEBOT_TOKEN','TONG_BOT_ONEBOT_INSTANCE','TONG_BOT_REVERSE_WS_URL','TONG_BOT_HTTP_EVENT_URL','ASPNETCORE_URLS')
$before = @{}
foreach ($name in $names) { $before[$name] = [Environment]::GetEnvironmentVariable($name) }
$processes = @()
try {
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $null) }
    $env:TONG_BOT_ADMIN_USERNAME = 'http-test-admin'
    $env:TONG_BOT_ADMIN_PASSWORD = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
    $env:TONG_BOT_ONEBOT_TOKEN = [Guid]::NewGuid().ToString('N')
    $testPassword = $env:TONG_BOT_ADMIN_PASSWORD
    foreach ($port in @(18081,18082)) {
        $deploy = Join-Path $runDirectory $port
        New-Item -ItemType Directory -Force -Path $deploy | Out-Null
        Copy-Item -Path (Join-Path (Split-Path $assembly) '*') -Destination $deploy -Recurse
        $env:TONG_BOT_DATA = Join-Path $deploy 'private-data'
        $env:TONG_BOT_ADMIN_ORIGIN = 'http://127.0.0.1:' + $port
        $env:ASPNETCORE_URLS = $env:TONG_BOT_ADMIN_ORIGIN
        $process = Start-Process -FilePath $Dotnet -ArgumentList @('Tong.Bot.dll') -WorkingDirectory $deploy -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $deploy 'stdout.log') -RedirectStandardError (Join-Path $deploy 'stderr.log')
        $processes += [pscustomobject]@{ id=$process.Id; port=$port; directory=$deploy; started=$process.StartTime.ToUniversalTime().ToString('o') }
    }
    @{ username='http-test-admin'; password=$testPassword; onebotToken=$env:TONG_BOT_ONEBOT_TOKEN; processes=$processes } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $manifestPath
    Write-Output ('Started isolated test deployments: ' + (($processes | ForEach-Object { $_.port }) -join ', '))
} finally {
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $before[$name]) }
}
