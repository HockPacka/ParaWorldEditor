# The editor's "Play": packs the saved files, (re)starts the local servers and
# starts the private client. The world server is restarted when creatures or
# server tables changed, because it reads both only once.
param([string]$Game = (Join-Path $PSScriptRoot '..\WildStarDebug'),
      # The server is not the bundled NexusForever (Bezgelor): it is started and restarted by its own scripts.
      [switch]$OwnServer)
$ErrorActionPreference = 'Stop'
try {
    $Game = (Resolve-Path $Game).Path
    $marker = Join-Path $PSScriptRoot '..\paraworld_restart_world'
    # New worlds, the server's terrain and tables, then the client archive.
    $packed = python (Join-Path $PSScriptRoot 'server_sync.py') --client $Game
    if ($LASTEXITCODE -ne 0) { $packed; throw 'Syncing client and server failed.' }
    $packed
    $maps = @()
    $restart = (Test-Path $marker) -or (@($packed) + @($maps) -match 'restart the world server')
    if ($OwnServer) {
        if ($restart) { 'The server has to be restarted to read the changes (editor: Server menu).' }
        if (-not (Get-NetTCPConnection -State Listen -LocalPort 24000 -ErrorAction SilentlyContinue)) {
            Write-Host 'No world server answers on port 24000: start your server first, then press Play again.' -ForegroundColor Yellow
        }
    } else {
        if ($restart) {
            $world = Get-Process NexusForever.WorldServer -ErrorAction SilentlyContinue
            if ($world) {
                'Restarting the world server (creatures, tables or terrain changed)...'
                $world | Stop-Process -Force
                $world | Wait-Process -Timeout 30 -ErrorAction SilentlyContinue
            }
        }
        & (Join-Path $PSScriptRoot 'start_debug_server.ps1')
    }
    Remove-Item $marker -ErrorAction SilentlyContinue
    & (Join-Path $PSScriptRoot 'start_debug_client.ps1') -Game $Game
    Start-Sleep -Seconds 3
} catch {
    Write-Host $_ -ForegroundColor Red
    Read-Host 'Play failed, press Enter to close'
    exit 1
}
