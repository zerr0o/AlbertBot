# Windows PowerShell 5.1 / PowerShell 7. Données factices uniquement, aucun lancement d'AlbertBot.
$ErrorActionPreference = 'Stop'
$shell = if ($PSVersionTable.PSEdition -eq 'Desktop') { "$PSHOME\powershell.exe" } else { "$PSHOME\pwsh.exe" }
$control = "$PSScriptRoot\..\controle-essai.ps1"

# Exécuter le vrai script avec le même interpréteur. Vérifier aussi son code de sortie.
function Run([string]$case, [string[]]$arguments, [int]$expected) {
    # Sous 5.1, une ligne sur stderr ne doit pas interrompre la collecte du code.
    $ErrorActionPreference = 'Continue'
    $lines = @(& $shell -NoProfile -NonInteractive -File @arguments 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne $expected -or !$lines.Count -or ($lines -match 'PRIVE_TEST')) {
        throw "$case : code $LASTEXITCODE (attendu $expected), sortie absente ou donnée divulguée."
    }
    $lines
}

function Inventory($dir) {
    $items = Get-ChildItem -LiteralPath $dir -Force -Recurse | Sort-Object FullName
    $(foreach ($item in $items) {
        $item.FullName
        if (!$item.PSIsContainer) { (Get-FileHash -LiteralPath $item.FullName).Hash }
    }) -join "`n"
}

$zeroWidth = [char]0x200B
$cases = [ordered]@{
    'Auto' = ''; 'relative' = ''
    'old' = 'Local trial kit folder required.'
    'extra' = 'Unexpected file.'
    'extra-dir' = 'Unexpected directory.'
    'missing' = 'Missing file.'
    'changed' = 'File content changed.'
    'manifest' = 'Manifest missing or mismatched.'
    'no-manifest' = 'Manifest missing or mismatched.'
    'wrong-hash' = 'Manifest missing or mismatched.'
    'bad-ref' = 'Local folder and external SHA-256 required.'
    'wrong' = 'Wrong variant.'
    'target' = 'Check the folder. Copy outside OneDrive, links and target.'
    'duplicate' = 'Read failure or invalid kit.'
    'outside' = 'Invalid manifest entry.'
    'incomplete' = 'Incomplete manifest.'
    'junction' = 'Link or redirection: copy outside OneDrive.'
    'absent' = 'Trial kit folder missing or inaccessible.'
    'manifest-name-gap' = 'Unexpected file.'
    'title-gap' = 'Wrong variant.'
}

