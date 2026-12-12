# Compile AlbertBot et pose l'exécutable dans release\AlbertBot.
# L'application télécharge ses modèles et crée ses dossiers au premier lancement.
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot; cargo build --release --features cuda; Pop-Location
if ($LASTEXITCODE -ne 0) { throw "compilation en échec" }
New-Item -ItemType Directory -Force "$PSScriptRoot\release\AlbertBot" | Out-Null
Copy-Item "$PSScriptRoot\target\release\albertbot.exe" "$PSScriptRoot\release\AlbertBot" -Force
