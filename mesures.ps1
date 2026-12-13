# mesures.ps1 - resume hors ligne d'un CSV d'essais anonymise (une machine/variante/langue/config).
# Usage : powershell -NoProfile -File mesures.ps1 -Csv chemin.csv
# Sortie : chiffres etiquetes uniquement, aucun verdict. Code 1 = CSV rejete (contenu jamais affiche).
param([string]$Csv)
$ErrorActionPreference = 'Stop'

function Fail([string]$fr, [string]$en) {
    [Console]::Error.WriteLine("Erreur: $fr / Error: $en")
    exit 1
}

if (-not $Csv) { Fail 'parametre -Csv requis' '-Csv parameter required' }

$cols    = 'phase', 'id', 'status', 'queued_ms', 'callback_ms', 'audible_ms', 'clear_ms', 'stop_ms'
$planned = [ordered]@{ cold = 5; warm = 50; esc = 10; barge = 10 }
$metrics = @{ cold = 'queued_ms', 'callback_ms', 'audible_ms'; warm = 'queued_ms', 'callback_ms', 'audible_ms'
              esc  = 'clear_ms', 'stop_ms';                    barge = 'clear_ms', 'stop_ms' }
$statuses = 'ok', 'error', 'silent', 'blocked'

try {
    if (-not (Test-Path -LiteralPath $Csv -PathType Leaf)) { Fail 'fichier introuvable' 'file not found' }
    $lines = @(Get-Content -LiteralPath $Csv -Encoding UTF8)
} catch { Fail 'lecture impossible' 'cannot read CSV' }
if ($lines.Count -lt 2) { Fail 'CSV vide' 'empty CSV' }
# Les comparaisons linguistiques de PowerShell 7 ignorent certains caracteres.
if (![string]::Equals($lines[0], ($cols -join ','))) { Fail 'en-tete inattendu' 'unexpected header' }

$rows = @(); $seen = @{}
for ($i = 1; $i -lt $lines.Count; $i++) {
    $n = $i + 1
    $f = $lines[$i].Split(',')
    if ($f.Count -ne 8) { Fail "ligne $n : nombre de colonnes" "line $n : column count" }
    $r = @{}
    for ($c = 0; $c -lt 8; $c++) { $r[$cols[$c]] = $f[$c] }
    if (-not $planned.Contains($r.phase) -or $r.phase -cnotmatch '^[a-z]+$') { Fail "ligne $n : phase invalide" "line $n : invalid phase" }
    if ($r.id -notmatch '^[1-9][0-9]{0,8}$') { Fail "ligne $n : id invalide" "line $n : invalid id" }
    if (!$statuses.Contains($r.status)) { Fail "ligne $n : status invalide" "line $n : invalid status" }
    $key = "$($r.phase)/$([long]$r.id)"
    if ($seen.ContainsKey($key)) { Fail "ligne $n : id en double" "line $n : duplicate id" }
    $seen[$key] = $true
    foreach ($m in $cols[3..7]) {
        $v = $r[$m]
        if ($v.Length -eq 0) { $r[$m] = $null; continue }
        if ($v -notmatch '^[0-9]{1,9}$') { Fail "ligne $n : $m invalide" "line $n : invalid $m" }
        if ($metrics[$r.phase] -notcontains $m) { Fail "ligne $n : $m hors phase" "line $n : $m not allowed in phase" }
        $r[$m] = [long]$v
    }
    if ($null -ne $r.queued_ms -and $null -ne $r.callback_ms -and $r.callback_ms -lt $r.queued_ms) {
        Fail "ligne $n : ordre audio invalide" "line $n : invalid audio order"
    }
    $rows += [pscustomobject]$r
}

function Pct([long[]]$s) {
    # s trie ; p50 = mediane usuelle, p95 = rang superieur (ceil(0.95*n))
    $k = $s.Count
    $p50 = if ($k % 2) { $s[($k - 1) / 2] } else { ($s[$k / 2 - 1] + $s[$k / 2]) / 2 }
    $p95 = $s[[math]::Ceiling(0.95 * $k) - 1]
    "p50=$p50 p95=$p95"
}

foreach ($p in $planned.Keys) {
    $pr = @($rows | Where-Object { $_.phase -ceq $p })
    $counts = ($statuses | ForEach-Object { $st = $_; "$st=$(@($pr | Where-Object { $_.status -ceq $st }).Count)" }) -join ' '
    Write-Output "phase=$p tentatives=$($pr.Count) prevu=$($planned[$p]) ecart=$($pr.Count - $planned[$p]) $counts"
    $ok = @($pr | Where-Object { $_.status -ceq 'ok' })
    foreach ($m in $metrics[$p]) {
        $vals = @($ok | Where-Object { $null -ne $_.$m } | ForEach-Object { $_.$m } | Sort-Object)
        $stats = if ($vals.Count) { Pct $vals } else { 'p50=NA p95=NA' }
        Write-Output "  phase=$p mesure=$m n_ok=$($ok.Count) n=$($vals.Count) manquants=$($ok.Count - $vals.Count) $stats"
    }
}
$tot = ($statuses | ForEach-Object { $st = $_; "$st=$(@($rows | Where-Object { $_.status -ceq $st }).Count)" }) -join ' '
Write-Output "total tentatives=$($rows.Count) prevu=$(($planned.Values | Measure-Object -Sum).Sum) $tot"
