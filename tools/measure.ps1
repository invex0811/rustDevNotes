param(
    [Parameter(Mandatory)] [string]$Exe,
    [int]$IdleSeconds = 60
)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class M {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
  public static bool Has(uint pid, string title) {
    bool found = false;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid || !IsWindowVisible(h)) return true;
      var sb = new System.Text.StringBuilder(256); GetWindowText(h, sb, 256);
      if (sb.ToString() == title) { found = true; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
$sw = [Diagnostics.Stopwatch]::StartNew()
$p = Start-Process -FilePath $Exe -PassThru
while (-not [M]::Has([uint32]$p.Id, 'DevNotes')) { if ($sw.ElapsedMilliseconds -gt 30000) { throw 'no window' }; Start-Sleep -Milliseconds 10 }
$startupMs = $sw.ElapsedMilliseconds

Start-Sleep -Seconds ([Math]::Max(0, $IdleSeconds - 30) - [int]($startupMs / 1000))
$p.Refresh(); $cpu1 = $p.TotalProcessorTime; $t1 = $sw.Elapsed
Start-Sleep -Seconds 30
$p.Refresh(); $cpu2 = $p.TotalProcessorTime; $t2 = $sw.Elapsed
$cpuPct = 100 * ($cpu2 - $cpu1).TotalMilliseconds / (($t2 - $t1).TotalMilliseconds * [Environment]::ProcessorCount)

$perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
[pscustomobject]@{
    exe            = Split-Path $Exe -Leaf
    exe_mb         = [Math]::Round((Get-Item $Exe).Length / 1MB, 2)
    startup_ms     = $startupMs
    private_ws_mb  = [Math]::Round($perf.WorkingSetPrivate / 1MB, 1)
    working_set_mb = [Math]::Round($p.WorkingSet64 / 1MB, 1)
    private_mb     = [Math]::Round($p.PrivateMemorySize64 / 1MB, 1)
    threads        = $p.Threads.Count
    idle_cpu_pct   = [Math]::Round($cpuPct, 3)
}
Stop-Process -Id $p.Id -Force
