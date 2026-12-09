# SAPI (Microsoft Hortense fr-FR) baseline bench. Consistent file-output timing.
# Writes sapi_phraseN.wav + sapi_hortense.json into crates/spike-tts/samples.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.Speech

$repo      = 'E:\Documents\GitHub\AlbertBot'
$sentPath  = Join-Path $repo 'spikes\audio\sentences.json'
$outDir    = Join-Path $repo 'crates\spike-tts\samples'
$tmpDir    = Join-Path $outDir '_sapi_tmp'
$voiceName = 'Microsoft Hortense Desktop'
$indices   = @(0,8,16,5,18)
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

function Get-FirstClause([string]$text) {
    $words = $text -split '\s+'
    $wc = 0; $cut = -1
    for ($i=0; $i -lt $words.Count; $i++) {
        $wc++
        if ($words[$i] -match '[,;:]') { $cut = $i; break }
        if ($wc -ge 10) { $cut = $i; break }
    }
    if ($cut -lt 0) { $cut = $words.Count - 1 }
    return ($words[0..$cut] -join ' ').TrimEnd(',',';',':').Trim()
}

function Get-WavDurationS([string]$path) {
    $fs = [System.IO.File]::Open($path,'Open','Read','ReadWrite')
    try { $br=New-Object System.IO.BinaryReader($fs); $bytes=$br.ReadBytes([int]$fs.Length) } finally { $fs.Dispose() }
    $byteRate=0
    for ($j=12;$j -lt $bytes.Length-16;$j++){
        if ($bytes[$j]-eq0x66-and$bytes[$j+1]-eq0x6D-and$bytes[$j+2]-eq0x74-and$bytes[$j+3]-eq0x20){$byteRate=[BitConverter]::ToUInt32($bytes,$j+8);break}
    }
    for ($i=12;$i -lt $bytes.Length-8;$i++){
        if ($bytes[$i]-eq0x64-and$bytes[$i+1]-eq0x61-and$bytes[$i+2]-eq0x74-and$bytes[$i+3]-eq0x61){
            $size=[BitConverter]::ToUInt32($bytes,$i+4)
            if ($byteRate-gt0){return [double]$size/[double]$byteRate}
        }
    }
    return 0.0
}

$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$synth.SelectVoice($voiceName)
$vi = $synth.Voice
Write-Host ("voice: {0} ({1})" -f $vi.Name,$vi.Culture.Name)
$synth.SetOutputToNull(); $synth.Speak('chauffe')

$sentences = Get-Content $sentPath -Raw -Encoding UTF8 | ConvertFrom-Json
$results = @()
foreach ($idx in $indices) {
    $text = $sentences[$idx]
    $fc = Get-FirstClause $text
    $fcWav = Join-Path $tmpDir ("fc{0}.wav" -f $idx)
    $synth.SetOutputToWaveFile($fcWav)
    $sw=[System.Diagnostics.Stopwatch]::StartNew(); $synth.Speak($fc); $sw.Stop()
    $firstChunkMs=$sw.Elapsed.TotalMilliseconds
    $synth.SetOutputToNull()
    $fullWav = Join-Path $outDir ("sapi_phrase{0}.wav" -f $idx)
    $synth.SetOutputToWaveFile($fullWav)
    $sw2=[System.Diagnostics.Stopwatch]::StartNew(); $synth.Speak($text); $sw2.Stop()
    $fullMs=$sw2.Elapsed.TotalMilliseconds
    $synth.SetOutputToNull()
    $audioS = Get-WavDurationS $fullWav
    $rtf = if ($audioS-gt0){$fullMs/($audioS*1000)}else{[double]::NaN}
    $results += [pscustomobject]@{
        engine='sapi';voice=$vi.Name;idx=$idx;text=$text;first_clause=$fc
        first_chunk_ms=[math]::Round($firstChunkMs,1);full_ms=[math]::Round($fullMs,1)
        audio_s=[math]::Round($audioS,2);rtf=[math]::Round($rtf,3);sample_rate=0
        wav=("sapi_phrase{0}.wav" -f $idx)
    }
    Write-Host ("#{0} first_chunk={1}ms full={2}ms audio={3}s rtf={4}" -f $idx,[math]::Round($firstChunkMs,1),[math]::Round($fullMs,1),[math]::Round($audioS,2),[math]::Round($rtf,3))
}
$synth.Dispose()
Remove-Item $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
$results | ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $outDir 'sapi_hortense.json') -Encoding UTF8
Write-Host "engine,voice,idx,first_chunk_ms,full_ms,audio_s,rtf,wav"
foreach ($r in $results){ Write-Host ("{0},{1},{2},{3},{4},{5},{6},{7}" -f $r.engine,$r.voice,$r.idx,$r.first_chunk_ms,$r.full_ms,$r.audio_s,$r.rtf,$r.wav) }
