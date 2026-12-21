# Packs the loose folders of the game directory, then starts the private client against the local server.
# Like "Bezgelor Launcher.bat", the command line holds only the arguments, without the program name.
param([string]$Game = (Join-Path $PSScriptRoot '..\WildStarDebug'), [string]$Server = '127.0.0.1',
      [switch]$Capture)  # start with RenderDoc attached (PrtScn saves a frame)
$ErrorActionPreference = 'Stop'
$Game = (Resolve-Path $Game).Path
$dir = Join-Path $Game 'Client64'
$renderdoc = Join-Path $env:ProgramFiles 'RenderDoc\renderdoccmd.exe'
if ($Capture -and -not (Test-Path $renderdoc)) { throw 'RenderDoc is not installed: winget install BaldurK.RenderDoc' }
$arguments = "/auth $Server /authNc $Server /lang en /patcher $Server /SettingsKey WildStar /realmDataCenterId 9"

python (Join-Path $PSScriptRoot 'ws_mods.py') apply --client $Game
if ($LASTEXITCODE -ne 0) { throw 'Packing the loose files failed, the client was not started.' }

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class DebugClient {
    [StructLayout(LayoutKind.Sequential)] struct StartupInfo { public int cb; public IntPtr a, b, c;
        public int d, e, f, g, h, i, j, k; public short l, m; public IntPtr n, o, p, q; }
    [StructLayout(LayoutKind.Sequential)] struct ProcessInfo { public IntPtr process, thread; public int id, threadId; }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcess(string application, string commandLine, IntPtr pa, IntPtr ta, bool inherit,
        uint flags, IntPtr environment, string directory, ref StartupInfo startup, out ProcessInfo info);
    [DllImport("kernel32.dll", SetLastError = true)] public static extern uint ResumeThread(IntPtr thread);
    public static IntPtr Thread;
    public static int Run(string exe, string arguments, string directory, uint flags) {
        var startup = new StartupInfo(); startup.cb = Marshal.SizeOf(startup);
        ProcessInfo info;
        if (!CreateProcess(exe, arguments, IntPtr.Zero, IntPtr.Zero, false, flags, IntPtr.Zero, directory, ref startup, out info))
            throw new System.ComponentModel.Win32Exception();
        Thread = info.thread;
        return info.id;
    }
}
'@
# Capture: the client starts suspended (flag 4) so RenderDoc is in before it creates its device.
$flags = if ($Capture) { 4 } else { 0 }
$id = [DebugClient]::Run((Join-Path $dir 'WildStar64.exe'), $arguments, $dir, $flags)
if ($Capture) {
    $captures = Join-Path $PSScriptRoot '..\captures'
    New-Item -ItemType Directory -Force $captures | Out-Null
    try { & $renderdoc inject "--PID=$id" -c (Join-Path (Resolve-Path $captures).Path 'wildstar') }
    finally { [void][DebugClient]::ResumeThread([DebugClient]::Thread) }
}
"WildStar64 started (pid $id)"
