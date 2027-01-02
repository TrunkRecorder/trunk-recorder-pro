# The Windows programs, run as people run them (CI's build job):
#
#   packaging/windows/smoke.ps1 <folder with trunk-pro.exe and trunk-pro-launcher.exe> [-Shot menu.png]
#
# The launcher gives an icon by the clock and no console window, and signing out ends the recorder in good
# order; trunk-pro.exe run directly has its log on the console. -Shot: a picture of the screen, its menu open.
param([Parameter(Mandatory)][string]$Dir, [string]$Shot)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct IconId { public uint Size; public IntPtr Window; public uint Id; public Guid Guid; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string cls, string title);
  [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr w, uint msg, IntPtr wp, IntPtr lp, uint how, uint ms, out IntPtr result);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr w, uint msg, IntPtr wp, IntPtr lp);
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref IconId id, out Rect at);
  public static IntPtr Find(string title) { return FindWindowW("TrunkRecorderPro", title); }
  public static long Send(IntPtr w, uint msg, long wp) { IntPtr r; SendMessageTimeoutW(w, msg, (IntPtr)wp, IntPtr.Zero, 0, 25000, out r); return (long)r; }
  public static void Post(IntPtr w, uint msg, long wp, long lp) { PostMessageW(w, msg, (IntPtr)wp, (IntPtr)lp); }
  public static bool HasIcon(IntPtr w) { var id = new IconId { Window = w, Id = 1 }; id.Size = (uint)Marshal.SizeOf(id); Rect at; return Shell_NotifyIconGetRect(ref id, out at) == 0; }
}
'@

function Check($what, $ok) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }
function Until($s, $test) { $end = (Get-Date).AddSeconds($s); while ((Get-Date) -lt $end) { if (& $test) { return $true }; Start-Sleep -Milliseconds 250 }; return $false }
# (Not localhost: Windows tries IPv6 first, and takes 2 s to give it up.)
function Answers($port) { try { (Invoke-RestMethod "http://127.0.0.1:$port/api/version" -TimeoutSec 2).app } catch { $null } }

$work = Join-Path ([IO.Path]::GetTempPath()) "trunk-pro-smoke-$PID"
New-Item -ItemType Directory $work | Out-Null
$recorder = $null
try {
  $launcher = Start-Process "$Dir\trunk-pro-launcher.exe" "--config `"$work\tray.json`" --port 18099 --no-open" -PassThru
  Check 'the launcher ends once it has started the recorder' ($launcher.WaitForExit(15000))
  Check 'the recorder answers' (Until 30 { Answers 18099 })
  $id = (Get-NetTCPConnection -LocalPort 18099 -State Listen).OwningProcess | Select-Object -First 1
  $recorder = Get-Process -Id $id
  Check 'it is trunk-pro.exe' ($recorder.ProcessName -eq 'trunk-pro')
  Check 'it shows no window' ($recorder.MainWindowHandle -eq 0)
  $w = [Win]::Find('Trunk Recorder Pro (tray)')
  Check 'its hidden window is there' ($w -ne 0)
  Check 'its icon is by the clock' (Until 15 { [Win]::HasIcon($w) })
  if ($Shot) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [Windows.Forms.SystemInformation]::VirtualScreen
    # The menu, as a right click opens it (WM_APP + 1, WM_CONTEXTMENU).
    [Win]::Post($w, 0x8001, (($area.Height - 60) * 65536 + $area.Width - 40), 0x1007B)
    Start-Sleep 2
    $picture = New-Object Drawing.Bitmap $area.Width, $area.Height
    [Drawing.Graphics]::FromImage($picture).CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
    $picture.Save($Shot)
    # (Closed: WM_CANCELMODE.)
    [Win]::Post($w, 0x1F, 0, 0)
    Start-Sleep 1
  }
  # Signing out: WM_QUERYENDSESSION, then WM_ENDSESSION.
  Check 'signing out is let go on' ([Win]::Send($w, 0x11, 0) -eq 1)
  [Win]::Send($w, 0x16, 1) | Out-Null
  Check 'the recorder has ended by then' ($recorder.WaitForExit(5000))

  $recorder = Start-Process "$Dir\trunk-pro.exe" "--config `"$work\console.json`" --port 18098 --no-open" -PassThru -NoNewWindow -RedirectStandardError "$work\log.txt"
  Check 'trunk-pro.exe answers, run directly' (Until 30 { Answers 18098 })
  Check 'with no icon' ([Win]::Find('Trunk Recorder Pro (tray)') -eq 0)
  [Win]::Post([Win]::Find('Trunk Recorder Pro'), 0x10, 0, 0)
  Check 'it ends when asked to close' ($recorder.WaitForExit(15000))
  $log = Get-Content "$work\log.txt" -Raw
  Write-Host $log
  Check 'its log is on the console, to the end' ($log -match 'Cleaning up & Exiting')
} catch {
  Get-Content "$work\log.txt" -ErrorAction SilentlyContinue | Write-Host
  throw
} finally {
  if ($recorder -and -not $recorder.HasExited) { $recorder.Kill(); $recorder.WaitForExit() }
  Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
