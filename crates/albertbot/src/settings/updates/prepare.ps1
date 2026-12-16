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
foreach ($path in @($stage,$exe,$data,$archive)) {
    if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { throw 'Link' }
}
