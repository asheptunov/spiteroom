<#
gui-shot.ps1 — launch the real rpe-gui.exe, wait for its window, screenshot it, close it.

This drives the ACTUAL native app (not a kittest harness): it starts the built
binary against a catalog, lets it render frames, captures the top-level window's
client area to a PNG, then closes it. Windows-only (Win32 GDI capture).

Usage (from repo root):
  powershell -ExecutionPolicy Bypass -File .claude/skills/run-rpe/gui-shot.ps1 `
    -Bin target/debug/rpe-gui.exe -Catalog <path.rpedb> -Out <shot.png> [-WaitMs 4000]

Exit codes: 0 ok, 2 binary missing, 3 window never appeared, 4 capture failed.
#>
param(
  [string]$Bin = "target/debug/rpe-gui.exe",
  [Parameter(Mandatory=$true)][string]$Catalog,
  [Parameter(Mandatory=$true)][string]$Out,
  [int]$WaitMs = 4000
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $Bin)) { Write-Error "binary not found: $Bin"; exit 2 }

# --- Win32 interop: capture the target window's own device context via PrintWindow. ---
# PrintWindow renders the window into a bitmap directly from its DC, so it works
# even when the window is not foreground and is occluded — unlike CopyFromScreen,
# which just grabs whatever screen pixels sit at the window's coordinates (and
# would capture whatever overlapping window is on top). PW_RENDERFULLCONTENT (2)
# is required for GPU-composited surfaces like eframe's OpenGL (glow) canvas;
# without it PrintWindow returns a blank/black client area.
Add-Type -Namespace Native -Name Win -MemberDefinition @'
  [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
  public struct RECT { public int L, T, R, B; }
  [System.Runtime.InteropServices.DllImport("user32.dll")]
  public static extern bool GetWindowRect(System.IntPtr h, out RECT r);
  [System.Runtime.InteropServices.DllImport("user32.dll")]
  public static extern bool PrintWindow(System.IntPtr h, System.IntPtr hdc, uint flags);
'@ -ReferencedAssemblies System.Drawing

Add-Type -AssemblyName System.Drawing

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = (Resolve-Path $Bin).Path
$psi.Arguments = "`"$Catalog`""
$psi.UseShellExecute = $false
$proc = [System.Diagnostics.Process]::Start($psi)

try {
  # Wait for the main window handle to exist and stabilize.
  $deadline = (Get-Date).AddMilliseconds($WaitMs + 8000)
  while ($proc.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 200
    $proc.Refresh()
  }
  if ($proc.MainWindowHandle -eq 0) { Write-Error "window never appeared"; exit 3 }

  # Let it paint a few real frames (thumbnails/preview decode on background threads).
  Start-Sleep -Milliseconds $WaitMs
  $proc.Refresh()
  $h = $proc.MainWindowHandle

  $r = New-Object Native.Win+RECT
  [void][Native.Win]::GetWindowRect($h, [ref]$r)
  $w = $r.R - $r.L; $ht = $r.B - $r.T
  if ($w -le 0 -or $ht -le 0) { Write-Error "empty window rect"; exit 4 }

  $bmp = New-Object System.Drawing.Bitmap $w, $ht
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc()
  # flags=2 => PW_RENDERFULLCONTENT (needed for the GPU/glow canvas).
  $ok = [Native.Win]::PrintWindow($h, $hdc, 2)
  $g.ReleaseHdc($hdc)
  if (-not $ok) { $g.Dispose(); $bmp.Dispose(); Write-Error "PrintWindow failed"; exit 4 }
  $outFull = [System.IO.Path]::GetFullPath($Out)
  $bmp.Save($outFull, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
  Write-Output "wrote $outFull (${w}x${ht})"
}
finally {
  if (-not $proc.HasExited) {
    $proc.CloseMainWindow() | Out-Null
    Start-Sleep -Milliseconds 500
    if (-not $proc.HasExited) { $proc.Kill() }
  }
}
