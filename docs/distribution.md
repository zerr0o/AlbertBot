# Distribution · dépendances critiques / Critical dependencies

> **Décision du propriétaire : essais privés uniquement.** Choix de licence reporté. Ne pas publier de paquet.
> **Owner decision: private testing only.** Licensing is deferred. Do not distribute any build.

**Référence / Baseline :** AlbertBot v0.4.1, commit `2dacf5a`, Windows x64. Relevé du 13 décembre 2026.

Ce registre est un inventaire technique. Ce n'est pas un avis juridique. Il ne garantit aucune conformité.
*This is a technical inventory, not legal advice. It does not claim compliance.*

Sources : [audit-v0.4.1.md](audit-v0.4.1.md) (D1, F1), `Cargo.lock`, sources des crates dans le cache Cargo local, API publiques crates.io, GitHub et Hugging Face. Aucun modèle téléchargé. Aucun binaire de release inspecté pour ce registre.

## 1. Décision du propriétaire / Owner decision

**Bloquant avant toute diffusion. Aucun choix par défaut.**

Le dépôt n'a pas de licence (pas de `LICENSE`, pas de champ `license` dans Cargo). Or `albertbot.exe` lie en statique le code C d'eSpeak NG, sous GPL-3.0-or-later. La crate `espeak-rs-sys` 0.2.0 déclare `MIT`, mais ce champ ne couvre pas le code C qu'elle compile.

Le propriétaire doit choisir entre deux voies :

| Voie / Option | Ce que cela implique | Travail restant |
|---|---|---|
| **A. Licence compatible GPL / GPL-compatible licence** | AlbertBot est diffusé sous une licence compatible avec la GPL-3.0, avec ses sources correspondantes. | Choisir la licence. Vérifier la compatibilité des autres composants livrés. Fournir texte GPL, notices et sources pour chaque binaire diffusé. |
| **B. Remplacement / Replacement** | eSpeak NG sort de l'exécutable. Piper et Kokoro ont besoin d'un autre phonétiseur. | Choisir et évaluer le remplaçant (licence, qualité du français). Mesurer l'effet sur les voix. Un processus séparé reste une diffusion d'eSpeak NG s'il est livré : à faire valider. |

Dans les deux cas :

- Les versions déjà diffusées contiennent aussi eSpeak NG. Leur situation est à traiter.
- Les licences des modèles téléchargés (section 3) restent à traiter. Elles ne dépendent pas de ce choix.
- Une validation juridique externe est recommandée. Ce registre ne la remplace pas.

## 2. Embarqué dans l'exécutable / Built into the executable

