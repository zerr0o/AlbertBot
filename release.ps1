# Windows x64. Keep build artifacts separate from portable user installations.
# Single deliverable: CUDA built in, NVIDIA DLLs delay-loaded (CPU fallback without them).
param([switch]$Trial)
$ErrorActionPreference = 'Stop'
$variant = 'Auto'
$features = @('--no-default-features', '--features', 'cuda')

Push-Location -LiteralPath $PSScriptRoot
try {
    # Use Cargo's actual output path (also supports a custom target directory).
    $artifacts = cargo build --locked --release -p albertbot --bin albertbot @features --message-format=json-render-diagnostics |
        Where-Object { $_ -match '"executable":"|"reason":"build-script-executed".*#espeak-rs-sys@' } | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'AlbertBot build failed.' }
    $exe = ($artifacts | Where-Object { $_.target.name -eq 'albertbot' }).executable
    $espeak = ($artifacts | Where-Object { $_.reason -eq 'build-script-executed' }).out_dir
    if (!$exe -or !$espeak -or @($exe).Count -ne 1 -or @($espeak).Count -ne 1) { throw 'Missing or ambiguous build outputs.' }

    $reader = (Get-Command llvm-readobj.exe -ErrorAction SilentlyContinue).Source
    if (!$reader) { $reader = Join-Path $env:ProgramFiles 'LLVM\bin\llvm-readobj.exe' }
    # Separate normal (Import) and delay-loaded (DelayImport) DLLs.
    $imports = @(); $delayed = @(); $delay = $false
    foreach ($line in & $reader --coff-imports $exe) {
        if ($line -match '^\s*(Delay)?Import \{') { $delay = [bool]$Matches[1] }
        elseif ($line -match '^\s*Name: (.+\.dll)$') { if ($delay) { $delayed += $Matches[1] } else { $imports += $Matches[1] } }
    }
    if ($LASTEXITCODE -ne 0 -or !$imports) { throw 'Could not read Windows DLL imports.' }
    $nvidia = '^(cu|nv)'
    $gpu = $imports -match $nvidia
    if ($gpu) { throw "NVIDIA DLLs must be delay-loaded (/DELAYLOAD): $gpu" }
    $cuda = $delayed -match $nvidia
    if (!$cuda) { throw 'No delay-loaded CUDA DLL: CUDA build or /DELAYLOAD missing.' }
    Write-Host "$variant runtime imports:" ($imports -match '^(DirectML|MSVCP|VCRUNTIME)') '/ delayed:' $cuda

    if ($Trial) {
        # Never stage a clean-machine test from a folder that might already
        # contain settings, logs, skills, models or an older executable.
        $id = [guid]::NewGuid().ToString('N')
        $null = New-Item -ItemType Directory -Force -Path 'release\essais'
        $null = New-Item -ItemType Directory -Path "release\essais\$id"
        $dir = New-Item -ItemType Directory -Path "release\essais\$id\AlbertBot-$variant"
    } else {
        $dir = New-Item -ItemType Directory -Force -Path "release\AlbertBot-$variant"
    }
    $output = Join-Path $dir.FullName 'albertbot.exe'
    # Piper and Kokoro look for the compiled dictionaries next to the executable.
    $data = Join-Path $espeak 'share\espeak-ng-data'
    Copy-Item -LiteralPath $data -Destination $dir.FullName -Recurse -Force
    foreach ($file in 'fr_dict','en_dict','phondata','phontab','phonindex','lang\roa\fr','lang\gmw\en') {
        $resource = Join-Path $dir.FullName "espeak-ng-data\$file"
        if (!(Get-Item -LiteralPath $resource).Length) { throw "Missing voice resource: $file" }
    }
    Copy-Item -LiteralPath $exe -Destination $output -Force
    $binary = Get-FileHash -LiteralPath $output -Algorithm SHA256
    if ($Trial) {
        # UTF-8 BOM for Notepad on older Windows. No machine name or absolute path.
        $instructions = Get-Content -LiteralPath 'docs\essai-windows.md' -Raw -Encoding UTF8
        $required = ($imports -match '^(DirectML|MSVCP|VCRUNTIME)') -join ', '
        $guide = "AlbertBot $variant - Windows x64`r`nSHA-256: $($binary.Hash)`r`nDLL: $required`r`nCUDA (optionnel / optional): $($cuda -join ', ')`r`n`r`n$instructions"
        [IO.File]::WriteAllText((Join-Path $dir.FullName 'ESSAI.txt'), $guide, [Text.UTF8Encoding]::new($true))
        # A file-only manifest cannot identify empty folders on the receiving PC.
        foreach ($folder in Get-ChildItem -LiteralPath $dir.FullName -Recurse -Directory -Force) {
            if (!(Get-ChildItem -LiteralPath $folder.FullName -Force)) { throw 'Empty folder in trial kit.' }
        }
        $lines = Get-ChildItem -LiteralPath $dir.FullName -Recurse -File -Force | Sort-Object FullName | ForEach-Object {
            $relative = $_.FullName.Substring($dir.FullName.Length + 1).Replace('\', '/')
            if ($_.Extension -eq '.dll' -or ($relative -notin 'albertbot.exe', 'ESSAI.txt' -and !$relative.StartsWith('espeak-ng-data/'))) {
                throw 'Unexpected file in trial folder.'
            }
            $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
            "$hash  $relative"
        }
        $manifest = Join-Path $dir.FullName 'SHA256SUMS.txt'
        # No BOM on the first digest, including under Windows PowerShell 5.1.
        [IO.File]::WriteAllLines($manifest, [string[]]$lines, [Text.UTF8Encoding]::new($false))
        $manifestHash = (Get-FileHash -LiteralPath $manifest -Algorithm SHA256).Hash
        # Keep a reference on the build PC, outside the folder being copied.
        $record = Join-Path $dir.Parent.FullName 'CONTROLE.txt'
        Set-Content -LiteralPath $record -Encoding ASCII -Value @(
            "AlbertBot-$variant $id", "$($binary.Hash)  albertbot.exe", "$manifestHash  SHA256SUMS.txt"
        )
        Write-Host "Private trial / Essai prive: release\essais\$id\AlbertBot-$variant"
        Write-Host 'SHA256SUMS.txt SHA-256:' $manifestHash
    }
    $binary
} finally {
    Pop-Location
}
