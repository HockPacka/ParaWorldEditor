# Starts the local NexusForever servers needed for ParaWorld "In Game" (with the MariaDB and RabbitMQ services).
# The web console has no login and WorldServer.json binds it to every network interface,
# so it is restricted to localhost here.
$ErrorActionPreference = 'Stop'
$env:Urls = 'http://localhost:5000'
$env:ASPNETCORE_URLS = $env:Urls
foreach ($name in 'MariaDB', 'RabbitMQ') {
    $service = Get-Service $name -ErrorAction SilentlyContinue
    if (-not $service) { throw "The $name service is not installed." }
    if ($service.Status -ne 'Running') {
        try { Start-Service $name -ErrorAction Stop; "$name service started" }
        catch { throw "The $name service is stopped and could not be started. Start it in services.msc (as administrator)." }
    }
}
# The server named in paraworld_server.json, else the NexusForever folder next to the tools.
. (Join-Path $PSScriptRoot 'nexusforever_source.ps1')
$source = Get-NexusForeverSource
foreach ($name in 'AuthServer', 'StsServer', 'WorldServer') {
    if (Get-Process "NexusForever.$name" -ErrorAction SilentlyContinue) {
        "$name is already running"
        continue
    }
    $dir = Join-Path $source "NexusForever.$name\bin\Debug\net10.0"
    $exe = "$dir\NexusForever.$name.exe"
    if (-not (Test-Path $exe)) { throw "$exe is missing. Build NexusForever first." }
    $process = Start-Process $exe -WorkingDirectory $dir -WindowStyle Minimized -PassThru
    "$name started (pid $($process.Id))"
}
# The client can only log in once the servers listen: auth, sts and world port.
"Waiting for the servers..."
$deadline = (Get-Date).AddSeconds(600)
do {
    $open = @(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
        Where-Object LocalPort -in 6600, 23115, 24000 | Select-Object -ExpandProperty LocalPort -Unique)
    if ($open.Count -eq 3) { "Servers are ready."; return }
    foreach ($name in 'AuthServer', 'StsServer', 'WorldServer') {
        if (-not (Get-Process "NexusForever.$name" -ErrorAction SilentlyContinue)) {
            throw "$name stopped again. Start its exe by hand to read the error."
        }
    }
    Start-Sleep -Seconds 1
} while ((Get-Date) -lt $deadline)
throw "The servers did not become ready within 10 minutes (open ports: $($open -join ', '))."