$root = Join-Path ([IO.Path]::GetTempPath()) ("AlbertBot essai privé PRIVE_TEST-" + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $root
try {
    Write-Output "PowerShell $($PSVersionTable.PSVersion)"
    foreach ($case in $cases.Keys) {
        $variant = if ($case -eq 'old') { 'CPU' } else { 'Auto' }
        $title = if ($case -eq 'wrong') { 'CPU' } else { $variant }
        $dir = "$root\$case\AlbertBot-$variant"
        $null = [IO.Directory]::CreateDirectory("$dir\espeak-ng-data\lang")
        $voice = "$dir\espeak-ng-data\lang\fr"
        $manifest = "$dir\SHA256SUMS.txt"
        [IO.File]::WriteAllText("$dir\albertbot.exe", "PRIVE_TEST $variant")
        $heading = "AlbertBot $title - Windows x64"
        if ($case -eq 'title-gap') { $heading += $zeroWidth }
        [IO.File]::WriteAllText("$dir\ESSAI.txt", "$heading`r`nEssai privé", [Text.UTF8Encoding]::new($true))
        [IO.File]::WriteAllText($voice, 'abc')
        $exe = (Get-FileHash -LiteralPath "$dir\albertbot.exe").Hash
        $entries = @("$exe  albertbot.exe", "$((Get-FileHash -LiteralPath "$dir\ESSAI.txt").Hash)  ESSAI.txt",
                     "$((Get-FileHash -LiteralPath $voice).Hash)  espeak-ng-data/lang/fr")
        switch ($case) {
            'duplicate'  { $entries += $entries[0] }
            'outside'    { $entries += "$exe  ../PRIVE_TEST" }
            'incomplete' { $entries = $entries[0..1] }
        }
        [IO.File]::WriteAllLines($manifest, [string[]]$entries, [Text.UTF8Encoding]::new($false))
        # La référence est conservée à part, avant toute altération de la copie.
        $hash = (Get-FileHash -LiteralPath $manifest).Hash
        $folder = $dir
        switch ($case) {
            'relative'    { $folder = '.\AlbertBot-Auto'; $hash = $hash.ToLowerInvariant() }
            'extra'       { [IO.File]::WriteAllText("$dir\espeak-ng-data\PRIVE_TEST", 'abc') }
            'manifest-name-gap' { [IO.File]::WriteAllText("$dir\SHA256SUMS${zeroWidth}.txt", 'PRIVE_TEST') }
            'extra-dir'   { $null = [IO.Directory]::CreateDirectory("$dir\PRIVE_TEST") }
            'missing'     { [IO.File]::Delete($voice) }
            'changed'     { [IO.File]::WriteAllText($voice, 'abd') }
            'manifest'    { [IO.File]::AppendAllText($manifest, "`r`n") }
            'no-manifest' { [IO.File]::Delete($manifest) }
            'wrong-hash'  { $hash = '0' * 64 }
            'bad-ref'     { $hash = 'PRIVE_TEST' }
            'absent'      { $folder = "$dir\AlbertBot-Auto" }
        }
        $before = Inventory $dir
        $reason = $cases[$case]
        $link = "$dir\link"
        Push-Location -LiteralPath "$root\$case"
        try {
            if ($case -eq 'junction') {
                $null = New-Item -ItemType Directory -Path "$root\empty"
                $null = New-Item -ItemType Junction -Path $link -Target "$root\empty"
            }
            $lines = @(Run $case @($control, '-Dossier', $folder, '-Manifeste', $hash) ([int][bool]$reason))
        } finally {
            Pop-Location
            if ($case -eq 'junction' -and [IO.Directory]::Exists($link)) { [IO.Directory]::Delete($link) }
        }
        if (![string]::Equals((Inventory $dir), $before)) { throw "$case : copie modifiée" }
        if ($lines.Count -ne 1) { throw "$case : sortie inattendue" }
        if ($reason) {
            if ($lines[0] -cnotlike "Refus : ?* / Rejected: $reason") { throw "$case : $($lines[0])" }
        } elseif (!$lines[0].Equals("OK $variant : 3 fichiers verifies / files verified. SHA-256 albertbot.exe: $exe")) {
            throw "$case : variante, inventaire ou empreinte incorrects"
        }
        Write-Output "OK copy $case"
    }

    # CSV de contrôle. Interrompre au premier écart de statistiques ou de diagnostic.
    $measure = "$PSScriptRoot\..\mesures.ps1"
    $header = 'phase,id,status,queued_ms,callback_ms,audible_ms,clear_ms,stop_ms'
    $nominal = @(
        $header
        foreach ($i in 3, 2, 4, 5, 1) { "cold,$i,ok,$(20*$i),$(30*$i),$(40*$i),," }
        foreach ($i in 50..1) { "warm,$i,ok,$i,$($i+1),$($i+100),," }
        foreach ($i in 1..10) { "barge,$i,ok,,,,$(2*$i),$(3*$i)"; "esc,$i,ok,,,,$($i-1),$(2*$i)" }
    )
    $partial = @($header, 'warm,1,ok,0,9,13,,', 'warm,2,ok,,0,,,', 'warm,3,silent,1,,,,',
                 'warm,4,error,332,334,8000,,', 'warm,5,blocked,,,,,', 'esc,1,ok,,,,0,1')

    function Check-Summary($case, [string[]]$data, [string[]]$expected) {
        $csv = "$root\$case.csv"
        [IO.File]::WriteAllLines($csv, $data)
        $result = @(Run $case @($measure, '-Csv', $csv) 0)
        if ($result.Count -ne $expected.Count) { throw "$case : nombre de résultats incorrect" }
        for ($i = 0; $i -lt $expected.Count; $i++) {
            if (!$result[$i].Trim().Equals($expected[$i])) { throw "$case : attendu $($expected[$i])" }
        }
        Write-Output "OK csv $case"
    }
    Check-Summary 'nominal' $nominal @(
        'phase=cold tentatives=5 prevu=5 ecart=0 ok=5 error=0 silent=0 blocked=0'
        'phase=cold mesure=queued_ms n_ok=5 n=5 manquants=0 p50=60 p95=100'
        'phase=cold mesure=callback_ms n_ok=5 n=5 manquants=0 p50=90 p95=150'
        'phase=cold mesure=audible_ms n_ok=5 n=5 manquants=0 p50=120 p95=200'
        'phase=warm tentatives=50 prevu=50 ecart=0 ok=50 error=0 silent=0 blocked=0'
        'phase=warm mesure=queued_ms n_ok=50 n=50 manquants=0 p50=25.5 p95=48'
        'phase=warm mesure=callback_ms n_ok=50 n=50 manquants=0 p50=26.5 p95=49'
        'phase=warm mesure=audible_ms n_ok=50 n=50 manquants=0 p50=125.5 p95=148'
        'phase=esc tentatives=10 prevu=10 ecart=0 ok=10 error=0 silent=0 blocked=0'
        'phase=esc mesure=clear_ms n_ok=10 n=10 manquants=0 p50=4.5 p95=9'
        'phase=esc mesure=stop_ms n_ok=10 n=10 manquants=0 p50=11 p95=20'
        'phase=barge tentatives=10 prevu=10 ecart=0 ok=10 error=0 silent=0 blocked=0'
        'phase=barge mesure=clear_ms n_ok=10 n=10 manquants=0 p50=11 p95=20'
        'phase=barge mesure=stop_ms n_ok=10 n=10 manquants=0 p50=16.5 p95=30'
        'total tentatives=75 prevu=75 ok=75 error=0 silent=0 blocked=0'
    )
    Check-Summary 'partial' $partial @(
        'phase=cold tentatives=0 prevu=5 ecart=-5 ok=0 error=0 silent=0 blocked=0'
        'phase=cold mesure=queued_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA'
        'phase=cold mesure=callback_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA'
        'phase=cold mesure=audible_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA'
        'phase=warm tentatives=5 prevu=50 ecart=-45 ok=2 error=1 silent=1 blocked=1'
        'phase=warm mesure=queued_ms n_ok=2 n=1 manquants=1 p50=0 p95=0'
        'phase=warm mesure=callback_ms n_ok=2 n=2 manquants=0 p50=4.5 p95=9'
        'phase=warm mesure=audible_ms n_ok=2 n=1 manquants=1 p50=13 p95=13'
        'phase=esc tentatives=1 prevu=10 ecart=-9 ok=1 error=0 silent=0 blocked=0'
        'phase=esc mesure=clear_ms n_ok=1 n=1 manquants=0 p50=0 p95=0'
        'phase=esc mesure=stop_ms n_ok=1 n=1 manquants=0 p50=1 p95=1'
        'phase=barge tentatives=0 prevu=10 ecart=-10 ok=0 error=0 silent=0 blocked=0'
        'phase=barge mesure=clear_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA'
        'phase=barge mesure=stop_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA'
        'total tentatives=6 prevu=75 ok=3 error=1 silent=1 blocked=1'
    )

    # Le premier élément est la fin du message attendu, les suivants les lignes du CSV.
    $invalid = [ordered]@{
        'no-param'   = @('-Csv parameter required')
        'no-file'    = @('file not found')
        'no-data'    = @('empty CSV', $header)
        'header'     = @('unexpected header', $header.ToUpperInvariant(), $partial[1])
        'columns'    = @('line 2 : column count', $header, 'cold,3,ok,60,90,120,,,PRIVE_TEST')
        'phase'      = @('line 2 : invalid phase', $header, 'other,1,ok,,,,,')
        'phase-case' = @('line 2 : invalid phase', $header, 'WARM,1,ok,,,,,')
        'id'         = @('line 2 : invalid id', $header, 'barge,0,ok,,,,0,1')
        'duplicate'  = @('line 3 : duplicate id', $header, $partial[1], 'warm,1,silent,,,,,')
        'status'     = @('line 2 : invalid status', $header, 'esc,1,PRIVE_TEST,,,,0,1')
        'negative'   = @('line 2 : invalid queued_ms', $header, 'warm,1,ok,-5,2,1,,')
        'free-text'  = @('line 2 : invalid queued_ms', $header, 'warm,2,ok,PRIVE_TEST,5,7,,')
        'mismatch'   = @('line 2 : audible_ms not allowed in phase', $header, 'esc,1,ok,,,12,1,7')
        'order'      = @('line 2 : invalid audio order', $header, 'cold,2,ok,4,1,,,')
        'status-gap' = @('line 2 : invalid status', $header, "warm,1,o${zeroWidth}k,1,2,3,,")
        'header-gap' = @('unexpected header', "$header$zeroWidth", $partial[1])
        'number-gap' = @('line 2 : invalid queued_ms', $header, "cold,2,ok,$zeroWidth,1,,,")
    }
    foreach ($case in $invalid.Keys) {
        $row = $invalid[$case]
        $csv = "$root\$case.csv"
        if ($row.Count -gt 1) { [IO.File]::WriteAllLines($csv, [string[]]$row[1..($row.Count-1)]) }
        $params = @($measure)
        if ($case -ne 'no-param') { $params += '-Csv', $csv }
        $lines = @(Run $case $params 1)
        if ($lines.Count -ne 1 -or $lines[0] -cnotlike "Erreur: ?* / Error: $($row[0])") {
            throw "$case : refus incorrect"
        }
        Write-Output "OK csv $case"
    }
} finally {
    [IO.Directory]::Delete($root, $true)
}
