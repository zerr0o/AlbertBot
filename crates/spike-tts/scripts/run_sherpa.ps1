# Build + run the sherpa-onnx bench with peak-RAM measurement.
param(
    [string]$Type = "pocket",
    [string]$ModelDir = "E:\Documents\GitHub\AlbertBot\models\pocket-tts\fr",
    [string]$RefWav = "E:\Documents\GitHub\AlbertBot\models\pocket-tts\ref\bria.wav",
    [string]$Tag = "fr",
    [string]$Threads = "2",
    [string]$Lang = "en"
)
$ErrorActionPreference='Stop'
$repo='E:\Documents\GitHub\AlbertBot'
$exe=Join-Path $repo 'target\release\bench-sherpa.exe'
$outDir=Join-Path $repo 'crates\spike-tts\samples'

Push-Location $repo
cargo build --release --features sherpa --bin bench-sherpa
if($LASTEXITCODE -ne 0){ Pop-Location; throw "cargo build failed" }
Pop-Location

$argList=@("--type",$Type,"--model-dir",$ModelDir,"--out",$outDir,"--tag",$Tag,"--threads",$Threads)
if($Type -eq "pocket"){ $argList+=@("--ref-wav",$RefWav) }
if($Type -eq "kokoro"){ $argList+=@("--lang",$Lang) }

$psi=New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName=$exe
$psi.Arguments=($argList -join ' ')
$psi.RedirectStandardOutput=$true
$psi.RedirectStandardError=$true
$psi.UseShellExecute=$false
$p=[System.Diagnostics.Process]::Start($psi)
$peak=0
$sw=[System.Diagnostics.Stopwatch]::StartNew()
while(-not $p.HasExited){
    try{ $pr=Get-Process -Id $p.Id -ErrorAction Stop
         if($pr.PeakWorkingSet64 -gt $peak){$peak=$pr.PeakWorkingSet64}
    }catch{}
    Start-Sleep -Milliseconds 40
}
$sw.Stop()
$so=$p.StandardOutput.ReadToEnd(); $se=$p.StandardError.ReadToEnd(); $p.WaitForExit()
Write-Host ("PEAK_WORKING_SET_MB={0:N1} ELAPSED_MS={1:N0} EXIT={2}" -f ($peak/1MB),$sw.Elapsed.TotalMilliseconds,$p.ExitCode)
if($se){Write-Host "--- stderr ---"; Write-Host $se}
if($so){Write-Host "--- stdout ---"; Write-Host $so}
