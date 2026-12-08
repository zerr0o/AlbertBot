
$ErrorActionPreference = "Continue"
$bench = "E:/Documents/GitHub/AlbertBot/target/release/bench-stt.exe"
$model = "E:/Documents/GitHub/AlbertBot/models/whisper/ggml-base.bin"
$audio = "E:/Documents/GitHub/AlbertBot/spikes/audio/fr30"
$out   = "E:/Documents/GitHub/AlbertBot/spikes/stt/base_cpu_diag2.json"
$log   = "E:/Documents/GitHub/AlbertBot/spikes/stt/base_cpu_diag2.log"
$argsList = @("--model", $model, "--audio", $audio, "--threads", "12", "--out", $out)
$p = Start-Process -FilePath $bench -ArgumentList $argsList -PassThru -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err"
Start-Sleep -Seconds 12
$c1 = $p.CPU
Start-Sleep -Seconds 10
$c2 = $p.CPU
Write-Output ("cores_used=" + [math]::Round(($c2 - $c1) / 10, 2))
$p.WaitForExit()
Write-Output ("exit=" + $p.ExitCode + " cpu_total_s=" + [math]::Round($p.CPU, 1))
