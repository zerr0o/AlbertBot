# Build + run the Piper bench (siwis + upmc). Locates the compiled espeak-ng-data
# under the workspace target dir and exports PIPER_ESPEAKNG_DATA_DIRECTORY.
$ErrorActionPreference='Stop'
$repo='E:\Documents\GitHub\AlbertBot'
$exe=Join-Path $repo 'target\release\bench-piper.exe'
$modelDir=Join-Path $repo 'models\piper'
$outDir=Join-Path $repo 'crates\spike-tts\samples'

# ensure built
Push-Location $repo
cargo build --release --features piper --bin bench-piper
if($LASTEXITCODE -ne 0){ Pop-Location; throw "cargo build failed" }
Pop-Location

# locate compiled espeak-ng-data (share) under target
$share=Get-ChildItem -Path (Join-Path $repo 'target\release\build') -Directory -Filter 'espeak-rs-sys-*' |
  ForEach-Object { Join-Path $_.FullName 'out\share' } |
  Where-Object { Test-Path (Join-Path $_ 'espeak-ng-data\phondata') } |
  Select-Object -First 1
if(-not $share){ throw "espeak-ng-data not found under target; build first" }
$env:PIPER_ESPEAKNG_DATA_DIRECTORY=$share
Write-Host "PIPER_ESPEAKNG_DATA_DIRECTORY=$share"

& $exe --model-dir $modelDir --voice fr_FR-siwis-medium --out $outDir
Write-Host "=== UPMC (speaker 0 jessica) ==="
& $exe --model-dir $modelDir --voice fr_FR-upmc-medium --speaker 0 --out $outDir
