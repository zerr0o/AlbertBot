# Prépare le dossier de release : uniquement ce qu'il faut pour lancer AlbertBot.
# Usage : .\release.ps1            (compile puis copie)
#         .\release.ps1 -NoBuild   (copie seulement)
param([switch]$NoBuild)
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$out = Join-Path $root "release\AlbertBot"

if (-not $NoBuild) {
    Push-Location $root; cargo build --release; Pop-Location
    if ($LASTEXITCODE -ne 0) { throw "compilation en échec" }
}

New-Item -ItemType Directory -Force $out, "$out\models", "$out\skills" | Out-Null
Copy-Item (Join-Path $root "target\release\albertbot.exe") $out -Force
# Modèles : transcription (parakeet) et voix (piper). /XO : ne recopie que le neuf.
robocopy (Join-Path $root "models\parakeet") "$out\models\parakeet" /E /XO /NFL /NDL /NJH /NJS | Out-Null
robocopy (Join-Path $root "models\piper") "$out\models\piper" /E /XO /NFL /NDL /NJH /NJS | Out-Null
# Réglages : gardés s'ils existent déjà dans la release.
if (-not (Test-Path "$out\albertbot.toml")) { Copy-Item (Join-Path $root "albertbot.toml") $out }

$size = (Get-ChildItem $out -Recurse -File | Measure-Object Length -Sum).Sum / 1GB
"Release prête : $out ({0:N2} Go)" -f $size
Get-ChildItem $out | Select-Object Name, Length
