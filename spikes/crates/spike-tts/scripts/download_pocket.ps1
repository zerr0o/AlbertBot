# Download Pocket TTS FR (sherpa-onnx format) + a reference voice wav.
# Source: haex-space/pocket-tts-sherpa-onnx (fr/), reference: csukuangfj2 sherpa pocket EN test wav.
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$dst='E:\Documents\GitHub\AlbertBot\models\pocket-tts\fr'
$refDir='E:\Documents\GitHub\AlbertBot\models\pocket-tts\ref'
New-Item -ItemType Directory -Force -Path $dst | Out-Null
New-Item -ItemType Directory -Force -Path $refDir | Out-Null
$base='https://huggingface.co/haex-space/pocket-tts-sherpa-onnx/resolve/main/fr'
$files=@('lm_flow.int8.onnx','lm_main.int8.onnx','encoder.onnx','decoder.int8.onnx','text_conditioner.onnx','vocab.json','token_scores.json')
foreach($f in $files){
  $out=Join-Path $dst $f
  if(Test-Path $out){ Write-Host "exists $f"; continue }
  Write-Host "downloading fr/$f"
  curl.exe -sL "$base/$f" -o $out
}
# reference voice (short wav) for Pocket voice-cloning
$ref=Join-Path $refDir 'bria.wav'
if(-not (Test-Path $ref)){
  Write-Host "downloading reference bria.wav"
  curl.exe -sL 'https://huggingface.co/csukuangfj2/sherpa-onnx-pocket-tts-int8-2026-01-26/resolve/main/test_wavs/bria.wav' -o $ref
}
Get-ChildItem $dst | Select-Object Name,Length | Format-Table -AutoSize
Get-ChildItem $refDir | Select-Object Name,Length | Format-Table -AutoSize
