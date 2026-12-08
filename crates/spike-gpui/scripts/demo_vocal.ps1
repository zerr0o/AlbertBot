
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$v = $s.GetVoices() | Where-Object { $_.Name -like '*Hortense*' } | Select-Object -First 1
if ($v) { $s.SelectVoice($v.Name) }
Write-Output ("Voix SAPI : " + $s.Voice.Name)
$s.Speak('Bonjour, je suis AlbertBot. Ma fenêtre est maintenant en haut à droite, sans passer sous la barre des tâches.')
$s.Dispose()
Start-Sleep -Milliseconds 400
$p = New-Object Media.SoundPlayer 'E:\Documents\GitHub\AlbertBot\crates\spike-tts\samples\piper_siwis_phrase0.wav'
$p.PlaySync()
Write-Output 'demo terminee'
