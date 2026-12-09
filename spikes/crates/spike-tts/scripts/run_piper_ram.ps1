# Run bench-piper with peak-RAM measurement. Params: -Voice, -Speaker (optional), -Tag
param([string]$Voice="fr_FR-siwis-medium",[string]$Speaker="",[string]$Tag="ram")
$ErrorActionPreference='Stop'
$repo='E:\Documents\GitHub\AlbertBot'
$env:PIPER_ESPEAKNG_DATA_DIRECTORY = (Join-Path $repo 'target\release\build\espeak-rs-sys-704cfbaaa4c975ba\out\share')
$exe=Join-Path $repo 'target\release\bench-piper.exe'
$outDir=Join-Path $repo 'crates\spike-tts\samples'
$modelDir=Join-Path $repo 'models\piper'
$argList=@("--model-dir",$modelDir,"--voice",$Voice,"--out",$outDir,"--tag",$Tag)
if($Speaker -ne ""){ $argList+=@("--speaker",$Speaker) }
$psi=New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName=$exe; $psi.Arguments=($argList -join ' ')
$psi.RedirectStandardOutput=$true; $psi.RedirectStandardError=$true; $psi.UseShellExecute=$false
$p=[System.Diagnostics.Process]::Start($psi)
$peak=0; $sw=[System.Diagnostics.Stopwatch]::StartNew()
while(-not $p.HasExited){
    try{ $pr=Get-Process -Id $p.Id -ErrorAction Stop; if($pr.PeakWorkingSet64 -gt $peak){$peak=$pr.PeakWorkingSet64} }catch{}
    Start-Sleep -Milliseconds 30
}
$sw.Stop(); $so=$p.StandardOutput.ReadToEnd(); $se=$p.StandardError.ReadToEnd(); $p.WaitForExit()
Write-Host ("{0}_PEAK_WORKING_SET_MB={1:N1} ELAPSED_MS={2:N0} EXIT={3}" -f $Tag,($peak/1MB),$sw.Elapsed.TotalMilliseconds,$p.ExitCode)
if($se){Write-Host "--- stderr ---"; Write-Host $se}
