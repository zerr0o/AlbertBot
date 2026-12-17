$ErrorActionPreference = 'Stop'
$stage = $env:AB_UPDATE_DIR
$digest = $env:AB_UPDATE_SHA
$parent = [Diagnostics.Process]::GetProcessById([int]$env:AB_UPDATE_PID)
$null = $parent.Handle
$root = [IO.Path]::GetDirectoryName($stage)
$archive = [IO.Path]::Combine($stage,'download.zip')
$exe = [IO.Path]::Combine($root,'albertbot.exe')
$data = [IO.Path]::Combine($root,'espeak-ng-data')
if ($parent.MainModule.FileName -ne $exe) { throw 'Unexpected installation' }
function Test-VoiceData {
    try { $attr = [IO.File]::GetAttributes($data) }
    catch [IO.FileNotFoundException] { return $false }
    if (($attr -band [IO.FileAttributes]::ReparsePoint) -or !($attr -band [IO.FileAttributes]::Directory)) {
        throw 'Invalid voice data folder'
    }
    return $true
}
$hadData = Test-VoiceData
foreach ($path in @($stage,$exe,$archive)) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { throw 'Link' }
}
