# Download Piper FR voices into the repo models dir (E:\Documents\GitHub\AlbertBot\models\piper).
$ProgressPreference='SilentlyContinue'
$base='https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR'
$dst='E:\Documents\GitHub\AlbertBot\models\piper'
New-Item -ItemType Directory -Force -Path $dst | Out-Null
$files=@(
  "$base/siwis/medium/fr_FR-siwis-medium.onnx",
  "$base/siwis/medium/fr_FR-siwis-medium.onnx.json",
  "$base/upmc/medium/fr_FR-upmc-medium.onnx",
  "$base/upmc/medium/fr_FR-upmc-medium.onnx.json"
)
foreach($f in $files){
  $name=Split-Path $f -Leaf
  $out=Join-Path $dst $name
  if(Test-Path $out){ Write-Host "exists $name"; continue }
  Write-Host "downloading $name"
  curl.exe -sL $f -o $out
}
Get-ChildItem $dst | Select-Object Name,Length | Format-Table -AutoSize
