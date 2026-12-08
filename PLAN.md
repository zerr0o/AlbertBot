# AlbertBot — Assistant de bureau IA vocal, ultra low-latence
## Plan d'attaque v2 — intègre la revue critique (Fable 5.2, mesures réelles, 08/12/2026)

**Cible** : `.exe` autonome Windows x64, GPU NVIDIA (RTX 5080 16 Go), UI Rust + GPUI,
boucle STT → LLM → TTS entièrement en streaming, tool calling + MCP, pilotage de l'ordinateur.
PTT instantané, réponse la plus rapide possible, empreinte ressources minimale.

**Verdict de la revue critique : 6/10, GO conditionnel.** Les corrections ci-dessous sont intégrées.
**Décision utilisateur (finale) : suivre les recommandations de la revue ; Moshi abandonné (anglais seulement) ;
le pipeline français est la voie ; l'évolution duplex/hands-free = pile Kyutai FR (phase 4).**
Conditions avant phase 1 : budget de latence corrigé + discipline de cache, STT tranché ✅ (spike 08/12 : parakeet TDT v3 CPU ;
réserve : valider sur énoncés réels), conception audio écrite. Conditions avant phase 2 : coordonnées 0–1000 + ordre de grounding,
permissions T0/T1/T2 avec confirmation physique, suite de tâches comme critère de sortie.

---

## 1. État des lieux (vérifié, 08/12/2026)

### Machine
- GPU RTX 5080 16 Go (CUDA UMD 13.5), **VRAM réelle : ~13,7-13,8 Go utilisées par basalt → ~2,4-2,6 Go libres**, GPU à 95 %.
- CPU i9-13900KF (24 cœurs), 64 Go RAM. CUDA Toolkit 13.0 + 12.4 installés, CMake 4.0.2, **pas de clang dans le PATH** (risque de build).
- Rust 1.98 / cargo. Dossier projet vide au départ.

