# Restarts only the NexusForever world server (it reads tables and terrain once at start).
# Auth and sts keep running; the game has to log in again afterwards.
$ErrorActionPreference = 'Stop'
# The server named in paraworld_server.json, else the NexusForever folder next to the tools.
. (Join-Path $PSScriptRoot 'nexusforever_source.ps1')
$dir = Join-Path (Get-NexusForeverSource) 'NexusForever.WorldServer\bin\Debug\net10.0'
$exe = Join-Path $dir 'NexusForever.WorldServer.exe'
if (-not (Test-Path $exe)) { throw "$exe is missing. Build NexusForever first." }
$env:Urls = 'http://localhost:5000'
$env:ASPNETCORE_URLS = $env:Urls
$world = Get-Process NexusForever.WorldServer -ErrorAction SilentlyContinue
if ($world) {
    $world | Stop-Process -Force
    $world | Wait-Process -Timeout 30 -ErrorAction SilentlyContinue
}
$process = Start-Process $exe -WorkingDirectory $dir -WindowStyle Minimized -PassThru
$deadline = (Get-Date).AddSeconds(300)
do {
    if ($process.HasExited) { throw 'The world server stopped again. Start its exe by hand to read the error.' }
    if (Get-NetTCPConnection -State Listen -LocalPort 24000 -ErrorAction SilentlyContinue) {
        'World server restarted'
        return
    }
    Start-Sleep -Seconds 1
} while ((Get-Date) -lt $deadline)
throw 'The world server did not listen on port 24000 within 5 minutes.'
