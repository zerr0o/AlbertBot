# Spike TTS — comparatif moteurs de synthèse vocale FR (AlbertBot)

**Date :** 08/12/2026 · **Machine :** Windows x64, RTX 5080 (GPU occupé ~85 % par basalt → benches CPU), rustc 1.98, MSVC VS2022, cmake 4.0.2, LLVM present.
**Objectif :** choisir le moteur TTS par défaut d'AlbertBot (assistant FR vocal ultra low-latence). **Critère n°1 : latence du premier chunk audio (< 250 ms).**
**Référence :** `PLAN.md` §2 (trait `TtsEngine`, budget latence « 1er PCM TTS 100-250 ms ») et §3 Phase 0 item 3.

## Méthode

- Textes : `spikes/audio/sentences.json` — 4 phrases courtes (idx 0 «ouvre le calculateur», 8 «lance Spotify», 16 «quelle heure est-il», 5 «verrouille l'ordinateur») + 1 longue (idx 18 «je voudrais que tu cherches sur le web les meilleures recettes de tarte aux pommes»).
- **Latence 1er chunk** = temps de synthèse de la *première clause* (coupure virgule ou ≤10 mots, comme le chunker du PLAN). Pour un moteur offline (Piper, SAPI) c'est le temps de produire toute la clause ; pour un moteur streaming (Pocket/sherpa) c'est l'instant du **premier callback audio** (vrai premier PCM).
- **RTF** = temps de synthèse phrase complète / durée audio (< 1 = plus rapide que le temps réel).
- Builds **release**, CPU seul (pas de GPU). Échantillons WAV dans `crates/spike-tts/samples/` (nommage `moteur_phraseN.wav`).
- Code de bench : `crates/spike-tts/` (bins `bench-piper`, `bench-sherpa`) + scripts PowerShell `crates/spike-tts/scripts/`.
- Contrainte repo : tous les fichiers sous `E:\Documents\GitHub\AlbertBot` (modèles dans `models/`, target workspace). Pas de `CARGO_TARGET_DIR` externe.

## Tableau comparatif

| Moteur | Voix FR | 1er chunk (ms, à chaud) | RTF | Taille modèle | RAM | Licence (runtime) | Qualité FR (subjective) |
|---|---|---|---|---|---|---|---|
| **SAPI** (Windows) | Microsoft Hortense Desktop (fr-FR) | ~4-10 (synthèse fichier) | ~0,003 | 0 (integré Windows) | ~+23 Mo (in-process) | MS EULA (voix proprietary, non redistribuable hors Windows) | robotique, monotone |
| **piper-rs 0.2** | fr_FR-siwis-medium | **32-83** | ~0,027-0,033 | 63 Mo | **203 Mo** | crate MIT mais **espeak-ng GPL-3** → binaire GPL-3 | naturelle, claire |
| **piper-rs 0.2** | fr_FR-upmc-medium (sp0 jessica) | **41-75** | ~0,026-0,028 | 77 Mo | **228 Mo** | idem GPL-3 | naturelle |
| **sherpa-onnx 2.0.3 / Pocket TTS** | fr (haex-space, int8) | **2905-6495 ❌** | **2,2-11 ❌** | 375 Mo (int8) | ~2,2 Go | **CC-BY-4.0 + Apache-2.0, sans espeak-ng → permissif** | audio court/suspect |
| **sherpa-onnx 2.0.3 / Kokoro-82M** | **PAS de FR** (EN/zh seulement) | — (sauté) | — | ~82-330 Mo | — | Apache-2.0 (poids) mais espeak-ng GPL-3 | (EN) |
| **Pocket TTS natif** (Kyutai, Python) | fr (multilingue mai 2026) | ~200 (claimed) | — | ~100M param | — | CC-BY-4.0 | — |
| **Kyutai tts-1.6b-en_fr** | fr+en (streaming) | ~220 (claimed) | — | 1,8B param (~3,6 Go fp16) | VRAM GPU | CC-BY-4.0 (poids) | très naturelle |

> Latences « à chaud » = après warmup (init espeak-ng / chargement modèle exclus). Le froid ajoute : chargement modèle + init phonémiseur.

## Détail par moteur

### e) Windows SAPI — Microsoft Hortense (baseline instantanée) ✅ mesuré
- Voice `Microsoft Hortense Desktop` (fr-FR,female) déjà installée. **Aucun modèle à télécharger/charger** (integré Windows).
- Synthèse vers fichier WAV : **1er chunk ~4-10 ms**, phrase complète ~4-8 ms, **RTF ~0,003** (~300× temps réel). (Mesure = rendu fichier, pas la lecture temps réel.)
- Échantillons : `sapi_phrase{0,5,8,16,18}.wav`. Script : `scripts/sapi_bench.ps1`.
- **Licence** : voix Microsoft proprietary, utilise l'API `System.Speech` de Windows. Pas de GPL. Mais la voix **ne peut pas être redistribuée hors Windows** → acceptable en repli local, pas comme voix produit embarquée.
- **Verdict : repli (fallback) instantané**, qualité robotique. Bon pour « à défaut » et test de chaîne audio, pas comme voix par défaut.

### a) piper-rs 0.2 (thewh1teagle) + voix FR ✅ mesuré
- **Fonctionnel en FR.** Modeles `fr_FR-siwis-medium` (63 Mo) et `fr_FR-upmc-medium` (77 Mo, 2 speakers) depuis `rhasspy/piper-voices`.
- **1er chunk (à chaud) : siwis 32-83 ms, upmc 41-75 ms** — sous l'objectif 250 ms. **RTF ~0,027-0,033** (~30-37× temps réel), cohérent avec le PLAN («RTF ~30×»).
- **Froid :** chargement modèle ~0,8 s + init espeak-ng ~1,2 s (one-shot ; ~66 ms si cache disque chaud). À amortir (précharger au démarrage).
- **Bug constaté (à upstreamer) :** piper-rs 0.2 modèle `phoneme_id_map` en `HashMap<char,_>` → **échoue à désérialiser les clés multi-codepoints** (diphthongues EN `aɪ`, `aʊ`, `ɔɪ`, `eɪ`, `oʊ`, 5 clés). Le FR ne les produit pas → on les filtre (`strip_multi_char_phonemes`, sans impact FR). **C'est un blockers de portabilité** pour les modèles EN/diphthongues.
- **Dépendance lourde :** compile **espeak-ng** (cmake, ~10 min au build complet) + `ort` (ONNX Runtime) épinglé `=2.0.0-rc.12`.
- Échantillons : `piper_siwis_phrase*.wav`, `piper_upmc_phrase*.wav`. Scripts : `scripts/run_piper.ps1`, `download_piper.ps1`.
- **Licence : ⚠️ GPL-3.** Le crate est MIT, mais il lie **espeak-ng (GPL-3.0-or-later)** pour la phonémisation → un .exe qui embarque piper-rs est **dérivé de GPL-3** (obligation de source + copyleft). Voix siwis = dataset CC-BY-4.0 (les poids sont permissifs, mais le runtime ne l'est pas).
- **Verdict : très bonne latence FR, mais GPL-3 via espeak-ng** → frein pour une distribution .exe publique. À garder si distribution open-source GPL assumée, sinon écarter au profit d'un moteur permissif.

### b) sherpa-onnx crate officielle 2.0.3 (k2-fsa)
- **Build : PAS de compilation C++.** `sherpa-onnx-sys` (feature `static`, défaut) **télécharge une archive prebuilt** (~127 Mo, `sherpa-onnx-v2.0.3-win-x64-static-MT-Release-lib.tar.bz2`) depuis les GitHub Releases et lie les libs statiques (sherpa-onnx-core, onnxruntime, etc.). Donc le build est rapide (download + link), contrairement à une compile CMake. **Rassure le risque « builds de dépendances C++ » du PLAN.** (Pas de clang requis au build ; `LIBCLANG_PATH` non nécessaire pour sherpa.)
- **TTS supporté en Rust** : `OfflineTts` + configs VITS/Matcha/**Kokoro**/Kitten/ZipVoice/**Pocket**/Supertonic. API streaming : `generate_with_config(text, &GenerationConfig, callback)` où le callback `FnMut(&[f32], f32)->bool` est appelé **à chaque chunk audio** → mesure du vrai 1er PCM.
- **Kokoro-82M FR : ABSENT.** Kokoro v1.0 = anglais seulement (`onnx-community/Kokoro-82M-v1.0-ONNX`, language `[en]`, toutes les voix `af_/am_/bf_/bm_`). Lexiques sherpa : `kokoro_tts_en_lexicon`, `kokoro_tts_zh_en_lexicon` (pas de FR). **Kokoro donc inutile pour le FR** (bench EN possible juste comme référence de latence).
- **Support Piper via sherpa :** Piper = VITS ; sherpa supporte les modèles VITS et des conversions Piper→sherpa existent (ex. `sherpa-onnx-vits-piper-ru-RU-denis-medium`, persan). **Mais pas de modèle Piper FRsherpa prêt à l'emploi** trouvé ; il faudrait convertir le Piper FR (tokens + espeak-ng-data + lexicon) — plus de travail que d'utiliser piper-rs directement. **Donc sherpa n'est pas « plus simple que piper-rs » pour le FR.**
- **Pocket TTS via sherpa : OUI, y compris FR** (voir ci-dessous).
- **Licence crate : Apache-2.0.** Mais Kokoro/VITS passant par espeak-ng → GPL-3 au runtime (sauf Pocket, sans espeak).
- **Verdict : binaire unificateur intéressant** (un seul runtime ONNX pour STT+TTS, build prebuilt), mais pour le FR c'est **Pocket TTS** qui aporta la voix, pas Kokoro/Piper.

### c) Pocket TTS (Kyutai) — FR, CPU, permissif ❌ éliminé (mesuré trop lent)
- **Pocket TTS = TTS ~100M paramètres, CPU-only, streaming (~200 ms 1er chunk annoncé, ~6× temps réel sur MacBook Air M4, 2 cores).** Multilingue depuis mai 2026 : **en, fr, de, pt, it, es** (+ nl).
- **Voie FR Rust practical : `sherpa-onnx`** via l'export **`haex-space/pocket-tts-sherpa-onnx` (dossier `fr/`)** — fichiers au format `OfflineTtsPocketModelConfig` (lm_flow, lm_main, encoder, decoder, text_conditioner, vocab.json, token_scores.json), **375 Mo int8**, licence **CC-BY-4.0**, public (non gated). Base : `KevinAHM/pocket-tts-onnx` `french_24l`.
- **Pocket TTS n'a pas de voix intégrée : cloning de voix** → il faut un **court enregistrement de référence** (`GenerationConfig.reference_audio`). Référence utilisée : `bria.wav` (2,15 Mo). (Le modèle EN csukuangfj2 contient même un `sample_fr_hibiki_crepes.wav`.)
- **Pas d'espeak-ng** : Pocket utilise un tokenizer BPE (`vocab.json`/`token_scores.json`), **pas espeak-ng** → **pas de GPL-3**. Licence permissive (CC-BY-4.0 poids + Apache-2.0 sherpa). **C'est le seul moteur FR natif permissif trouvé.**
- **Bench MESURÉ (sherpa-onnx 2.0.3, `fr/` haex int8, threads=2, CPU, réf `bria.wav`) : ❌ ÉLIMINÉ (latence).**
  - 1er chunk : **2905-6495 ms** (objectif < 250 ms → ~12-26× au-dessus). RTF : **2,2-11** (> 1 = **plus lent que le temps réel**).
  - Chargement modèle 2764 ms ; RAM pic ~2,2 Go ; sample_rate 24 kHz ; `first_chunk == full` (pas de vrai streaming observé).
  - **Audio suspect** : phrases courtes → ~0,3-0,4 s seulement (attendu ~1,5 s) → sortie tronquée/bruitée possible (cf. note haex `bos_before_voice`) ou cloning réf. EN inadapté.
  - Le « ~200 ms / 6× » annoncé par Kyutai est sur **MacBook M4**, pas sur ce CPU Windows ; l'export sherpa `fr/` (24 couches, int8) reste trop lent ici.
- **Verdict : ÉLIMINÉ comme voix par défaut sur cette machine** (trop lent CPU + qualité douteuse), malgré sa licence permissive (unique moteur FR natif permissif trouvé). Une config plus rapide (threads, variante, réf. FR) pourrait être re-testée hors scope MVP.

### d) Kyutai TTS tts-1.6b-en_fr — RECHERCHE SEULEMENT 🔬
- **1,8B paramètres** (le nom dit 1.6b), TTS **streaming texte→audio** EN+FR, architecture Moshi (delayed streams) + codec **Mimi**. Licence poids **CC-BY-4.0**. ~220 ms avant le 1er audio (annoncé), débit 75× temps réel (batché GPU).
- **Runtime requis :** package Python **`moshi`** (PyTorch ≥2.5) **ou** crate Rust **`moshi-server`** (serveur websocket, utilisé par Unmute). Repo `kyutai-labs/delayed-streams-modeling`.
- **Faisable Windows ?** PyTorch CUDA oui, mais pile moshi/Mimi = grade recherche, orientée **serveur GPU** (L40S/H100). **VRAM : 1,8B param ≈ 3,6 Go fp16 + Mimi + activations → plusieurs Go de VRAM, GPU requis**, pas CPU-first. La GPU est déjà ~85 % occupée par basalt → **non compatible** avec la contrainte « préférer CPU, 0 VRAM additionnelle ».
- **Verdict : écarté pour le moteur par défaut** (lourd, GPU, runtime serveur complexe). **Garder en research (phase 4 / évolution duplex)** : c'est le modèle « streaming texte→audio » qui se nourrit directement de la sortie LLM, et Kyutai propose aussi STT FR streaming + Unmute (VAD sémantique) — piste pour le mains libres FR.

## Licence — impact distribution .exe (transversal)

- **espeak-ng = GPL-3.0-or-later** (vérifié : `COPYING` = GNU GPL v3). **Piper et Kokoro phonémisent via espeak-ng** → leur pipeline d'inférence lie du GPL-3.
  - **piper-rs** : crate MIT, mais compile + lie espeak-ng → **binaire dérivé GPL-3**. Distribuer un .exe = obligations GPL (fournir le source, copyleft sur le combined work).
  - **Kokoro (sherpa)** : poids Apache-2.0, mais runtime espeak-ng → GPL-3. (Et de toute façon Kokoro = pas de FR.)
- **Voix Piper FR** : dataset siwis = CC-BY-4.0 (poids permissifs), mais le **runtime espeak-ng reste GPL-3** indépendamment de la licence des poids.
- **Moteur FR permissif trouvé : Pocket TTS** — CC-BY-4.0 (poids Kyutai) + Apache-2.0 (sherpa-onnx), **sans espeak-ng** (tokenizer BPE propre). **Distribution .exe sans copyleft GPL** (juste attribuer CC-BY-4.0).
- **Alternative permissif (hors Rust) : MeloTTS** (myshell-ai, **MIT**, supporte FR) — mais Python/PyTorch, intégration Rust = sidecar/conversion, non benché ici.
- **SAPI** : voix MS proprietary, pas de GPL, mais non redistribuable hors Windows.
- **Reco licence :** si distribution publique/fermée visée → **privilégier Pocket TTS (permissif)**. Si distribution open-source GPL assumée → Piper reste possible.

## RECOMMANDATION

### Verdict MVP — voix par défaut
**`piper-rs` (voix `fr_FR-siwis-medium`) en voix FR par défaut, `SAPI (Hortense)` en repli in-process.**

Pourquoi :
- **Latence** : piper **32-83 ms** 1er chunk à chaud (RTF ~0,03) = **seul moteur FR natif qui tient < 250 ms sur cette machine**. SAPI ~4-10 ms (encore plus rapide mais robotique).
- **Qualité FR** : piper naturelle/claire (siwis, upmc « jessica »). SAPI robotique/monotone.
- **Poids** : piper 63-77 Mo (léger). Pocket 375 Mo.
- **Éliminés** : **Pocket TTS FR mesuré TROP LENT** (1er chunk 2,9-6,5 s, RTF 2,2-11 > 1 = plus lent que le réel, ~2,2 Go RAM, audio court/suspect) malgré sa licence permissive. **Kokoro** : pas de FR. **Kyutai 1.6b** : 1,8B param/GPU/VRAM (phase 4 duplex, pas MVP).

**Point de décision produit (licence)** :
- Distribution **open-source / compatible GPL** → piper par défaut OK (meilleure expérience FR).
- Distribution **fermée / .exe commercial** → **espeak-ng GPL-3 bloque piper**. Alors : (i) **SAPI en défaut distribué** (robotique mais 0 dépendance, 0 GPL, in-process, déjà sur Windows), ou (ii) revisiter un moteur FR permissif (Pocket trop lent CPU ; MeloTTS = Python/torch). **Arbitrage parent/user.**

### Options d'architecture — conflit `ort` (piper-rs rc.12 vs parakeet-rs rc.13+)
Conflit mesuré (parent) : piper-rs 0.2 épingle `ort =2.0.0-rc.12` ; parakeet-rs 0.4.4 (STT retenu) épingle `ort rc.13+` → **les deux ne cohabitent pas dans une même résolution cargo / un même process**. Options :
- **(a) TTS en processus séparé (sidecar)** — piper-rs tourne dans un process TTS dédié ; l'app principale (parakeet/ort rc.13) dialogue en IPC (PCM streamé). ✅ **RECOMMANDÉ.** Isole proprement les deux `ort` ; garde la meilleure latence FR ; le sidecar précharge le modèle au boot (à chaud) ; IPC streamé (pipe/mémoire partagée) → surcoût faible (< 10 ms). Coût : 1 process + plomberie IPC + `cancel` barge-in via IPC.
- **(b) TTS sans `ort`** — **SAPI COM** (zéro ONNX) coexiste in-process avec parakeet (ort). ✅ Bon **repli** (instantané, in-process, 0 GPL). sherpa-onnx embarque son propre onnxruntime (pas la crate `ort`) → pas de conflit de *version* ort, **mais** = 2 runtime ONNX dans 1 process (le PLAN déconseille) + Pocket FR trop lent de toute façon → **pas un défaut FR viable**.
- **(c) piper en subprocess CLI** — CLI piper par appel / persistent. ⚠️ Même isolation que (a) mais risque de rechargement modèle par appel (~0,8 s) sans mode serveur persistant ; il faut de toute façon un sidecar dédié → **(a) strictement meilleur**.
- **(d) [futur] Unifier `ort`** — fork/vendor de piper-rs pour bumper à `ort rc.13+` et partager **un seul** runtime ort avec parakeet (satisfait « tout via ort » du PLAN, process unique). Possible mais exige de tester la compat API ort rc.12→rc.13 ; **hors scope MVP**.

**Architecture recommandée (MVP)** : **piper-rs FR dans un sidecar TTS (option a)** + **SAPI in-process en repli (option b)**. Le sidecar héberge piper (ort rc.12 isolé de l'ort rc.13 de parakeet), warmup au boot, émet des chunks PCM via IPC ; l'app principale coupe via IPC pour le barge-in. Si distribution fermée → SAPI devient le défaut distribué (voir point licence ci-dessus).

### Conception du trait `TtsEngine` (streaming texte → chunks audio)

```rust
#[async_trait]
pub trait TtsEngine: Send {
    /// Sample rate de sortie (Hz) + format. Piper=22050, Pocket/Kokoro=24000 (selon modèle).
    fn sample_rate(&self) -> u32;
    /// Synthétise `text` et émet du PCM via `sink` (chunk par chunk). Retourne quand fini.
    /// `sink` renvoie false pour interrompre (barge-in).
    async fn synthesize(&mut self, text: &str, mut sink: impl FnMut(AudioChunk) -> bool + Send) -> anyhow::Result<()>;
    /// coupe la synthèse en cours + vide la file (barge-in < 50 ms).
    fn cancel(&mut self);
    /// (option) préchauffe le modèle/phonémiseur au démarrage (amortit le froid).
    fn warmup(&mut self);
}

pub struct AudioChunk { pub samples: Vec<f32>, pub sample_rate: u32 } // resample vers taux du device en aval
```

- **Chunker texte → clauses** (avant TTS) : coupure à la 1ère clause (virgule ou 8-12 mots, cf. PLAN), puis clauses suivantes au fil de la génération LLM. On n'envoie au TTS que la **1ère clause** pour le 1er PCM, puis le reste en streaming.
- **1er PCM** = 1er chunk émis par `synthesize` pour la 1ère clause. C'est le horodatage `tts_first_pcm` du PLAN.
- **Impl par moteur :**
  - `PiperEngine` : `synthesize` = espeak phonemes + `piper.create(clause)` (offline) → émet tout le chunk d'un coup (1 callback). `cancel` = drop. **Déploiement recommandé : hébergé dans un sidecar TTS (process séparé, ort rc.12 isolé) ; `synthesize` stream le PCM vers l'app principale via IPC (cf. section archi ort).**
  - `SherpaPocketEngine` : `generate_with_config(clause, gen, callback)` → émet chaque chunk du callback (vrai streaming). `cancel` = callback qui renvoie false.
  - `SapiEngine` : `System.Speech` (sidecar/COM) ou `SpeakAsync` ; repli.
- **Barge-in** : nouvel appui PTT → `cancel()` + vidage de la file cpal (< 50 ms, cf. PLAN).
- **Resample** : TTS (22,05/24 kHz) → taux du périphérique (rubato), cf. PLAN « resample dans les deux sens ».
- **Cache/préchargement** : `warmup()` au démarrage (modèle + espeak) pour que le 1er chunk à chaud (~30-80 ms) s'applique dès le 1er tour.

## Statut de chaque option

| Option | Statut | Raison |
|---|---|---|
| piper-rs FR (siwis/upmc) | **DÉFAUT MVP (voix FR)** | 1er chunk 32-83 ms, RTF 0,03, 63-77 Mo, RAM ~0,2 Go ; via sidecar (ort rc.12) ; GPL-3 à arbitrer |
| sherpa-onnx 2.0.3 (build) | Build OK, **défaut FR non viable** | prebuilt (pas de C++), Apache-2.0 ; mais Pocket FR trop lent CPU + 2e runtime ONNX |
| Pocket TTS FR via sherpa | **ÉLIMINÉ (MVP)** | mesuré : 1er chunk 2,9-6,5 s, RTF 2,2-11 (>1), ~2,2 Go, audio court/suspect → trop lent CPU ; licence permissive non exploitable en l'état |
| Kokoro-82M | **Écarter pour FR** | pas de voix FR (EN/zh seulement) ; espeak-ng GPL |
| SAPI Hortense | **Repli in-process (+ défaut si distribution fermée)** | instantané (~4-10 ms), 0 modèle, +23 Mo in-process, 0 GPL ; robotique + voix non redistribuable hors Windows |
| Pocket TTS natif (Python) | **Research** | gated (kyutai/pocket-tts), Python/torch ; la voie sherpa ONNX suffirait |
| Kyutai tts-1.6b-en_fr | **Research (phase 4/duplex)** | 1,8B param, GPU/VRAM, runtime serveur moshi ; pas compatible CPU/0-VRAM |
| MeloTTS (MIT, FR) | **Research (alternative permissive)** | Python, non benché |

## Échantillons (écoutes possibles)

Dans `crates/spike-tts/samples/` :
- `sapi_phrase{0,5,8,16,18}.wav` — SAPI Hortense.
- `piper_siwis_phrase{0,5,8,16,18}.wav`, `piper_upmc_phrase{0,5,8,16,18}.wav` — Piper FR.
- `sherpa_fr_phrase*.wav` (Pocket FR — écoutés pour confirmer l'élimination : audio court/suspect). Kokoro EN non benché (FR absent).
- JSON : `sapi_hortense.json`, `piper_fr_FR-*.json`, `sherpa_*.json`.

## Bugs / risques constatés
1. **piper-rs 0.2** : `phoneme_id_map: HashMap<char,_>` ne désérialise pas les clés phonemes multi-codepoints (diphthongues EN). Workaround : filtrage (FR OK). **À upstreamer** (passer en `HashMap<String,_>` + tokenisation plus robuste).
2. **espeak-ng GPL-3** : impact distribution pour Piper/Kokoro (voir Licence).
3. **Froid piper** : ~0,8 s chargement modèle + ~1,2 s init espeak-ng (one-shot) → précharger au démarrage.
4. **GPU occupé** : benches CPU seuls (contrainte machine). Pas de mesure GPU.
