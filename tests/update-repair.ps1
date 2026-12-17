# Windows PowerShell 5.1. Vrais fragments de mise à jour, ZIP et dossiers factices sous target.
# Aucun lancement d'AlbertBot ni d'exe : processus parent, signal et redémarrage sont simulés.
param([string]$src = "$PSScriptRoot\..\crates\albertbot\src\settings\updates")
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSEdition -ne 'Desktop') { throw 'Windows PowerShell 5.1 requis.' }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$read = { param($n) [IO.File]::ReadAllText("$src\$n") }
$script = (& $read 'prepare.ps1') + "`n& {`n" + (& $read 'extract.ps1') + "`n}`n" + (& $read 'apply.ps1')
$null = [ScriptBlock]::Create($script)  # même assemblage que install.rs ; erreur de syntaxe = échec

# Seuls les points de contact système sont remplacés. Chaque motif doit apparaître une fois.
foreach ($r in @(
    @('[Diagnostics.Process]::GetProcessById([int]$env:AB_UPDATE_PID)', 'New-FakeParent'),
    @('[Console]::Out.', '$fakeOut.'), @('[Console]::Out.', '$fakeOut.'),
    @('[Console]::ReadLine()', '$fakeIn.ReadLine()'),
    @('function Restart-Albert {', 'function Unused-RealRestart {'))) {
    $i = $script.IndexOf($r[0], [StringComparison]::Ordinal)
    if ($i -lt 0) { throw "Motif absent : $($r[0])" }
    $script = $script.Remove($i, $r[0].Length).Insert($i, $r[1])
}
foreach ($m in 'GetProcessById', '[Console]::', 'function Restart-Albert') { if ($script.Contains($m)) { throw "Motif restant : $m" } }

$prelude = @'
$fakeOut = New-Object IO.StringWriter
$fakeIn = New-Object IO.StringReader $cfg.Signal
function New-FakeParent {
    $p = [pscustomobject]@{ Handle = [IntPtr]1; MainModule = [pscustomobject]@{ FileName = $cfg.Identity } }
    Add-Member -InputObject $p ScriptMethod WaitForExit {
        param($ms)
        $log.Add("wait $ms") > $null
        if ($cfg.Late) { [IO.File]::WriteAllText($cfg.Late, 'homonyme') }
        $true
    }
    $p
}
function Restart-Albert {
    $log.Add('restart ' + [IO.File]::ReadAllText($exe) + ' ' + [IO.Directory]::Exists($data)) > $null
    if ($cfg.FailRestart -and $log.Count -lt 3) { throw 'redémarrage simulé en échec' }
}
'@

$work = [IO.Path]::GetFullPath("$PSScriptRoot\..\target\update-repair-" + [guid]::NewGuid().ToString('N'))
$voice = 'phontab', 'phonindex', 'phondata', 'fr_dict', 'en_dict', 'lang\roa\fr', 'lang\gmw\en'
$userFiles = 'albertbot.toml', 'models\m.bin', 'skills\s\SKILL.md', 'logs\l.txt', 'travail\t.txt'

function Put([string]$path, [string]$text) {
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    [IO.File]::WriteAllText($path, $text)
}
function Inventory($dir) {
    $(foreach ($i in Get-ChildItem -LiteralPath $dir -Force -Recurse | Sort-Object FullName) {
        if ($i.FullName -notlike "$dir\.albert-update-*") {
            $i.FullName.Substring($dir.Length) + '=' + $(if ($i.PSIsContainer) { 'dir' } else { [IO.File]::ReadAllText($i.FullName) })
        }
    }) -join "`n"
}
function Check($case, [bool]$ok, $what) { if (!$ok) { throw "$case : $what" } }

