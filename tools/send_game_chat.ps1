# Types one chat line into the running WildStar client, as if the player had typed it:
# Enter, the text, Enter. Used by the editor's "Teleport" (server command "!teleport coordinates").
# -DryRun only looks for the window and reports it.
param([Parameter(Mandatory = $true)][string]$Text, [switch]$DryRun)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class GameWindow {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
}
"@
$game = Get-Process WildStar64 -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $game) { Write-Output 'The game window was not found. Start the game first (Play).'; exit 2 }
if ($DryRun) { Write-Output ('Game window found: ' + $game.MainWindowTitle); exit 0 }
$handle = $game.MainWindowHandle
if ([GameWindow]::IsIconic($handle)) { [void][GameWindow]::ShowWindow($handle, 9) }
# A tap on Alt lets this process take the foreground.
[GameWindow]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
[GameWindow]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
[void][GameWindow]::SetForegroundWindow($handle)
Start-Sleep -Milliseconds 250
if ([GameWindow]::GetForegroundWindow() -ne $handle) {
    Write-Output 'The game could not be brought to the front. Click into it once and try again.'
    exit 3
}
# SendKeys treats these as special.
$escaped = [regex]::Replace($Text, '[\+\^%~\(\)\{\}\[\]]', { param($m) '{' + $m.Value + '}' })
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Start-Sleep -Milliseconds 200
[System.Windows.Forms.SendKeys]::SendWait($escaped)
Start-Sleep -Milliseconds 150
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Write-Output ('Sent to the game: ' + $Text)
