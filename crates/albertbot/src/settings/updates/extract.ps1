# Embedded fragment. Inputs: $archive, $digest, $stage. Silent; throws on any error.
if ($digest -notmatch '^[0-9a-fA-F]{64}$') { throw 'invalid digest' }
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $digest) { throw 'SHA256 mismatch' }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$root = [IO.Path]::GetFullPath($stage).TrimEnd('\') + '\'
$maxEntries = 5000; $maxFile = 256MB; $maxTotal = 512MB
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    if ($zip.Entries.Count -gt $maxEntries) { throw 'too many entries' }
    $seen = New-Object 'Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    $files = @(); $total = 0L
    foreach ($e in $zip.Entries) {
        $n = $e.FullName
        $dir = $n.EndsWith('/')
        if (!$n.StartsWith('AlbertBot/', 'Ordinal') -or $n.Length -gt 200 -or $n -match '[\x00-\x1f\\:*?"<>|]') { throw "forbidden entry: $n" }
        $rel = $n.Substring(10).TrimEnd('/')
        if (!$seen.Add($n.TrimEnd('/'))) { throw "duplicate entry: $n" }
        $mode = ([long]$e.ExternalAttributes -shr 16) -band 0xF000
        if (($mode -ne 0 -and $mode -ne 0x8000 -and $mode -ne 0x4000) -or ($e.ExternalAttributes -band 0x400)) { throw "link entry: $n" }
        if ($rel -eq '') { if ($e.Length) { throw "bad entry: $n" }; continue }
        foreach ($s in $rel.Split('/')) {
            if ($s -eq '' -or $s -match '^\.+$|[. ]$|^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9]|CONIN\$|CONOUT\$)(\..*)?$') { throw "forbidden name: $n" }
        }
        if ($rel -cne 'albertbot.exe' -and $rel -cne 'espeak-ng-data' -and !$rel.StartsWith('espeak-ng-data/', 'Ordinal')) { throw "unexpected entry: $n" }
        if ($dir) { if ($e.Length -or $rel -eq 'albertbot.exe') { throw "bad entry: $n" }; continue }
        if ($rel -ceq 'espeak-ng-data') { throw "bad entry: $n" }
        if ($e.Length -gt $maxFile) { throw "entry too large: $n" }
        $total += $e.Length
        if ($total -gt $maxTotal) { throw 'archive too large' }
        $files += , @($e, $rel)
    }
    $buf = New-Object byte[] 65536
    foreach ($f in $files) {
        $e = $f[0]
        $dest = [IO.Path]::GetFullPath($root + $f[1].Replace('/', '\'))
        if (!$dest.StartsWith($root, 'OrdinalIgnoreCase')) { throw 'path escape' }
        $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        $in = $e.Open()
        try {
            $out = New-Object IO.FileStream($dest, 'CreateNew', 'Write', 'None')
            try {
                $left = $e.Length
                while (($r = $in.Read($buf, 0, $buf.Length)) -gt 0) {
                    $left -= $r
                    if ($left -lt 0) { throw "size mismatch: $($e.FullName)" }
                    $out.Write($buf, 0, $r)
                }
                if ($left) { throw "size mismatch: $($e.FullName)" }
            } finally { $out.Dispose() }
        } finally { $in.Dispose() }
    }
} finally { $zip.Dispose() }
$exe = $root + 'albertbot.exe'
if (![IO.File]::Exists($exe)) { throw 'albertbot.exe missing' }
$fs = [IO.File]::OpenRead($exe)
try { $b0 = $fs.ReadByte(); $b1 = $fs.ReadByte() } finally { $fs.Dispose() }
if ($b0 -ne 0x4D -or $b1 -ne 0x5A) { throw 'albertbot.exe is not a PE file' }
foreach ($p in 'phontab', 'phonindex', 'phondata', 'fr_dict', 'en_dict', 'lang\roa\fr', 'lang\gmw\en') {
    $i = New-Object IO.FileInfo ($root + 'espeak-ng-data\' + $p)
    if (!$i.Exists -or $i.Length -eq 0) { throw "espeak-ng-data incomplete: $p" }
}