# Cas : données vocales initiales, identité, signal, échec du premier redémarrage, homonyme.
$cases = [ordered]@{
    'avec-donnees'        = @{ Data = $true;  Expect = 'new' }
    'sans-donnees'        = @{ Data = $false; Expect = 'new' }
    'echec-redem-donnees' = @{ Data = $true;  Expect = 'old'; FailRestart = $true }
    'echec-redem-sans'    = @{ Data = $false; Expect = 'old'; FailRestart = $true }
    'homonyme'            = @{ Data = 'file'; Expect = 'refused'; Error = 'Invalid voice data folder' }
    'homonyme-tardif'     = @{ Data = $false; Expect = 'old'; Late = $true }
    'identite'            = @{ Data = $true;  Expect = 'refused'; Error = 'Unexpected installation'; Identity = 'C:\autre\albertbot.exe' }
    'sans-signal'         = @{ Data = $true;  Expect = 'aborted'; Signal = "N`n" }
}
$null = [IO.Directory]::CreateDirectory($work)
try {
    Write-Output "PowerShell $($PSVersionTable.PSVersion)"
    foreach ($case in $cases.Keys) {
        $c = $cases[$case]
        $root = "$work\$case"
        $stage = "$root\.albert-update-4242"
        $exe = "$root\albertbot.exe"
        Put $exe 'MZ-old'
        foreach ($p in $userFiles) { Put "$root\$p" "profil $p" }
        if ('file' -eq $c.Data) { Put "$root\espeak-ng-data" 'homonyme' }
        elseif ($c.Data) { foreach ($v in $voice) { Put "$root\espeak-ng-data\$v" "old $v" } }
        $null = [IO.Directory]::CreateDirectory($stage)
        $zip = [IO.Compression.ZipFile]::Open("$stage\download.zip", 'Create')
        try {
            $entries = [ordered]@{ 'albertbot.exe' = 'MZ-new' }
            foreach ($v in $voice) { $entries["espeak-ng-data/$($v.Replace('\', '/'))"] = "new $v" }
            foreach ($n in $entries.Keys) {
                $w = New-Object IO.StreamWriter ($zip.CreateEntry("AlbertBot/$n").Open())
                try { $w.Write($entries[$n]) } finally { $w.Dispose() }
            }
        } finally { $zip.Dispose() }
        $before = Inventory $root

        $log = New-Object Collections.ArrayList
        $cfg = @{
            Identity = $(if ($c.Identity) { $c.Identity } else { $exe })
            Signal = $(if ($c.Signal) { $c.Signal } else { "Y`n" })
            FailRestart = [bool]$c.FailRestart
            Late = $(if ($c.Late) { "$root\espeak-ng-data" })
        }
        $env:AB_UPDATE_DIR = $stage
        $env:AB_UPDATE_SHA = (Get-FileHash -LiteralPath "$stage\download.zip" -Algorithm SHA256).Hash
        $env:AB_UPDATE_PID = '4242'
        $ps = [PowerShell]::Create()
        $error_ = $null
        try {
            $ps.Runspace.SessionStateProxy.SetVariable('cfg', $cfg)
            $ps.Runspace.SessionStateProxy.SetVariable('log', $log)
            $null = $ps.AddScript($prelude + "`n" + $script + "`n" + '$fakeOut.ToString()')
            $out = $ps.Invoke() -join ''
        } catch { $error_ = $_.Exception.InnerException.Message } finally { $ps.Dispose() }
        $after = Inventory $root
        $restarts = @($log | Where-Object { $_ -like 'restart *' })

        switch ($c.Expect) {
            'refused' {
                Check $case ($error_ -eq $c.Error) "erreur attendue '$($c.Error)', obtenu '$error_'"
                Check $case ($after -ceq $before -and !$log.Count) 'installation modifiée ou action après refus'
            }
            'aborted' {
                Check $case (!$error_ -and !$restarts.Count -and $after -ceq $before) 'abandon incorrect'
                Check $case (![IO.Directory]::Exists($stage)) 'dossier temporaire conservé'
            }
            default {
                Check $case (!$error_) "erreur inattendue : $error_"
                Check $case ($out -ceq "READY$([Environment]::NewLine)") 'signal READY absent'
                Check $case (![IO.Directory]::Exists($stage)) 'dossier temporaire conservé'
                foreach ($p in $userFiles) { Check $case ([IO.File]::ReadAllText("$root\$p") -ceq "profil $p") "profil modifié : $p" }
                if ($c.Expect -eq 'new') {
                    Check $case ($restarts.Count -eq 1 -and $restarts[0] -ceq 'restart MZ-new True') "redémarrage : $restarts"
                    foreach ($v in $voice) { Check $case ([IO.File]::ReadAllText("$root\espeak-ng-data\$v") -ceq "new $v") "voix non remplacée : $v" }
                    Check $case (@(Get-ChildItem -LiteralPath $root -Force).Count -eq 7) 'fichier en trop'
                } else {
                    # Restauration exacte de l'installation précédente, puis redémarrage de l'ancien exe.
                    $expected = if ($c.Late) { $before + "`n\espeak-ng-data=homonyme" } else { $before }
                    if ($c.Late) { $expected = ($expected -split "`n" | Sort-Object) -join "`n"; $after = ($after -split "`n" | Sort-Object) -join "`n" }
                    Check $case ($after -ceq $expected) "restauration inexacte`n$after"
                    $last = $restarts[-1]
                    Check $case ($last -like 'restart MZ-old *') "dernier redémarrage : $last"
                    Check $case ($restarts.Count -eq $(if ($c.FailRestart) { 2 } else { 1 })) "redémarrages : $($restarts.Count)"
                }
            }
        }
        Write-Output "OK $case ($($log -join ', '))"
    }
    Write-Output 'update-repair : tous les cas réussis.'
} finally {
    Remove-Item Env:AB_UPDATE_DIR, Env:AB_UPDATE_SHA, Env:AB_UPDATE_PID -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