### basalt = cerveau principal déjà chargé (mesures de la revue)
- API OpenAI-compatible `http://127.0.0.1:8080/v1`, modèle `qwen4-35b-a3b` (contexte 262K, texte+image).
- **TTFT mesuré** (system ~1500 mots + 14 schémas d'outils ≈ 6 000 tokens, stream) :
  - préfixe **froid**, `reasoning_effort: none` : **0,8 à 1,16 s** ;
  - préfixe **chaud** (cached_tokens ≈ 5 964) : **80 à 170 ms** ; conversation 4 tours : 82-110 ms, cache conservé ;
  - changer d'effort (`none`→`low`) crée une **autre entrée de cache** (813 ms, cached 0) ;
  - `low` chaud : 1er token raisonnement 96 ms / 1er token contenu 207 ms ; `low` froid : 1,3 s ;
  - **amorçage** (`max_tokens: 1` puis vraie requête) : 794 ms puis **143 ms** ;
  - sonde pendant une génération de 700 tokens : 1,1 s (cache manqué), débit concurrent ~150 tok/s ;
  - un préfixe chaud peut redevenir froid après ~3 min / ~150 requêtes (cause non établie ; basalt sert aussi Studio).
- Génération ~240 tok/s (court prompt), tool calling natif OK, champs `status`/`asleep` sur `/v1/models`,
  options serveur : `reasoning_effort`, `reasoning_budget_tokens`, `idle-sleep`, `idle-unload`, `min-free-vram-mib`, grammaires.
- **Images** : 1280×720 ≈ 930 tokens (0,75-0,9 s froid, ~200 ms chaud) ; 2560×1440 natif ≈ 3 650 tokens (1,9 s froid).
  → **toujours réduire à ≤ 1280 px** (40/40 grounding, 4× moins de tokens que le natif).
- **Grounding mesuré** (boutons texte 9 pt, positions connues, une requête par bouton, effort none) :
  - coordonnées en **pixels de l'image** : 34/48 puis 29/48 (échecs = réponses en 0-1000 sur un ou deux axes) ;
  - coordonnées **normalisées 0-1000** : **48/48** (erreur max 2,8 px) à 1280×720 ; 39/40 natif 1440p ; 40/40 réduit (erreur max 7 px).
  - Limite du test : UI synthétique propre → à refaire en spike avec de vraies captures d'apps.

### Référence computer use (PrimeAgentGUI — lecture seule, interdiction de modification)
- Worker PowerShell JSON-lines (`status|windows|observe|act|stop`), capture GDI `CopyFromScreen` ≤ 2000 px / ≤ 6 Mo,
  `SendInput` (souris + clavier, `KEYEVENTF_UNICODE`), `EnumWindows`/`GetWindowRect`/`SetForegroundWindow`,
  `RegisterHotKey` stop d'urgence `Ctrl+Alt+Shift+F10`, overlay.
- Garde-fous à reprendre : bail mono-détenteur, fraîcheur de frame (`expectedFrame`), garde de focus par action,
  génération de stop, limites dures (≤ 20 actions/batch, texte ≤ 2000, wait ≤ 5000 ms, touches ≤ 8, chemin ≤ 20 points, scroll ≤ 100).
- PrimeAgentGUI ne fait que du STT (Groq/whisper local) — AlbertBot va plus loin (PTT, TTS, agent, MCP).

### Écosystème Rust vérifié (crates.io, 08/12/2026)
| Besoin | CHOIX | Alternative / note |
|---|---|---|
| UI | `gpui` 0.2.2 + `gpui-component` 0.13 (GPUI Kit, longbridge/gpui-kit, 22k★, actif) | spike 1 j max ; repli egui ou HUD Win32 |
| MCP | `rmcp` 3.12.1 (SDK **officiel** MCP) | rust-mcp-sdk |
| Audio I/O | `cpal` 0.18 + `rubato` (resample) ; `rodio` 0.23 option | AEC : `sonora` 0.3 (pur Rust, 1.7M dl) ou `aec3` 0.5 |
| PTT | **fait maison via `windows` 0.101** : Raw Input `RIDEV_INPUTSINK` (~150 l.) | `win-hotkeys` 0.5.1 figé depuis 05/2025, 13,8k dl : éviter ; hook LL en secours |
| Capture | DXGI duplication / GDI à la demande ; `windows-capture` 2.0.1 utile pour attendre la **stabilité** de l'écran | |
| STT | **TRANCHÉ (spike 08/12/2026, `spikes/stt/REPORT.md`) : `parakeet-rs` 0.4.4 (Parakeet TDT v3) en CPU** — WER 6,8 %, avg 200 ms, p50 182 ms, p95 269 ms, 0 VRAM, 0 DLL CUDA. Alternative : whisper-rs CUDA small (WER 10,9 %, avg 380 ms). Whisper CPU exclu (anomalie release documentée) | `sherpa-rs` 0.6.8 figé depuis 10/2025 : préférer la crate officielle sherpa-onnx ; `silero-vad-rs` figé (04/2025, 3,6k dl) → VAD via sherpa-onnx ou ort |
| TTS | **TRANCHÉ (spike 08/12, `crates/spike-tts/REPORT.md`) : `piper-rs` 0.2 voix `fr_FR-siwis-medium` = voix FR par défaut** (32-83 ms 1er chunk à chaud, RTF ~0,03, RAM 203 Mo) derrière un trait `TtsEngine`, **en sidecar TTS (processus séparé)** pour isoler ort rc.12 vs rc.13+ (STT parakeet), PCM IPC <10 ms + cancel barge-in ; **SAPI Hortense = repli in-process** (4-10 ms, robotisée, non redistribuable) | Pocket FR **éliminé** (2,9-6,5 s, RTF 2,2-11, RAM 2,2 Go) ; Kokoro = EN seul ; Kyutai TTS en_fr = phase 4 ; MeloTTS (MIT, Python) = research permissive. **GPL-3 (espeak-ng) arbitré le 08/12/2026 : usage personnel sans distribution → non applicable, piper confirmé défaut** |
| Asynchrone | `tokio` 1.54 | smol |

### Moshi / full-duplex — fait de la revue
- **Moshi ne parle qu'anglais** (FAQ officielle kyutai-labs/moshi : « At the moment no. Moshi only speaks English »).
  Le plan v1 qui disait EN/FR était faux. **Moshi est donc exclu pour une conversation en français**, VRAM ou pas.
  (~24 Go VRAM sans quantification, Windows non officiel, backend Rust+CUDA existe quand même.)
- **La vraie piste Kyutai pour le FR** (open-source, à évaluer phase 4) :
  - **Kyutai STT** : streaming EN/**FR** avec détection **sémantique de fin de tour** (Unmute) — répond au point faible du mains libres ;
  - **Kyutai TTS (tts-1.6b-en_fr)** : premier TTS **streaming en entrée texte** (on peut le nourrir au fil de la génération du LLM) ;
  - **Pocket TTS** : tout petit TTS CPU, 6 langues dont FR (05/2026) ;
  - **Unmute** : détection de tour (turn-taking). Coût VRAM à vérifier ; intégration Rust = sidecar Python ou conversion, à étudier.
- **Décision utilisateur (finale)** : **Moshi abandonné** (anglais seulement). Le pipeline français est la voie principale.
  L'évolution « duplex / mains libres » = pile Kyutai FR (STT streaming + Unmute + TTS en_fr), phase 4.
  Le trait `DuplexEngine` reste prévu dans l'architecture pour cette évolution.

---

## 2. Architecture (v2)

```
                 ┌───────────────────────── AlbertBot.exe (Rust, GPUI) ─────────────────────────┐
 mic toujours ouvert│ Raw Input PTT (clavier/souris/StreamDeck) → ring buffer pré-roll 200-300 ms │
 (cpal/WASAPI +     │        │ keyup → post-roll 150-200 ms → STT (choix au spike : CPU ou GPU)   │
 IMMNotification)   │        ▼ transcript                                                        │
                 │  ORCHESTRATEUR (tokio) — tool loop — outils natifs :                          │
                 │    1) déterministes (launch_app, open_url, focus_window, hotkey, presse-papiers)│
                 │    2) UIA texte (id|rôle|nom|bbox → Invoke/Value pattern)                     │
                 │    3) capture ≤1280 px, coordonnées normalisées 0-1000                        │
                 │    4) Set-of-Marks seulement en dernier recours                               │
                 │  rmcp → serveurs MCP (liste blanche par outil)                                │
                 │        │ SSE streaming, effort unique `none`, préfixe stable, amorçage keydown │
                 │        ▼                                                                      │
                 │  CERVELLE : BrainProvider OpenAI-compatible (basalt défaut ; llama/ollama/cloud)│
                 │        │ tokens │ screenshots (image input, ≤1280 px)                          │
                 │        ▼ coupe à la première clause (virgule ou 8-12 mots)                     │
                 │  TTS : trait TtsEngine — Piper défaut │ Kyutai/Pocket/Kokoro en options │ SAPI repli│
                 │        ▼                                                                      │
                 │  lecture cpal + barge-in = nouvel appui PTT (<50 ms) ; Échap stop              │
                 │  UI gpui : HUD (NOACTIVATE, click-through, exclu des captures) + fenêtre      │
                 │  Sécurité : permissions T0/T1/T2 appliquées en RUST, confirmation physique T2  │
                 └────────────────────────────────────────────────────────────────────────────────┘
```

### Budget de latence corrigé (release → 1er mot audible) — cibles : p50 < 1,0 s, p95 < 1,5 s, plafond 2 s (cas froid)
| Étape | v1 | v2 corrigé |
|---|---|---|
| Post-roll après release | absent | 120-200 ms |
| STT final | < 400 ms | **200 ms avg / p95 269 ms (parakeet CPU, mesuré)** |
| TTFT cerveau | < 800 ms | **100-170 ms chaud, 800-1150 ms froid (mesuré)** |
| 1re clause (15-25 tokens) | absent | 60-100 ms |
| 1er PCM TTS | < 300 ms | **32-83 ms mesuré (piper siwis à chaud) + IPC sidecar <10 ms** |
| Sortie audio | absent | 20-50 ms (+150-250 ms Bluetooth) |
| **Total** | < 2 s | **~0,6-1,0 s chaud, ~1,4-1,9 s froid** |

### Discipline de cache (contrainte de conception, pas juste une mitigation)
1. **Amorcer le préfixe à l'appui de la touche PTT** (`max_tokens: 1`) : l'utilisateur parle > 1 s, la vraie requête part **chaude**.
2. **Préfixe stable à l'octet** : outils triés et figés ; **aucune** heure/fenêtre active dans le system prompt ; ce contexte va dans le dernier message utilisateur.
3. **Un seul `reasoning_effort` sur le chemin vocal (`none`)** ; si `low` est utilisé pour les étapes computer use, amorcer les deux entrées.
4. **Élaguer les images par lots à une frontière de tour** (garder 1-2 images dans l'historique) : toute modification en milieu d'historique invalide le cache à partir de ce point.
5. Surveiller la dégradation de cache (~3 min / ~150 requêtes observées) : re-amorçage périodique ou sonde `max_tokens: 1`.
6. Vérifier `status`/`asleep` sur `/v1/models` avant chaque requête ; si `idle-unload` a déchargé le modèle, le rechargement (13 Go) prend des dizaines de secondes → **le HUD doit le dire**.

### Chaîne vocale — conception audio (condition avant phase 1)
- **Flux d'entrée toujours ouvert** (WASAPI shared) + ring buffer avec **pré-roll 200-300 ms** (même en PTT), **post-roll 150-200 ms** après release. Option pré-roll désactivable (Bluetooth : ouvrir le micro bascule le casque en profil mains libres, 1-2 s + son dégradé).
- **Appuis < ~250 ms ignorés** (anti-dérive).
- **Barge-in par défaut = nouvel appui PTT** : coupe le TTS et vide la file en < 50 ms, **aucun AEC requis**.
- Barge-in VAD : **seulement en mains libres**, avec AEC (`sonora` ou `aec3`) ; référence = notre PCM TTS ou loopback WASAPI. Sans AEC : mode half-duplex assumé.
- **Mains libres** : le délai de fin de parole s'ajoute à la latence → STT **spéculatif** lancé à ~250 ms de silence, validé à ~550 ms.
- Périphériques : `IMMNotificationClient` via la crate `windows` (changement/retrait de device) ; reconstruction du flux sur erreur et après sortie de veille ; **détection de flux tout à zéro** (micro coupé / permission Windows refusée → erreur dans le HUD).
- Callbacks audio **sans allocation ni verrou** : file SPSC ; threads STT et TTS séparés avec priorité MMCSS ; resample dans les deux sens : micro 44,1/48 kHz → 16 kHz ; TTS (Piper 22,05 kHz) → taux du périphérique.
- **Anti-hallucination whisper** : porte VAD, durée minimale, seuils `no_speech_prob`/logprob, `language` fixé (pas d'auto-détection), `initial_prompt` avec le vocabulaire utile, `audio_ctx` proportionnel à la durée, `no_timestamps`, `single_segment`, pas de repli de température.
- **Filtre texte avant TTS** : retirer markdown, emojis, blocs de code, URLs ; prompt système « style oral » ; nombres/dates normalisés.
- Tours avec outils : **aucun son pendant les appels** ; earcon à la release ; si la chaîne d'outils dépasse ~1,5 s, accusé de réception **pré-synthétisé** (« Je regarde »).

### Computer use — contrat de coordonnées et ordre de grounding (condition avant phase 2)
- **Schéma d'outil en coordonnées normalisées 0-1000** (mesure : 48/48 vs 34/48 en pixels ; re-confirmé par spike-io sur vraies captures : 12/12 normalisé vs 11/12 pixels sur cibles nettes). Conversion en pixels physiques en Rust depuis le rectangle de la frame (DPI 125 %, origines négatives multi-écran — coordonnées physiques).
- Ordre de grounding : **1)** outils déterministes sans vision (`launch_app`, `open_url`, `focus_window`, `hotkey`, presse-papiers) → **2)** UIA en texte : liste compacte `id|rôle|nom|bbox`, action par id (`InvokePattern`/`ValuePattern`), **pas d'image** (évite ~0,9 s d'encodage) → **3)** capture ≤ 1280 px avec coordonnées normalisées → **4)** Set-of-Marks seulement si 2 et 3 échouent.
- UIA : thread dédié, `CacheRequest`, fenêtre au premier plan seulement, plafond ~150 éléments, timeout ~300 ms (les arbres de navigateurs/Electron peuvent prendre des secondes). Mesuré spike-io : `ControlFromHandle` 1-31 ms, walk complet 34-77 ms ; walk complet Explorateur (348 éléments) = 248 ms → garder le plafond. **Découverte Electron : Discord (a11y Chromium désactivée par défaut) n'expose que ~12 éléments UIA → grounding UIA impossible sur les apps Electron/WebView2 → vision seule ou Set-of-Marks pour elles.**
- Portage Rust natif des garde-fous de la référence (bail, frame, focus, génération, hotkey urgence, limites dures).

### Politique de sécurité (condition avant phase 2) — appliquée en RUST, jamais dans le prompt
- **T0 lecture** : libre. **T1 actions réversibles** : libres. **T2 confirmation obligatoire** : terminal, boîte Exécuter, suppression, envoi de message, paiement, champ mot de passe (`IsPassword` en UIA), installation, réglages système.
- Confirmation T2 : le HUD affiche l'action exacte ; l'utilisateur confirme par la **touche PTT physique + un « oui »**. **Jamais par VAD seul en mains libres** (une vidéo ou le TTS peut dire « oui » — injection de prompt).
- Après un stop ou une erreur en milieu de batch : **toujours relâcher les touches et boutons maintenus**.
- Détecter une **entrée physique de l'utilisateur** pendant une action (événements non injectés, filtre `LLKHF_INJECTED`/Raw Input non-injecté) → mise en pause de l'agent.
- **Détection de boucles** : même action 3 fois → arrêt et question à l'utilisateur.
- **MCP : liste blanche par outil** ; les descriptions d'outils sont des données non fiables ; un serveur stdio exécute du code arbitraire (le documenter dans les réglages).
- **Ne jamais écrire les captures d'écran dans les logs** par défaut.
- `SendInput` ne peut pas agir sur une fenêtre élevée, UAC ou l'écran de verrouillage : détecter ces cas et le dire ; **ne jamais injecter session verrouillée**.

### Couche Windows (durissement)
- **PTT fait maison** (~150 lignes via `windows`) : préférer **Raw Input avec `RIDEV_INPUTSINK`** (down et up globaux, pas de délai de hook, pas de retrait silencieux). Limite : la touche n'est pas bloquée → choisir une touche sans effet (**F13-F24, Ctrl droit, bouton latéral souris**). **Validé spike-io (module `crates/spike-io/src/ptt.rs` livré) : latences SendInput→WM_INPUT clavier p50 343/396 µs, souris 58 µs. Pièges : `HRAWINPUT` est dans `lParam` de `WM_INPUT` (pas `wParam`) ; Ctrl droit injecté arrive en vkey 0x11 (le Ctrl droit physique = 0xA3 + `RI_KEY_E0`) ; X1/X2 exigent `mouseData` ; `RegisterRawInputDevices` est par-thread. Limites : bureau sécurisé UAC = aucun événement ; fenêtre élevée au focus non testée.**
- Si hook LL en secours : thread dédié qui ne fait que poster, filtre `LLKHF_INJECTED`, anti-répétition, chien de garde avec `GetAsyncKeyState` + durée max (un key-up perdu = PTT bloqué).
- Le hook voit les frappes **injectées par l'agent lui-même** → filtrer.
- **Manifeste Per-Monitor-V2** (sans lui, clics décalés à 125/150 %). Souris en `MOUSEEVENTF_VIRTUALDESK` (coordonnées négatives possibles). Capturer **l'écran de la fenêtre cible**, pas le bureau virtuel entier.
- **HUD** : `WS_EX_NOACTIVATE`, topmost, click-through, et `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` — sinon le HUD vole le focus, apparaît dans les captures, casse la garde de focus et le modèle peut cliquer dessus. Poser ces styles sur le HWND via `windows` si gpui ne les expose pas.
- Capture à la demande : **DXGI duplication validé** (spike-io : p50 15,1 ms / p95 20,6 ms sur 2560×2880 @60 Hz, dont ~8-9 ms d'attente du present DWM ; ~4 ms si une frame est déjà en attente ; module `crates/spike-io/src/capture_dxgi.rs`). **GDI à éviter** (BitBlt p50 29,8 ms et NOIR sur les fenêtres NOREDIRECTIONBITMAP — gpui, WebView2). `windows-capture` 2.0.1 : build/API OK mais encodeur PNG cassé sur Bgra8 (lire `frame.buffer()` soi-même) → module maison. Pièges : frames vides (`LastPresentTime==0` se copie en NOIR → retry obligatoire), `ACCESS_LOST` → recréer, staging+Map obligatoires, curseur exclu de la duplication, duplication par sortie. `windows-capture` (frames sur changement) reste utile pour **attendre que l'écran soit stable après une action**.
- **Defender/SmartScreen** : hook clavier + `SendInput` + capture + téléchargement au 1er lancement dans un .exe non signé = profil typique de malware. Prévoir : signature de code (certificat), instance unique, téléchargements avec SHA-256 + reprise, mode hors ligne une fois les modèles en place.
- Build : pas de clang dans le PATH, CMake 4.0.2 → vérifier les builds de dépendances C++ (whisper.cpp, sherpa-onnx) au spike.

### Testabilité (absente de la v1)
- **Horodatage monotone par étape en JSONL** : `keyup`, `stt_final`, `req_sent`, `first_token`, `first_clause`, `tts_first_pcm`, `first_sample_out`. Rapport **p50/p95 sur 30 énoncés**.
- **Pipeline rejouable** : fichiers WAV d'entrée, cerveau simulé par SSE enregistré, sortie audio nulle.
- **Trait `Desktop` simulé** pour tester les gardes (frame périmée, focus changé, génération de stop) sans toucher au vrai bureau.
- Reprendre le test de grounding du critique comme spike, avec de **vraies captures d'applications**.

### Empreinte ressources
- Au repos : ~0 VRAM additionnelle visée ; CPU quasi nul ; UI gpui modeste.
- En conversation : le STT retenu au spike est **CPU (0 VRAM)** ; l'alternative whisper GPU demanderait ~1 Go + contexte CUDA dans les ~2,4 Go réels libres à côté de basalt (la VRAM de la fenêtre GPUI compte aussi). **Garde VRAM : lire la VRAM libre au démarrage et refuser le mode GPU sous un seuil.**
- Risque pilote : si la VRAM déborde, Windows peut basculer en mémoire partagée **sans erreur** → basalt ralentit fortement (à vérifier, mais considérer comme réel).
- ✅ **STT CPU retenu (spike 08/12)** : parakeet TDT v3 CPU = 200 ms avg, p95 269 ms — 24 cœurs dispo, 0 VRAM, 0 DLL CUDA : les trois risques sautent (poids du .exe, VRAM, build CUDA).
- **Un seul runtime ONNX dans le process** : tout via `ort`, ou tout via `sherpa-onnx` (plusieurs crates embarquent chacune leur ONNX Runtime → conflit de DLL/symboles). **Conflit confirmé au spike** : ort rc.12 (piper-rs 0.2) vs rc.13+ (parakeet-rs 0.4.4) → STT parakeet dans le process principal ; TTS soit sans ort (SAPI/sherpa), soit en processus séparé, soit piper en subprocess CLI.
- **Licences : Piper et Kokoro utilisent espeak-ng (GPL-3)** — à vérifier avant toute distribution ; privilégier un moteur permissif si la distribution devient publique.
- Modèles (~2,6 Go : parakeet TDT v3 2,5 Go + voix piper siwis 63 Mo) : téléchargés au 1er lancement (décision utilisateur), progression dans le HUD.

---

## 3. Plan d'attaque par phases (critères de sortie mis à jour)

### Phase 0 — Spikes de validation — **TERMINÉE le 08/12/2026** (5/5 spikes rendus)
1. ✅ **gpui — FAIT le 08/12/2026, verdict GO** (`crates/spike-gpui/REPORT.md`) : HUD 420×140 semi-transparent, NOACTIVATE (focus jamais volé), click-through, EXCLUDEFROMCAPTURE prouvé en A/B contre DXGI, clics UI→tokio, pont gpui↔tokio bidirectionnel, tray+Quitter ; build release 1 min 54 s, exe 7,2 Mo. Réserves : gpui-component 0.13 incompatible gpui 0.2.2 (→ gpui seul en phase 1 ; stack gpui-kit/gpui-pre en phase 2 si besoin) ; WS_EX_TOPMOST non déterministe à runtime (intmittent) → garde périodique + repli Win32 natif. Quirks : SW_SHOW forcé pour PopUp, cx.notify() pour redraw, capture de test = DXGI jamais BitBlt (NOREDIRECTIONBITMAP). Code réutilisable : crates/spike-gpui (main.rs ~700 lignes).
2. ✅ **STT comparatif — FAIT le 08/12/2026** (30 énoncés FR **synthétiques** style commande, voix SAPI Hortense ; la validation sur énoncés **réels** microphone reste une précondition MVP) : parakeet TDT v3 CPU retenu (WER 6,8 %, avg 200 ms, p95 269 ms, 0 VRAM) ; whisper small CUDA en alternative (10,9 %, 380 ms) ; whisper base/small CPU testés et exclus (anomalie release ~6,5×, threads confirmés actifs). Non couverts : large-v3-turbo quantifié, backend Vulkan, Kyutai STT fr (research phase 4). Détails : `spikes/stt/REPORT.md`.
3. ✅ **TTS comparatif — FAIT le 08/12/2026** (`crates/spike-tts/REPORT.md`) : piper siwis/upmc **32-88 ms** 1er chunk à chaud (RTF ~0,03, RAM 203/228 Mo, poids 63/77 Mo) = **voix FR par défaut en sidecar** ; SAPI Hortense 4-10 ms = **repli in-process** ; Pocket FR **éliminé** (RTF 2,2-11, RAM 2,2 Go, audio suspect) ; Kokoro = EN seul ; Kyutai 1.6b = phase 4 (GPU). sherpa-onnx 2.0.3 : build **prebuilt sans compilation C++** (risque builds levé). Bug piper-rs clés multi-codepoints EN (à upstreamer, sans impact FR). **Arbitrage GPL-3 (08/12/2026) : usage personnel sans distribution → GPL non applicable, piper confirmé voix par défaut.**
4. ✅ **basalt — FAIT le 08/12/2026** (`spikes/basalt/REPORT.md`) : TTFT chaud 81-114 ms (`cached_tokens` ~1700) vs froid 0,8-5 s ; en-têtes de pin de session (`x-session-id`, `x-session-conversations: 1`) ; `reasoning_effort` en paramètre top-level ; image 1280×720 ≈ 930 tokens (`cached_tokens=0` — image neuve ; spike-io : 0,9-1,8 s par appel image). Discipline de cache confirmée comme contrainte de conception.
5. ✅ **Grounding — FAIT le 08/12/2026** (spike-io, `crates/spike-io/REPORT.md`) : sur vraies captures — Calculatrice 5/5+5/5, Paramètres 3/3+3/3, Explorateur 4/5+3/5 ; **normalisé 0-1000 recommandé** (12/12 vs 11/12 en pixels sur cibles nettes, cohérent avec 48/48 vs 34/48). UIA dans le budget (plafond 150 / 300 ms confirmé). Réserve Electron : Discord = ~12 éléments UIA seulement → vision/SoM en repli. Ordre documenté : outils déterministes → UIA texte → capture ≤1280 vision → SoM.
6. ✅ **Capture — FAIT le 08/12/2026** (spike-io) : DXGI p50 15,1 ms / p95 20,6 ms à la demande ; GDI 29,8 ms + noir NOREDIRECTIONBITMAP → éviter ; DPI 125 % et origines négatives gérés (3 écrans 2560×2880). Détails + pièges : section « Couche Windows ».
7. ✅ **Raw Input PTT — FAIT le 08/12/2026** (spike-io, module `ptt.rs` livré) : clavier 343/396 µs, souris 58 µs ; touches/boutons configurables + filtre tag d'injection testé. **Comportement fenêtre élevée au focus : non testé → à revalider empiriquement en phase 2.** Bureau sécurisé UAC : aucun événement (acceptable).
- **Critères de sortie : TENUS le 08/12/2026 — Phase 0 complète (5/5).** Chaque risque tranché avec mesure chiffrée ; plans B documentés (STT : whisper small CUDA ; TTS : repli SAPI ; capture continue : thread chaud type dxcam 5 ms ; UI : repli HUD Win32 natif ; Electron : vision/SoM). Données brutes : `spikes/io/*.json`, frames de preuve : `spikes/io/frames/`.

### Phase 1 — Boucle vocale MVP (sans outils) — ✅ TERMINÉE (08/12/2026, validée utilisateur)
- **Résultats mesurés (machine chargée, rebuild en arrière-plan)** : PTT relâché → 1er mot audible : min 491 / **p50 752** / max 953 ms (critère p50 < 1,0 s ✅, roadmap < 2 s ✅). STT parakeet sur énoncés réels micro : 5/5 propres (« Salut, ça va? », « Est-ce que t'as accès à internet? »… 92-460 ms) — précondition phase 1 validée. Piper siwis : vitesse/ton corrects. Log : `logs/albertbot-latency.jsonl`.
- **Reste à instrumenter** (reporté en phase 2/3, non bloquant) : p95 sur 30 énoncés, barge-in < 50 ms mesuré, changement de périphérique testé.
- **Correctifs notables** : (1) voix chipmunk 2x = flux mono écrit dans un buffer stéréo entrelacé → config appareil + déinterleave/réplication manuelle dans les callbacks cpal (`crates/albertbot/src/audio.rs`) ; (2) forcer `channels: 1` en config d'entrée échoue sur ce micro (« stream configuration not supported ») ; (3) `cpal::ChannelCount` est un alias `u16`, pas un tuple struct ; (4) `.cargo/config.toml` de albertbot : `target-dir` relatif à la racine du package (`../../target`) — un chemin trop long faisait sortir les artefacts du projet ; (5) HUD : gpui l'active à l'affichage (« focus volé » au boot, cosmétique — clic-through + PTT global non affectés) ; (6) tuer albertbot.exe avant tout relink (verrou Windows, os error 5).
- **Conditions d'entrée (critique)** : (1) budget de latence corrigé + discipline de cache inscrits ; (2) STT tranché par le spike ; (3) conception audio ci-dessus implémentée.
- Raw Input PTT + flux toujours ouvert + pré/post-roll + cpal + STT choisi + appel basalt streaming (amorçage keydown) + chunker **première clause** + TtsEngine (Piper défaut) + lecture cpal + HUD gpui (états, transcript partiel) + barge-in par PTT + Échap stop.
- **Instrumentation JSONL complète** (horodatages monotones par étape) dès le premier commit.
- Filtre texte avant TTS + prompt « style oral ».
- **Critères** : p50 < 1,0 s et p95 < 1,5 s mesurés sur 30 énoncés ; transcript FR correct ; barge-in < 50 ms ; gestion des changements de périphérique testée.

### Phase 2 — Agent + computer use natif — **2-3 semaines** (la revue a corrigé l'estimation)
- **Conditions d'entrée (critique)** : (4) coordonnées 0-1000 + ordre de grounding ; (5) permissions T0/T1/T2 avec confirmation physique ; (6) suite de tâches comme critère de sortie.
- Registre d'outils (schémas JSON figés triés — cache), tool loop avec limites (itérations, timeout, taille d'image ≤ 1280 px, élagage par tours), earcons/accusés pré-synthétisés pendant les chaînes d'outils.
- Port Rust du computer use : observe/act/windows/release + **tous** les garde-fous de la référence + sécurité v2 (relâcher les input en stop/erreur, détection d'entrée physique, boucles, jamais injecter en session verrouillée/fenêtre élevée sans le dire).
- UIA d'abord (thread dédié, CacheRequest, plafond, timeout), grounding visuel en normalized coords.
- UI : panneau d'activité des outils.
- **Critères** : **suite de 20-30 tâches réelles** (lancement d'apps, navigation, saisie, fenêtres) avec taux de réussite, nombre d'étapes et durée ; aucune input envoyée sur frame périmée (test avec trait `Desktop` simulé) ; T2 toujours confirmé physiquement (test d'injection : « oui » via vidéo/TTS refusé).

### Phase 3 — MCP, polish, packaging — ~1-2 semaines
- rmcp : serveurs MCP stdio/HTTP configurables, **liste blanche par outil**, découverte d'outils injectée dans la boucle (schémas triés/figés → cache).
- Mains libres : double-tap, VAD + **AEC3 (sonora)**, STT spéculatif (~250/550 ms), bout de phrase auto.
- Réglages persistés (source PTT, voix, provider cerveau, effort, pré-roll, garde VRAM) ; instance unique ; téléchargements modèles avec SHA-256 + reprise + progression HUD ; mode hors ligne.
- Instrumentation latence complète + indicateur HUD ; vérification `status`/`asleep` basalt.
- Packaging : `.exe` release (DLL embarquées selon le STT choisi), **signature de code** si distribution, Defender/SmartScreen testés, icône.
- **Critères** : cibles de latence tenues sur machine propre ; install/démarrage < 30 s ; un serveur MCP tiers connecté avec succès ; Defender ne quarantaine pas.

### Phase 4 — Recherche (optionnelle, hors chemin critique)
- **Pile Kyutai FR (voie duplex/hands-free)** : Kyutai STT streaming (détection sémantique de tour) + Unmute + Kyutai TTS en_fr streaming texte→audio ; coût VRAM/intégration Rust (sidecar Python ? conversion ?) à évaluer.
- ~~Moshi/PersonaPlex~~ : **abandonné** (anglais seulement — décision utilisateur).
- ASR sherpa-zipformer streaming comme alternative PTT ultra-courte ; wake word (Porcupine) en plus du PTT ; AlbertBot en serveur MCP.

---

## 4. Risques & mitigations (v2)
| Risque | Mitigation |
|---|---|
| TTFT froid ~1 s (prefixe non caché) | amorçage à la keydown, préfixe stable à l'octet, effort unique, surveillance dégradation cache |
| Cache invalidé par le GPU partagé avec Studio (~3 min/150 req observés) | re-amorçage périodique, sonde max_tokens:1, métriques cached_tokens dans le JSONL |
| basalt déchargé par idle-unload (rechargement 13 Go = dizaines de s) | vérifier status/asleep avant requête, HUD explicite, option désactiver idle-unload |
| VRAM ~2,4 Go réels ; débordement → mémoire partagée silencieuse (ralentissement basalt) | garde VRAM au démarrage ; STT CPU si possible ; ≤1280 px ; élagage images |
| whisper hallucine sur silence/bruit | porte VAD, durée min, seuils, language fixé, initial_prompt |
| Écho TTS dans le micro (barge-in VAD impossible) | barge-in par PTT par défaut ; AEC3 seule en mains libres ; sinon half-duplex |
| Bluetooth : ouverture micro = profil mains libres 1-2 s | pré-roll désactivable, détection du device, avertissement HUD |
| PTT bloqué (key-up perdu : UAC, verrouillage) | Raw Input de préférence ; chien de garde GetAsyncKeyState + durée max si hook LL |
| Clics décalés DPI / multi-écran | manifeste Per-Monitor-V2, MOUSEEVENTF_VIRTUALDESK, capture fenêtre cible |
| HUD visible/cliquable par le modèle | NOACTIVATE + click-through + WDA_EXCLUDEFROMCAPTURE |
| Grounding visuel insuffisant (mesure v1 : 60-70 % en pixels) | coords 0-1000 (48/48 mesuré), UIA d'abord, SoM en dernier recours, spike vraies apps |
| Injection de prompt via page web/mail/résultat MCP | permissions T0/T1/T2 en Rust, confirmation T2 physique, liste blanche MCP, données non fiables |
| Actions destructrices | T2 + confirmation + relâcher les input en stop/erreur + détection boucles + pause sur entrée physique |
| Defender/SmartScreen (profil malware) | signature de code, instance unique, downloads SHA-256+reprise, pas de captures dans les logs |
| Conflits de runtime ONNX (piper/silero/sherpa chacun le leur) | un seul runtime par process (tout ort ou tout sherpa-onnx) |
| GPL-3 espeak-ng (Piper/Kokoro) | vérifier licences avant distribution ; moteur permissif si needed |
| Build Windows (pas de clang, CMake 4.0.2, whisper.cpp/sherpa C++) | spikes de build tôt en phase 0 ; Vulkan/CPU comme plans B |
| sherpa-rs/silero-vad-rs/win-hotkeys figés | crate officielle sherpa-onnx 2.0.3 ; PTT maison ; VAD via sherpa-onnx/ort |
| gpui sans doc officielle, Windows récent | spike 1 j avec points précis ; repli egui/HUD Win32 |
| Moshi anglais seulement | **abandonné** (décision utilisateur) ; évolution duplex FR = pile Kyutai (phase 4) |

## 5. Décisions actées (utilisateur, 08/12/2026) + conditions de la revue
1. **Cerveau : pipeline français d'abord.** Mode 1 = `BrainProvider` OpenAI-compatible (basalt défaut ; llama.cpp, Ollama, cloud…). **Moshi abandonné** (anglais seulement, décision utilisateur). Mode 2 = `DuplexEngine`, évolution Kyutai FR (phase 4).
2. **TTS : Piper par défaut, modularité exigée** → trait `TtsEngine` (Piper, Kyutai TTS fr, Pocket TTS, Kokoro, SAPI repli).
3. **PTT : clavier + souris + StreamDeck, configurables** (Raw Input ; F13-F24/Ctrl droit/boutons).
4. **UI : HUD + fenêtre principale** dès la v1.
5. **Modèles téléchargés au 1er lancement** (SHA-256, reprise, progression HUD).
6. Langues par défaut : FR + EN.
7. **Conditions de la revue critique** : (1-3) avant phase 1, (4-6) avant phase 2 — reprises dans §3.

## 6. Ce que la revue a validé sans réserve
- basalt comme cerveau HTTP avec abstraction `BrainProvider` (tools, vision, cache, concurrence : mesuré).
- PTT : transcription finale à la release (pas de LocalAgreement nécessaire en mode PTT).
- Port Rust natif du computer use avec les garde-fous de la référence.
- UIA d'abord, image ensuite ; captures ≤ 1280 px.
- `rmcp`, `cpal`+`rubato` derrière un trait, `tokio`.
- Phase 0 par spikes avec critères chiffrés.
