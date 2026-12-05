param([string]$Cargo = 'cargo', [string]$Npm = 'npm', [string]$Python = 'python')
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$private = Join-Path $root '.private'
$manifestPath = Join-Path $private 'test-deployments.json'
if (Test-Path -LiteralPath $manifestPath) { throw 'Test deployment manifest exists. Stop the recorded processes before starting new deployments.' }
$binary = Join-Path $root 'target\release\tong-server.exe'
if (-not (Test-Path -LiteralPath $binary)) {
    Push-Location $root
    try { & $Cargo build --locked --release -p tong-server; if ($LASTEXITCODE -ne 0) { throw 'Rust backend build failed.' } }
    finally { Pop-Location }
}
$web = Join-Path $root 'web\dist'
if (-not (Test-Path -LiteralPath $web)) {
    Push-Location $root
    try { & $Npm run build --prefix web; if ($LASTEXITCODE -ne 0) { throw 'React admin build failed.' } }
    finally { Pop-Location }
}
$nonce = [Guid]::NewGuid().ToString('N')
$runDirectory = Join-Path $private ('http-check-' + $nonce)
New-Item -ItemType Directory -Force -Path $runDirectory | Out-Null
$names = @('TONG_BOT_DATA','TONG_BOT_HOST','TONG_BOT_PORT','TONG_BOT_WEB_DIR','TONG_BOT_ADMIN_USERNAME','TONG_BOT_ADMIN_PASSWORD','TONG_BOT_ADMIN_ORIGIN','TONG_BOT_SIGN_URL','TONG_BOT_SIGN_TOKEN','TONG_BOT_SIGN_TOKEN_FILE','TONG_BOT_SIGN_PROTOCOL','TONG_BOT_DEVICE_OS_VERSION','TONG_TEST_SIGN_TOKEN')
$before = @{}
foreach ($name in $names) { $before[$name] = [Environment]::GetEnvironmentVariable($name) }
$processes = @()
$fixture = $null
try {
    foreach ($name in $names) { Remove-Item -LiteralPath ('Env:' + $name) -ErrorAction SilentlyContinue }
    $env:TONG_TEST_SIGN_TOKEN = [Guid]::NewGuid().ToString('N')
    $portFile = Join-Path $runDirectory 'fixture-port.txt'
    $fixtureScript = Join-Path $root 'scripts\sign-api-fixture.py'
    $fixture = Start-Process -FilePath $Python -ArgumentList @('"' + $fixtureScript + '"','--port-file','"' + $portFile + '"') -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $runDirectory 'fixture-stdout.log') -RedirectStandardError (Join-Path $runDirectory 'fixture-stderr.log')
    $fixtureEntry = [pscustomobject]@{id=$fixture.Id;name=$fixture.ProcessName;started=$fixture.StartTime.ToUniversalTime().ToString('o')}
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath $portFile)) {
        $fixture.Refresh()
        if ($fixture.HasExited -or [DateTime]::UtcNow -ge $deadline) { throw 'External capability fixture did not start. Check its private log.' }
        Start-Sleep -Milliseconds 100
    }
    $env:TONG_BOT_SIGN_URL = 'http://127.0.0.1:' + (Get-Content -LiteralPath $portFile -Raw).Trim()
    $env:TONG_BOT_SIGN_TOKEN = $env:TONG_TEST_SIGN_TOKEN
    Remove-Item Env:TONG_BOT_SIGN_PROTOCOL -ErrorAction SilentlyContinue
    $env:TONG_BOT_DEVICE_OS_VERSION = 'synthetic-kernel'
    $env:TONG_BOT_ADMIN_USERNAME = 'http-test-admin'
    $env:TONG_BOT_ADMIN_PASSWORD = [Guid]::NewGuid().ToString('N') + [Guid]::NewGuid().ToString('N')
    $testPassword = $env:TONG_BOT_ADMIN_PASSWORD
    foreach ($port in @(18081,18082)) {
        $deploy = Join-Path $runDirectory $port
        New-Item -ItemType Directory -Force -Path (Join-Path $deploy 'wwwroot') | Out-Null
        Copy-Item -LiteralPath $binary -Destination (Join-Path $deploy 'tong-server.exe')
        Copy-Item -Path (Join-Path $web '*') -Destination (Join-Path $deploy 'wwwroot') -Recurse -Force
        $env:TONG_BOT_DATA = Join-Path $deploy 'private-data'
        $env:TONG_BOT_HOST = '127.0.0.1'
        $env:TONG_BOT_PORT = [string]$port
        $env:TONG_BOT_WEB_DIR = Join-Path $deploy 'wwwroot'
        $env:TONG_BOT_ADMIN_ORIGIN = 'http://127.0.0.1:' + $port
        $process = Start-Process -FilePath (Join-Path $deploy 'tong-server.exe') -WorkingDirectory $deploy -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $deploy 'stdout.log') -RedirectStandardError (Join-Path $deploy 'stderr.log')
        $processes += [pscustomobject]@{ id=$process.Id; port=$port; directory=$deploy; started=$process.StartTime.ToUniversalTime().ToString('o') }
        $deadline = [DateTime]::UtcNow.AddSeconds(20)
        do {
            $process.Refresh()
            if ($process.HasExited) { throw "Rust test deployment on port $port exited before becoming ready. Check its private logs." }
            $ready = $false
            try { $ready = (Invoke-RestMethod -Uri ($env:TONG_BOT_ADMIN_ORIGIN + '/healthz') -TimeoutSec 1).alive -eq $true }
            catch { }
            if ($ready) { break }
            if ([DateTime]::UtcNow -ge $deadline) { throw "Rust test deployment on port $port did not become ready." }
            Start-Sleep -Milliseconds 100
        } while ($true)
    }
    @{ username='http-test-admin'; password=$testPassword; processes=$processes; fixture=$fixtureEntry } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $manifestPath
    Write-Output ('Started isolated Rust test deployments: ' + (($processes | ForEach-Object { $_.port }) -join ', '))
} catch {
    foreach ($entry in $processes) { Stop-Process -Id $entry.id -ErrorAction SilentlyContinue }
    if ($fixture) { $fixture | Stop-Process -ErrorAction SilentlyContinue }
    throw
} finally {
    foreach ($name in $names) {
        if ($null -eq $before[$name]) { Remove-Item -LiteralPath ('Env:' + $name) -ErrorAction SilentlyContinue }
        else { [Environment]::SetEnvironmentVariable($name, $before[$name]) }
    }
}
