# Rapport spike STT — Phase 0 AlbertBot

**Date** : 2026-12-08 · **Machine** : i9-13900KF (8P+16E, 24 threads), 64 Go RAM, RTX 5080 16 Go (basalt occupe ~13,7 Go → ~2,4 Go VRAM libres), Windows x64, Rust 1.98, CUDA 13.0/12.4.
**Objectif** : choisir le STT pour la boucle PTT française. Cibles : p50 < 1,0 s, p95 < 1,5 s (2 s plafond cas froid), WER le plus bas possible sur commandes vocales FR, empreinte minimale.

## Protocole
- **Corpus** : 30 énoncés FR synthétiques de style commande (« ouvre le calculateur », « mets le volume à cinquante pour cent »…), voix SAPI Microsoft Hortense fr-FR, 22 050 Hz → resample scipy → 16 kHz mono WAV (`spikes/audio/fr30/`). Un énoncé par fichier, phrases simples, sans bruit.
- **Bench** : transcription intégrale (`full`, greedy `best_of: 1`), un segment par fichier, latence mesurée par fichier (ms), charge modèle mesurée une fois (load_ms).
- **WER** : normalisation (minuscules, ponctuation/apostrophes retirées, diacritiques conservés) + Levenshtein au niveau des mots ; WER corpus = Σ erreurs / Σ mots de référence.
- **Builds** : whisper-rs 0.15 (whisper.cpp, GGML_CUDA=ON) en **release** ; parakeet-rs 0.4.4 (ort, ONNX Runtime CPU) — wrapper en debug (l'infrastructure lourde est le C++ d'ONNX Runtime, overhead wrapper négligeable ; à revalider en release au MVP).
- Les mesures CI-dessous sont un **re-run machine calme** (les enfants de spike étaient gelés). Une passe « contaminée » (builds enfants actifs) est archivée en `*_contam.json` pour quantifier l'impact : elle montre ~+30 % sur GPU/CPU whisper, ~+33 % sur parakeet — les décisions ne changent pas.

## Résultats (release, machine calme)

| Config | WER % | avg ms | p50 ms | p95 ms | max ms | load ms |
|---|---|---|---|---|---|---|
| **parakeet TDT v3 — CPU** | **6,8** | **200** | **182** | **269** | 295 | 4801 (one-shot) |
| whisper small — GPU (CUDA) | 10,9 | 380 | 364 | 644 | 660 | 1040 |
| whisper base — GPU (CUDA) | 16,3 | 304 | 249 | 626 | 1199 | 802 |
| whisper base — CPU 12t | 16,3 | 3662 ⚠ | 3863 | 4015 | 4534 | 177 |
| whisper small — CPU 12t | 10,9 | 13750 ⚠ | 14296 | 15225 | 16073 | 536 |

⚠ **Anomalie chemin CPU release whisper** : le debug donnait base_cpu 524 ms / small_cpu 2413 ms ; le release est ~6,5× plus lent sur CPU alors que le GPU release est plus rapide que le GPU debug (304 < 393 ; 380 < 610). Diagnostic : les threads sont bien actifs (mesure d'occupation : 11,42 cœurs sur 12 pendant le run) — ce n'est donc pas `n_threads` qui est ignoré ; l'hypothèse « CMAKE_C_FLAGS_RELEASE sans /O2 » ne suffit pas non plus (le debug est aussi non optimisé et rapide). Anomalie reproductible, non expliquée à ce jour. **Sans impact sur la décision** : whisper CPU n'est pas une voie produit (cible NVIDIA GPU + parakeet CPU déjà 5× sous la cible). À re-investigator (trace cmake, ggml backend) uniquement si whisper CPU redevient une option.

WER debug == WER release (16,3 / 10,9 identiques) : greedy déterministe, textes stables entre profils.

## Analyse
1. **Parakeet TDT v3 (CPU) gagne sur les trois axes** : meilleur WER (6,8 % vs 10,9 % whisper small), latence 5× sous la cible p95 (269 ms), **0 VRAM** (pas de contention avec basalt qui occupe 13,7 Go sur 16) et **0 DLL CUDA** (fonctionne sur toute machine, même sans GPU NVIDIA).
2. **Whisper small GPU** reste une bonne alternative (10,9 %, 380 ms avg) mais : ~1 Go VRAM additionnelle en concurrence avec basalt, DLL CUDA à embarquer/vérifier, WER supérieur.
3. **Whisper CPU** : unusable en l'état (voir anomalie ⚠ ; même en debug, small = 2,4 s > cible).
4. **Footprint** : parakeet = 2,5 Go disque (modèle), whisper small = 488 Mo. Le modèle parakeet sera téléchargé au premier lancement (décision utilisateur), pas embarqué.

## Contraintes architecture découvertes
- **Conflit `ort`** : piper-rs 0.2 épingle ort rc.12 ; parakeet-rs 0.4.4 épingle ort rc.13+. Les deux ne cohabitent pas dans une même résolution cargo. Options produit pour TTS : (a) processus séparé pour le TTS, (b) TTS sans ort (SAPI COM, sherpa-onnx avec son propre onnxruntime), (c) piper en subprocess CLI. À trancher avec le spike TTS.
- **Chargement froid parakeet** : 4,8 s (one-shot au démarrage) → précharger au lancement de l'app ; aucune incidence sur la latence PTT.
- **Artefact corpus synthétique** : ex. « mets le volume à cinquante pour cent » transcrit « Mais le volume à 50 % » (formatage chiffres + homophone). Le WER réel sur parole humaine (bruit, accents, vocabulaire varié) devra être validé avant la fin du MVP — prévoir un jeu d'énoncés réels.
- **Horodatages** : parakeet TDT mode Sentence suffisant pour le PTT (utterance complète) ; le full-duplex/hands-free streaming relèvera de la phase 4 (pile Kyutai / sherpa streaming).

## Décision
**STT = parakeet TDT v3 (0.6B) en CPU**, derrière un trait `SttEngine` (modularité, comme `TtsEngine`). Alternative documentée : whisper small CUDA pour les machines sans contrainte VRAM et les usages utterances longues. Whisper CPU exclu.

## Suites
- [ ] Finaliser le diagnostic de l'anomalie CPU release whisper (note pour le MVP si whisper revient en option).
- [ ] Valider parakeet sur énoncés FR réels (quelques enregistrements microphone) avant MVP.
- [ ] Intégration MVP : `SttEngine` + préchargement modèle au démarrage + gestion du silence (VAD côté app, parakeet TDT n'expose pas de no_speech_prob).
- [ ] Revalider en release build wrapper au MVP.

*Données brutes : `spikes/stt/*.json` (per-file latences + transcriptions), logs `*.log`, versions contaminées `*_contam.json`, summary debug `summary_debug.json`.*
