param([string]$Cargo = 'cargo', [string]$ConfigurationFile = '', [string]$DeploymentDirectory = '')
$ErrorActionPreference = 'Stop'
$projectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$liveDirectory = Join-Path $projectRoot '.private\live'
New-Item -ItemType Directory -Force -Path $liveDirectory | Out-Null
$configPath = if ($ConfigurationFile) { [IO.Path]::GetFullPath($ConfigurationFile) } else { Join-Path $liveDirectory 'settings.json' }
if (Test-Path -LiteralPath $configPath) {
    $config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
} elseif ($ConfigurationFile) {
    throw 'The specified configuration file does not exist.'
} else {
    $config = [pscustomobject]@{ origin = 'http://127.0.0.1:8080'; data = (Join-Path $liveDirectory 'data'); listenHost = '127.0.0.1'; listenPort = 8080 }
}
if ($config.signProtocol -and $config.signProtocol -ne 'tong-v1') { throw 'The old signing protocol was removed. Configure Tong.sign in the web UI and remove the old signProtocol/url/tokenFile entries.' }
$logDirectory = Split-Path $configPath
$processManifest = Join-Path $logDirectory 'process.json'
if (Test-Path -LiteralPath $processManifest) {
    $previous = Get-Content -LiteralPath $processManifest -Raw | ConvertFrom-Json
    $existing = Get-Process -Id $previous.id -ErrorAction SilentlyContinue
    if ($existing -and $existing.ProcessName -eq 'tong-server' -and
        $existing.StartTime.ToUniversalTime().Ticks -eq ([datetime]$previous.started).ToUniversalTime().Ticks) {
        throw 'This private Rust deployment is already running. Stop its instance and owned process before restarting.'
    }
}

$webDirectory = Join-Path $projectRoot 'web\dist'
if ($DeploymentDirectory) {
    $processDirectory = [IO.Path]::GetFullPath($DeploymentDirectory)
    $executable = Join-Path $processDirectory 'tong-server.exe'
    if (-not (Test-Path -LiteralPath $executable)) { throw 'The Rust deployment must contain tong-server.exe.' }
} else {
    $processDirectory = Join-Path $projectRoot 'target\release'
    $executable = Join-Path $processDirectory 'tong-server.exe'
    if (-not (Test-Path -LiteralPath $executable)) {
        Push-Location $projectRoot
        try { & $Cargo build --locked --release -p tong-server; if ($LASTEXITCODE -ne 0) { throw 'Rust backend build failed.' } }
        finally { Pop-Location }
    }
}
$webRoot = Join-Path $processDirectory 'wwwroot'
if ($DeploymentDirectory -and (Test-Path -LiteralPath $webRoot)) { $webDirectory = $webRoot }
if (-not (Test-Path -LiteralPath $webDirectory)) { throw 'Build the React admin page first or include wwwroot in the deployment directory.' }

$origin = [Uri]$config.origin
$listenHost = if ($config.listenHost) { [string]$config.listenHost } else { '127.0.0.1' }
$listenPort = if ($config.listenPort) { [int]$config.listenPort } else { $origin.Port }
$env:TONG_BOT_DATA = [IO.Path]::GetFullPath([string]$config.data)
$env:TONG_BOT_HOST = $listenHost
$env:TONG_BOT_PORT = [string]$listenPort
$env:TONG_BOT_WEB_DIR = [IO.Path]::GetFullPath($webDirectory)
$env:TONG_BOT_ADMIN_USERNAME = [string]$config.username
$env:TONG_BOT_ADMIN_PASSWORD = [string]$config.password
$env:TONG_BOT_ADMIN_ORIGIN = [string]$config.origin
Remove-Item Env:TONG_BOT_SIGN_TOKEN -ErrorAction SilentlyContinue
Remove-Item Env:TONG_BOT_SIGN_PROTOCOL -ErrorAction SilentlyContinue
if ($config.url) { $env:TONG_BOT_SIGN_URL = [string]$config.url } else { Remove-Item Env:TONG_BOT_SIGN_URL -ErrorAction SilentlyContinue }
if ($config.tokenFile) {
    $tokenFile = [string]$config.tokenFile
    if (-not [IO.Path]::IsPathRooted($tokenFile)) { $tokenFile = Join-Path (Split-Path $configPath) $tokenFile }
    $env:TONG_BOT_SIGN_TOKEN_FILE = [IO.Path]::GetFullPath($tokenFile)
    if (-not (Test-Path -LiteralPath $env:TONG_BOT_SIGN_TOKEN_FILE -PathType Leaf)) { throw 'External signing token file does not exist.' }
} else { Remove-Item Env:TONG_BOT_SIGN_TOKEN_FILE -ErrorAction SilentlyContinue }

$process = Start-Process -FilePath $executable -WorkingDirectory $processDirectory -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $logDirectory 'stdout.log') -RedirectStandardError (Join-Path $logDirectory 'stderr.log')
@{id=$process.Id;started=$process.StartTime.ToUniversalTime().ToString('o')} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $logDirectory 'process.json')
Write-Output ('Rust backend starting on ' + $config.origin)
