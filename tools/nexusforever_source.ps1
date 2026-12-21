# The NexusForever "Source" folder the scripts start the servers from: the server named in
# paraworld_server.json (or PARAWORLD_SERVER), else the NexusForever folder next to the tools.
function Get-NexusForeverSource {
    $default = Join-Path $PSScriptRoot '..\NexusForever\Source'
    $folder = $env:PARAWORLD_SERVER
    $config = Join-Path $PSScriptRoot '..\paraworld_server.json'
    if (-not $folder -and (Test-Path $config)) {
        try { $folder = (Get-Content $config -Raw | ConvertFrom-Json).folder } catch { }
    }
    if (-not $folder) { return $default }
    $folder = $folder.TrimEnd('\', '/')
    # The whole checkout, or one of its server folders (NexusForever.WorldServer, ...), or a build folder inside it.
    if (Test-Path (Join-Path $folder 'Source\NexusForever.WorldServer')) { return (Join-Path $folder 'Source') }
    $probe = $folder
    while ($probe -and (Split-Path $probe -Parent) -ne $probe) {
        if ((Split-Path $probe -Leaf) -like 'NexusForever.*') { return (Split-Path $probe -Parent) }
        $probe = Split-Path $probe -Parent
    }
    return $default
}
