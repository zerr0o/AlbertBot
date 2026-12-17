$oldExe = [IO.Path]::Combine($stage,'previous.exe')
$oldData = [IO.Path]::Combine($stage,'previous-data')
$newExe = [IO.Path]::Combine($stage,'albertbot.exe')
$newData = [IO.Path]::Combine($stage,'espeak-ng-data')
[Console]::Out.WriteLine('READY')
[Console]::Out.Flush()
if ([Console]::ReadLine() -ne 'Y' -or !$parent.WaitForExit(30000)) {
    [IO.Directory]::Delete($stage,$true)
    exit 1
}
function Restart-Albert {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $root
    $start.UseShellExecute = $false
    $null = [Diagnostics.Process]::Start($start)
}
$swapped = $false
$moved = $false
try {
    if ((Test-VoiceData) -ne $hadData) { throw 'Voice data changed during installation' }
    if ($hadData) { [IO.Directory]::Move($data,$oldData) }
    [IO.Directory]::Move($newData,$data)
    $moved = $true
    [IO.File]::Replace($newExe,$exe,$oldExe)
    $swapped = $true
    Restart-Albert
} catch {
    # Keep the backup if rollback itself fails.
    if ($swapped) { [IO.File]::Replace($oldExe,$exe,$newExe) }
    if ($moved) { [IO.Directory]::Move($data,$newData) }
    if ([IO.Directory]::Exists($oldData)) { [IO.Directory]::Move($oldData,$data) }
    Restart-Albert
}
[IO.Directory]::Delete($stage,$true)
