# Run an exe and report its peak working set (RAM) + elapsed time.
# Usage: .\run_with_ram.ps1 -Exe <path> -ArgList @('a','b',...)
param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [string[]]$ArgList = @()
)
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $Exe
$psi.Arguments = ($ArgList -join ' ')
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false
$p = [System.Diagnostics.Process]::Start($psi)
$peak = 0
$sw = [System.Diagnostics.Stopwatch]::StartNew()
while(-not $p.HasExited){
    try {
        $proc = Get-Process -Id $p.Id -ErrorAction Stop
        if($proc.WorkingSet64 -gt $peak){ $peak = $proc.WorkingSet64 }
        if($proc.PeakWorkingSet64 -gt $peak){ $peak = $proc.PeakWorkingSet64 }
    } catch {}
    Start-Sleep -Milliseconds 40
}
$sw.Stop()
# drain output
$so = $p.StandardOutput.ReadToEnd(); $se = $p.StandardError.ReadToEnd()
$p.WaitForExit()
Write-Host ("PEAK_WORKING_SET_MB={0:N1} ELAPSED_MS={1:N0} EXIT={2}" -f ($peak/1MB), $sw.Elapsed.TotalMilliseconds, $p.ExitCode)
if($se){ Write-Host "--- stderr ---"; Write-Host $se }
if($so){ Write-Host "--- stdout ---"; Write-Host $so }
