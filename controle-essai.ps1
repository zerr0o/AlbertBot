# Controle avant le premier essai. Utiliser l'empreinte du manifeste de CONTROLE.txt,
# conserve hors du kit. Ne lance jamais AlbertBot, ne modifie aucun fichier.
param([string]$Dossier, [string]$Manifeste)
$ErrorActionPreference = 'Stop'

function Refus([string]$fr, [string]$en) {
    [Console]::Error.WriteLine("Refus : $fr / Rejected: $en")
    exit 1
}

# Ne jamais construire un chemin depuis le manifeste ni suivre une jonction.
function Verifier([IO.DirectoryInfo]$dir, [string]$prefix) {
    foreach ($item in $dir.EnumerateFileSystemInfos()) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            Refus 'Lien ou redirection : recopiez hors de OneDrive.' 'Link or redirection: copy outside OneDrive.'
        }
        $nom = $prefix + $item.Name
        if ($item -is [IO.DirectoryInfo]) {
            if (!$dossiers.Contains($nom)) { Refus 'Dossier inattendu.' 'Unexpected directory.' }
            Verifier $item ($nom + '/')
        } elseif (!$nom.Equals('SHA256SUMS.txt')) {
            if (!$attendus.ContainsKey($nom)) { Refus 'Fichier inattendu.' 'Unexpected file.' }
            if ((Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash -ne $attendus[$nom]) {
                Refus 'Contenu modifie.' 'File content changed.'
            }
            [void]$attendus.Remove($nom)
        }
    }
}

try {
    if (!$Dossier -or $Dossier -match '^[\\/]{2}' -or $Manifeste -notmatch '\A[0-9a-f]{64}\z') {
        Refus 'Dossier local et SHA-256 externe requis.' 'Local folder and external SHA-256 required.'
    }
    $path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Dossier)
    $kit = [IO.DirectoryInfo]::new($path)
    if ($kit.FullName -notmatch '^[A-Za-z]:\\' -or $kit.Name -cne 'AlbertBot-Auto') {
        Refus 'Dossier de kit local requis.' 'Local trial kit folder required.'
    }
    $variante = 'Auto'
    if ([IO.DriveInfo]::new($kit.Root.FullName).DriveType -eq [IO.DriveType]::Network) {
        Refus 'Lecteur reseau : utilisez un disque local.' 'Network drive: use a local disk.'
    }
    # Sur un chemin absent, Attributes vaut -1 et simulerait une redirection.
    if (!$kit.Exists) { Refus 'Dossier du kit introuvable ou inaccessible.' 'Trial kit folder missing or inaccessible.' }
    for ($d = $kit; $null -ne $d; $d = $d.Parent) {
        if ($d.Name -eq 'target' -or ($d.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            Refus 'Verifiez le dossier. Copiez hors de OneDrive, des liens et de target.' 'Check the folder. Copy outside OneDrive, links and target.'
        }
    }
    $liste = [IO.FileInfo]::new([IO.Path]::Combine($kit.FullName, 'SHA256SUMS.txt'))
    if (!$liste.Exists -or ($liste.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-FileHash -LiteralPath $liste.FullName -Algorithm SHA256).Hash -ne $Manifeste) {
        Refus 'Manifeste absent ou non conforme.' 'Manifest missing or mismatched.'
    }
    $attendus = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    $dossiers = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($ligne in [IO.File]::ReadAllLines($liste.FullName)) {
        if ($ligne -cnotmatch '^([0-9A-F]{64})  (albertbot\.exe|ESSAI\.txt|espeak-ng-data/[^\\:]+)$') {
            Refus 'Ligne du manifeste invalide.' 'Invalid manifest entry.'
        }
        $nom = $Matches[2]
        $attendus.Add($nom, $Matches[1])
        while ($nom.Contains('/')) {
            $nom = $nom.Substring(0, $nom.LastIndexOf('/'))
            [void]$dossiers.Add($nom)
        }
    }
    $nombre = $attendus.Count
    $exe = $attendus['albertbot.exe']
    if (!$exe -or !$attendus.ContainsKey('ESSAI.txt') -or !$dossiers.Contains('espeak-ng-data')) {
        Refus 'Manifeste incomplet.' 'Incomplete manifest.'
    }
    Verifier $kit ''
    if ($attendus.Count) { Refus 'Fichier manquant.' 'Missing file.' }
    $titre = Get-Content -LiteralPath ([IO.Path]::Combine($kit.FullName, 'ESSAI.txt')) -TotalCount 1 -Encoding UTF8
    if (![string]::Equals($titre, "AlbertBot $variante - Windows x64")) { Refus 'Variante incorrecte.' 'Wrong variant.' }
    Write-Output "OK $variante : $nombre fichiers verifies / files verified. SHA-256 albertbot.exe: $exe"
} catch {
    Refus 'Lecture impossible ou kit invalide.' 'Read failure or invalid kit.'
}