| Composant | Version (`Cargo.lock`) | Publiée / Latest (13/12/2026) | Licence déclarée | Source officielle | Preuve |
|---|---|---|---|---|---|
| eSpeak NG via `espeak-rs` / `espeak-rs-sys` | crates 0.2.0 ; code C 1.52.0.1 | crates 0.2.0 ; eSpeak NG 1.52.0 (GitHub, 12/12/2024) | **GPL-3.0-or-later** (code C) ; crate `MIT` | [espeak-ng/espeak-ng](https://github.com/espeak-ng/espeak-ng) | `tts/piper.rs:74`, `tts/kokoro.rs:64` ; `speech.c` ; `build.rs` statique par défaut |
| whisper.cpp / ggml via `whisper-rs` | `whisper-rs` 0.16.0, `whisper-rs-sys` 0.15.0, whisper.cpp 1.8.3 | `whisper-rs` 0.16.0 ; whisper.cpp v1.9.6 (23/11/2026) | MIT (whisper.cpp) | [ggml-org/whisper.cpp](https://github.com/ggml-org/whisper.cpp) | `stt.rs`, feature `cuda` |
| ONNX Runtime via `ort` / `ort-sys` | `ort` 2.0.0-rc.15 ; ORT 1.31.0 | `ort` 2.0.0-rc.15 (pas de stable) ; ORT v1.32.0 (13/11/2026) | MIT (ORT) ; `ort` MIT OR Apache-2.0 | [microsoft/onnxruntime](https://github.com/microsoft/onnxruntime) | `ort-sys/build/download/dist.tsv` |
| `parakeet-rs` | 0.4.4 | 0.5.0 | MIT OR Apache-2.0 | [crates.io/parakeet-rs](https://crates.io/crates/parakeet-rs) | `stt.rs` |
| `gpui` / `gpui-component` | 0.2.2 / 0.5.1 | 0.3.0 / 0.13.0 | Apache-2.0 | [crates.io/gpui](https://crates.io/crates/gpui) | `Cargo.toml` |
| Portage de `py/helper.py` (Supertonic) | — | — | MIT (selon le dépôt) | [supertone-inc/supertonic](https://github.com/supertone-inc/supertonic) | en-tête de `tts/supertonic.rs` |
| Icône `assets/albertbot.*` | — | — | à confirmer | — | origine non documentée |

Les écarts de version ne sont pas des défauts en soi. Une mise à jour avant diffusion demande un nouveau cycle de tests.

## 3. Téléchargé après installation / Downloaded at runtime

Les 37 fichiers de `models.rs::PACKS` (dont la voix anglaise Heart) ont désormais une URL fixée à la révision du dépôt et une empreinte SHA-256. Les données proviennent des 19 empreintes LFS publiées et de 18 petits fichiers hachés localement. Les archives lourdes n’ont pas été retéléchargées pour cette revue. Les fichiers déjà installés sont détectés par taille, pas revérifiés à chaque démarrage.

| Lot / Pack | Dépôt Hugging Face (`main` relevé) | Licence publiée | Point à traiter |
|---|---|---|---|
| `parakeet-int8` (**requis**) | [istupakov/parakeet-tdt-0.6b-v3-onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx) (`37d4d29`) | CC-BY-4.0 | Attribution NVIDIA (modèle d'origine `nvidia/parakeet-tdt-0.6b-v3`) |
| `parakeet` (complet) | [altunenes/parakeet-rs](https://huggingface.co/altunenes/parakeet-rs) (`6dc2932`) | aucune dans la carte | Export tiers : licence à confirmer |
| `whisper-*` (4 lots) | [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) (`5359861`) | MIT | Conversion des poids OpenAI Whisper |
| `piper-siwis` | [rhasspy/piper-voices](https://huggingface.co/rhasspy/piper-voices) (`787e2bd`) | dépôt MIT ; données CC-BY-4.0 | Attribution ; licence du modèle de base `hifi_tts_92` à vérifier |
| `piper-upmc` | idem | données **CC-BY-SA-4.0** | Effet sur les sorties audio à faire valider |
| `piper-tom` | idem | données **AGPLv3** | Effet sur les sorties audio à faire valider |
| `kokoro` | [onnx-community/Kokoro-82M-v1.0-ONNX](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) (`1939ad2`) | Apache-2.0 | Original `hexgrad/Kokoro-82M` |
| `supertonic` | [Supertone/supertonic-3](https://huggingface.co/Supertone/supertonic-3) (`3cadd1e`) | **BigScience OpenRAIL-M** | Restrictions d'usage à présenter à l'utilisateur |

## 4. Prérequis du poste / Host prerequisites

Ces fichiers ne sont pas dans le paquet. Leur absence peut empêcher le démarrage (F1).

| Élément | Origine | Licence si livré un jour | Contrôle |
|---|---|---|---|
| `DirectML.dll` | Copié par `ort-sys` dans `target/`, depuis `cdn.pyke.io` (pas directement Microsoft) | Licence DirectML de Microsoft | Import direct observé dans les binaires de test. Présence sur poste neuf à vérifier. |
| `MSVCP140*.dll`, `VCRUNTIME140*.dll` | Microsoft Visual C++ Redistributable | Conditions du redistribuable VC++ | Poste propre sans outils de développement |
| `cublas64_13.dll` (variante CUDA seulement) | NVIDIA CUDA Toolkit | CUDA EULA | Ne doit pas être importé par la variante CPU |
| `espeak-ng-data` | Arborescence d'eSpeak NG | GPL-3.0-or-later | Copié à côté du binaire par `release.ps1` pour les essais locaux. Phonétisation FR/EN sur poste neuf et notices à vérifier. |

## 5. Services distants / Remote services

Ces services ne sont pas redistribués. Leurs conditions d'usage s'appliquent séparément.

- Fournisseurs compatibles OpenAI : llama.cpp local, Ollama, OpenAI, OpenRouter, Groq (`settings/model.rs`).
- **Mode Codex** (`codex.rs`) : réutilise l'identifiant client public de Codex CLI, l'en-tête `originator: codex_cli_rs` et les jetons locaux de Codex. Risque contractuel à vérifier dans les conditions d'OpenAI. Identifiants non reproduits ici.
- TTS en ligne compatible OpenAI (`settings/voice.rs`).

## 6. Contrôles restants / Remaining checks

1. **Décision A ou B** (section 1), puis notices et sources pour chaque paquet diffusé, y compris les versions passées.
2. Maintenir les révisions et empreintes des 37 fichiers ; valider une reprise interrompue et le rejet d’un fichier altéré.
3. Confirmer la licence de chaque lot sur la révision retenue : `altunenes/parakeet-rs`, `hifi_tts_92`, Whisper (carte MIT contre carte OpenAI Apache-2.0).
4. Afficher licence et attribution avant chaque téléchargement, ou fournir un fichier d'attributions.
5. Faire valider l'effet de CC-BY-SA (UPMC), AGPLv3 (Tom) et OpenRAIL-M (Supertonic) sur l'usage et les sorties audio.
6. Inspecter les imports du paquet réellement distribué (CPU et CUDA). Ne livrer aucune DLL tierce sans vérifier ses droits.
7. Tester `espeak-ng-data` sur un poste Windows neuf.
8. Confirmer l'origine de l'icône.
9. Vérifier les conditions OpenAI pour le mode Codex.
10. Exclure `target/release/tts-sidecar.exe` de toute release : aucune source suivie ne lui correspond.
11. Revoir les versions publiées (section 2) avant chaque diffusion et noter les écarts acceptés.
