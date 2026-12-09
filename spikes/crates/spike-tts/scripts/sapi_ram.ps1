# Measure SAPI (System.Speech + Hortense) in-process RAM delta.
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Speech
$base=(Get-Process -Id $PID).WorkingSet64
$s=New-Object System.Speech.Synthesis.SpeechSynthesizer
$s.SelectVoice('Microsoft Hortense Desktop')
$s.SetOutputToNull()
$s.Speak('ouvre le calculateur')
$after=(Get-Process -Id $PID).WorkingSet64
$s.Dispose()
Write-Host ("SAPI_BASE_MB={0:N1} SAPI_AFTER_MB={1:N1} SAPI_DELTA_MB={2:N1} VOICE={3}" -f ($base/1MB),($after/1MB),(($after-$base)/1MB),$s.Voice.Name)
