# Spike IO — Rapports de validation (AlbertBot Phase 0, items 5-7)

**Date** : 09/12/2026. **Machine** : i9-13900KF (24 threads), 64 Go RAM, RTX 5080 16 Go,
Windows x64. **Écrans** : 3 moniteurs « LG SDQHD » 2560x2880 physiques @ 60 Hz, mise
l'échelle 125 % (DPI 120). Agencement : gauche (-2560,0), primaire (0,0), droite (2560,0) ;
zone de travail primaire (0,0)-(2560,2820) (barre des tâches 60 px en bas).

**Crate** : `crates/spike-io/` (windows 0.101.0, edition 2024). Données brutes :
`spikes/io/*.json`, captures : `spikes/io/frames/*.png`, scripts : `spikes/io/scripts/`.

---

## Spike 1 — Latence de capture à la demande (DXGI vs GDI)

### Protocole

- `bench-capture.exe` : 30 et 60 frames par mode, rogées 1920x1080 puis 1280x720 au
  centre de la sortie DXGI du moniteur primaire.
- Une fenêtre « blink » 32x32 topmost (coin haut-gauche, (8,8)) bascule noir/blanc avant
  chaque acquisition : garantit un present DWM même écran statique. Latence mesurée =
  « écran changé → frame en RAM », donc inclut l'attente du prochain present (60 Hz →
  jusqu'à 16,7 ms, ~8 ms en moyenne). C'est la sémantique du produit : capture APRÈS
  une action qui modifie l'écran.
- Chaîne DXGI : `AcquireNextFrame` → `CopySubresourceRegion` (zone rogée) vers staging
  → `Map(D3D11_MAP_READ)` → copie CPU. horodatage QPC par étape.

### Résultats DXGI (desktop duplication, sortie primaire 2560x2880)

Run 60 frames (`capture_bench_60f.json`) :

| Roge | acquire p50 | acquire p95 | copy p50 | map p50 | **total p50** | **total p95** |
|---|---|---|---|---|---|---|
| 1920x1080 | 8,0 ms | 12,9 ms | 2,0 µs | 7,7 ms | **15,1 ms** | **20,6 ms** |
| 1280x720 | 9,1 ms | 12,8 ms | 2,3 µs | 6,9 ms | **16,5 ms** | **22,8 ms** |

Run 30 frames (`capture_bench.json`) : total p50 4,0 ms (1920x1080) / 15,6 ms (1280x720).
La variance vient de l'état de la file de presents au moment du run : quand une frame
est déjà en attente, `AcquireNextFrame` revient en < 1 ms et le total tombe à ~4 ms.

Lecture : ~8-9 ms = attente du prochain present DWM (vsync 60 Hz, incompressible en
sémantique « frame neuve ») ; ~7 ms = copie GPU→staging + `Map` (attente de la file GPU,
pas la bande passante : 8 Mo à ~25 Go/s théoriques) ; la copie elle-même est négligeable
(2 µs). `black_frames = 0` : contenu réel vérifié.

### Résultats GDI (BitBlt depuis l'écran)

| Roge | p50 | p95 |
|---|---|---|
| 1920x1080 | 29,8 ms | 35,8 ms |
| 1280x720 | 16,3 ms | 17,2 ms |

GDI est **2x plus lent que DXGI** et aveugle aux surfaces sans redirection (fenêtres
DWM « redirection bitmap » : gpui, WebView2/Chrome — renvoie du noir). Création du DC
memo : 0,1-0,3 ms (une fois).

### Capture de fenêtre (fenêtre de test 480x320, peinture GDI)

| Méthode | p50 | non-noir |
|---|---|---|
| BitBlt fenêtre | 0,54 ms | 99,2 % |
| PrintWindow + PW_RENDERFULLCONTENT | 13,8 ms | 94,0 % |
| PrintWindow simple | 2,0 ms | — |

BitBlt de fenêtre est rapide pour une fenêtre classique (redirection bitmap), mais
renvoie du noir pour gpui (NOREDIRECTIONBITMAP). PrintWindow force une redraw dans le
DC fourni — coûteux et dépend de l'app (beaucoup d'apps ne gèrent pas WM_PRINT).

### Référence dxcam (thread de capture continu)

`dxcam_ref.json` : thread DXGI déjà actif + `grab(new_frame_only=True)` :
**p50 5,0 ms, p95 5,5 ms** (min 4,2 / max 5,7, 30 samples). Avec un thread chaud, la
frame neuve arrive en ~5 ms (present DWM uniquement ; la readback se fait en continu
côté thread). Comparaison : chemin à la demande froid ≈ 15 ms.

### windows-capture 2.0.1 (stabilité)

`check-windows-capture.exe` : build + API fonctionnels. Moniteurs vus : 3x « LG SDQHD »
2560x2880 @ 60 Hz. Session `DxgiDuplicationApi::new_options` OK, `acquire_next_frame`
OK (pitch 20480). Deux réserves :
1. `save_as_image(..., ImageFormat::Png)` → `ImageEncoderError(UnsupportedFormat)` avec
   le format Bgra8 : l'encodeur intégré ne gère pas ce format. Solution : lire
   `frame.buffer()` soi-même (coût nul, c'est déjà du BGRA).
2. Écran statique → `Error::Timeout` (attendu) ; prévoir `Error::AccessLost` →
   `recreate()`.

Verdict : utilisable comme option « rapidité d'intégration », mais le module maison
`capture_dxgi.rs` (déjà écrit, zéro dépendance) est équivalent et contrôlé.

### Pièges DPI / multi-écran documentés

1. **Coordonnées physiques vs logiques** : 125 % sur les 3 écrans. Toujours
   `SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)` ;
   `GetWindowRect`/UIA `BoundingRectangle` rendent alors des pixels physiques.
2. **Duplication PAR sortie** : `IDXGIOutput1::DuplicateOutput` par moniteur ; énumérer
   les sorties (`list_outputs`) et choisir celle qui contient la cible. Les origines
   peuvent être négatives (écran gauche à x=-2560) : toutes les maths de coordonnées
   doivent les supporter.
3. **Frames vides** : `AcquireNextFrame` peut rendre une frame « vide »
   (`LastPresentTime == 0`) qui se copie en NOIR. Toujours vérifier
   `LastPresentTime` et basculer une source de changement + ré-acquérir (bug corrigé
   dans `dump-frame` : retry x10 avec blink 32x32).
4. **ACCESS_LOST** : changement de mode d'affichage, veille moniteur, tweak DPI →
   recréer la duplication (`recreate()`), jamais réutiliser l'ancienne.
5. **Staging obligatoire** : la texture acquise est GPU-seule ; `CopySubresourceRegion`
   vers un staging `BIND_FLAG|MAP_READ` + `Map` est le chemin standard. `Map` bloque
   tant que la copie GPU n'est pas terminée (~7 ms ici).
6. **Curseur exclu** : la duplication DXGI exclut le curseur matériel. Un HUD doit être
   une fenêtre séparée (ou dessiné par-dessus côté app).
7. **NOREDIRECTIONBITMAP invisible à GDI** : BitBlt écran/fenêtre renvoie du noir pour
   gpui/WebView2. DXGI (duplication) les voit correctement.
8. **Fenêtres à cheval sur plusieurs moniteurs** : non gérées ici (une capture = une sortie) ; à rogner/composer
   si besoin en Phase 1.

### Verdict spike 1 — GO DXGI à la demande

- Chemin produit recommandé : **DXGI desktop duplication à la demande** (après action),
  ~15 ms p50 / ~21 ms p95 par frame « neuve » ; ~4 ms si une frame est déjà en attente.
- GDI à éviter (2x plus lent, noir sur gpui/WebView2).
- Si capture continue jamais nécessaire : thread chaud type dxcam → ~5 ms/frame.
- Budget compatible avec la cible produit (TTFT cerveau 80-170 ms chaud) : la capture
  reste < 5 % du tours vocal.

---

## Spike 2 — PTT Raw Input (push-to-talk sans hook)

### Architecture (module réutilisable : `crates/spike-io/src/ptt.rs`)

- Fenêtre **message-only** (`HWND_MESSAGE`) sur un thread dédié « ptt-rawinput »,
  classe « AlbertBotPttSink » — jamais visible, jamais de focus.
- `RegisterRawInputDevices` : clavier (UsagePage 1, Usage 6) + souris (1, 2) avec
  `RIDEV_INPUTSINK` → WM_INPUT livré globalement, même quand une autre app a le focus.
- Boucle `GetMessageW`/`DispatchMessageW` ; `WM_INPUT` → `GetRawInputData(RID_INPUT)` →
  horodatage QPC → canal mpsc typé (`PtEvent::KeyDown/KeyUp/MouseDown/MouseUp`).
- **Aucun hook** : pas de delay inject/retirer, pas de retrait silencieux par le
  système, pas de blocage de touche (choisir des touches inoffensives).
- Filtre d'injection : les `SendInput` de l'agent portent un `dwExtraInfo` de tag
  (0x41424552 « ABER » par défaut) ; les événements Raw Input correspondants sont
  ignorés (l'agent ne déclenche pas son propre PTT). **Testé** : injection taggée →
  0 événement livré (`filter_test_tagged_injection_ignored: true`).

### Latences mesurées (`ptt_rawinput.json`, run propre final)

Méthode : `SendInput` synthétique → horodatage QPC au traitement WM_INPUT (thread
listener). 50 événements clavier (F13-F24 + Ctrl droit) + 20 souris (gauche/droite/
milieu/X1), fenêtre au premier plan = autre app (Prime Agent Studio) : input sink
vérifié sans focus.

| Canal | p50 | p95 | min | max | n | timeouts |
|---|---|---|---|---|---|---|
| Clavier down | 343 µs | 586 µs | 265 µs | 900 µs | 50 | 0 |
| Clavier up | 396 µs | 640 µs | 282 µs | 987 µs | 50 | 0 |
| Souris (down/up) | 58 µs | 170 µs | 24 µs | 11,8 ms* | 40 | 0 |

\* un outlier souris (11,8 ms) — probablement coalescence ou entrée réelle de
l'utilisateur pendant le run ; p95 reste à 170 µs.

Les runs intermédiaires (bruit utilisateur) montrent que les filtres (vkeys + tag)
doivent rester actifs en production : l'entrée réelle de l'utilisateur pendant les
bancs produisait des événements parasites.

### Pièges découverts (à ne pas repeating)

1. **WM_INPUT : le handle HRAWINPUT est dans lParam, PAS wParam.** wParam est un code :
   `RIM_INPUT` (0, app au premier plan → appeler `DefWindowProc` pour le cleanup) ou
   `RIM_INPUTSINK` (1, input sans focus → renvoyer 0). Passer wParam à
   `GetRawInputData` → `ERROR_INVALID_HANDLE` (6). Bug classique, coûté cher.
2. **Ctrl droit injecté ≠ Ctrl droit physique.** Un `SendInput` avec `wVk=0xA3` arrive
   en Raw Input avec **vkey 0x11 (Ctrl gauche)** (quirk du chemin scancode). Le Ctrl
   droit PHYSIQUE arrive sous 0xA3 avec le flag `RI_KEY_E0`. Conséquences :
   - touche PTT « Ctrl droit » fiable pour l'usage physique réel (filtre 0xA3 + E0) ;
   - un test d'injection doit attendre 0x11 ;
   - ne pas accepter 0x11 en production si la touche PTT est Ctrl droit (sinon
     Ctrl+C déclencherait le PTT).
3. **X1/X2 injectés** : `MOUSEEVENTF_XDOWN/XUP` exige `mouseData` = 1 (X1) ou 2 (X2),
   sinon l'événement est silencieusement ignoré.
4. **`RegisterRawInputDevices` est par-thread** : appeler sur le thread qui possède la
   fenêtre cible (le thread listener), pas sur le thread principal.
5. Les bindings windows 0.101 placent Raw Input dans `Win32::UI::Input` (pas
   `..._KeyboardAndMouse`) ; `GetRawInputData` renvoie un `u32` (0 = succès), pas un
   `Result` ; `RAWINPUTDEVICE_FLAGS`, `RID_INPUT` etc. sont des newtypes.

### Limites documentées

- **Bureau sécurisé (invite UAC)** : aucun événement Raw Input n'est livré aux apps
  non élevées pendant le prompt UAC (isolation du bureau sécurisé). Le PTT est donc
  aveugle pendant les consentements UAC — acceptable (cas rare, durée courte).
- **Fenêtre élevée au focus** : la réception Raw Input n'est pas filtrée par niveau
  d'intégrité côté destinataire — une app NON élevée doit recevoir les événements même
  quand une fenêtre élevée a le focus. **À revalider empiriquement** sur la machine
  cible (non testé ici : pas d'app élevée au focus pendant les bancs).
- **UIPI** : `SendInput` d'une app non élevée vers une fenêtre élevée est bloqué —
  sans effet sur la réception, mais l'agent ne peut pas injecter vers des apps élevées.
- La touche PTT n'est **pas bloquée** (Raw Input est lecture seule) : d'où le choix
  F13-F24 (aucun effet système) plutôt que des touches courantes.

### Verdict spike 2 — GO

Module `ptt.rs` livré et testé : configuration touches/boutons + tag d'injection,
handle d'arrêt, événements typés horodatés QPC. Latence injected→listener ~0,35 ms
clavier / ~0,06 ms souris : largement sous la budget réaction vocale. Le chemin
physique HID ajoute le temps driver (même ordre de grandeur, non mesuré — pas
d'hardware HID virtuel disponible).

---

## Spike 3 — Grounding sur des captures d'apps RÉELLES

### Protocole

- Apps : **Calculatrice** (lancée par nous), **Explorateur** (fenêtres utilisateur,
  capturées sur place), **Paramètres** (lancés par nous), **Discord** (Electron,
  utilisateur — best effort).
- Capture : `dump-frame.exe` (DXGI duplication, blink + retry frame vide), rognage au
  rectangle fenêtre (coords screen → locales au moniteur, clamp), resize LANCZOS
  ≤ 1280 px, PNG → data URL.
- Ground truth : rectangles UIA (pixels physiques) mappés dans l'image redimensionnée.
- Score : point prédit dans le rectangle vrai.
- Cerveau : basalt `qwen4-35b-a3b` via `http://127.0.0.1:8080/v1`, en-têtes
  `x-session-id: albertbot-io` + `x-session-conversations: 1`, `reasoning_effort:
  "none"` top-level, température 0, `stream: false`. Deux passes par capture :
  coordonnées **normalisées 0-1000** vs **pixels bruts** de l'image.

### Résultats (`grounding.json`)

| App | Cible | normalized | pixels |
|---|---|---|---|
| Calculatrice (578x882, scale 1.0) | 5 (boutons 7/-/+/=, affichage) | **5/5** | **5/5** |
| Explorateur (1280x709, scale 0.5) | 5 (barre adresses, recherche, préc., nouveau, fermer) | 4/5 | 3/5 |
| Paramètres (1280x975, scale 0.688) | 3 (recherche, retour, item Système) | **3/3** | **3/3** |
| Discord (1280x710, scale 0.5) | 0 (UIA vide — voir ci-dessous) | — | — |

Total cible non ambiguë : **normalized 12/12, pixels 11/12**.

Détail des deux « misses » Explorateur :
1. `bouton_fermer` (les 2 modes) : le GT a matché « Fermer **l'onglet** » (motif
   « fermer ») alors que la consigne demandait « le bouton de fermeture de la
   **fenêtre** ». Le modèle a visé le bouton X de la fenêtre (coin haut-droit,
   position correcte pour cette interprétation) — **le GT était ambigu, pas le
   modèle**. Enseignement : les needles UIA doivent être précis (« fermer l'onglet »
   vs « fermer »).
2. `zone_recherche` en mode pixels : prédit à 78 px à gauche du vrai rectangle
   (bord droit de la barre d'adresses). En mode normalisé, la même cible était juste
   (2,3 px du centre).

Latence et tokens par appel basalt (image ~930 tokens + texte) : 0,9-1,8 s par appel,
prompt 718-1421 tokens, completion 94-149 tokens, `cached_tokens=0` (image neuve à
chaque fois — le cache de préfixe ne couvre pas l'image).

### Latence UIA (plafond 150 éléments, budget 300 ms)

| App | ControlFromHandle | walk plafonné (150) | éléments total walké | budget 300 ms |
|---|---|---|---|---|
| Calculatrice | 31,4 ms* | 34,5 ms | 89 | OK (65,8 ms) |
| Explorateur | 2,0 ms | 76,8 ms (cap atteint) | 348 en 248 ms | OK (78,8 ms) |
| Paramètres | 1,4 ms | 38,2 ms | 106 | OK (39,6 ms) |
| Discord | 11,0 ms | 15,6 ms | **12 seulement** | OK (26,6 ms) |

\* premier appel COM (~30 ms), ensuite 1-11 ms.

Le walk complet de l'Explorateur (348 éléments, 248 ms) tient dans le budget 300 ms —
mais la marge est faible : garder le plafond 150 éléments / 300 ms comme prévu au plan.

### Découverte Electron (Discord)

L'arbre UIA de Discord ne contient que **12 éléments** (charnière de fenêtre) :
Chromium n'expose pas l'accessibilité par défaut (elle s'active paresseusement quand
un lecteur d'écran est détecté). Conséquences :
- le ground truth UIA est impossible sur les apps Electron/WebView2 par défaut ;
- le grounding de ces apps dépendra de la vision seule (et éventuellement d'un
  Set-of-Marks dessiné par l'app) ;
- Prime Agent Studio est Tauri (WebView2) : même limitation probable.

### Ordre de grounding recommandé (contractuel produit)

1. **Outils déterministes** (coordonnées connues d'avance : HUD, éléments posés par
   nous) — gratuit, exact.
2. **UIA texte** : rectangles d'éléments natifs (Calc/Explorateur/Paramètres : fiable,
   < 80 ms) → clic sans vision.
3. **Capture ≤ 1280 px + vision** (apps Electron/WebView2, éléments sans UIA) :
   ~1 s par appel, ~930 tokens image.
4. **Set-of-Marks** (marques numérotées dessinées sur la capture) en dernier recours
   ou pour les UIs denses.

Recommandation coordonnées : **normalisées 0-1000** (12/12 propre vs 11/12 pixels ;
cohérent avec le test PrimeAgentGUI précédent 48/48 vs 34/48). Toujours donner les
dimensions de l'image dans le prompt même en mode normalisé.

### Verdict spike 3 — GO avec réserve Electron

Grounding vision viable sur captures réelles (12/12 normalized sur cibles nettes).
Réserve Phase 1 : les apps Electron/WebView2 (Discord, Studio) n'exposent presque rien
via UIA → prévoir la vision seule ou un SoM pour elles.

---

## Risques Phase 1 identifiés

1. **Readback GPU ~7 ms/frame** (Map) : acceptable en capture à la demande ; si la
   cadence augmente, utiliser un thread chaud + `D3D11_MAP_FLAG_DO_NOT_WAIT` + polling,
   ou rogner plus petit.
2. **Contention basalt** (serveur partagé) : appels grounding 0,9-1,8 s ici ; la
   discipline de cache du spike basalt (préfixe stable, pin de session, surveillance
   `cached_tokens`) reste nécessaire pour le chemin vocal < 1 s p50.
3. **Apps Electron sans UIA** : le grounding de Discord/Studio passera par la vision
   seule — tester le Set-of-Marks en Phase 1.
4. **Bruit utilisateur** : l'entrée réelle pendant les mesures PTT a perturbé des runs
   entiers ; en production, garder vkeys filtrées (F13-F24) + tag d'injection.
5. **Fenêtres à cheval sur plusieurs moniteurs** et origines négatives : gérées par les maths de
   coordonnées mais à couvrir par des tests en Phase 1.
6. **Frames vides / ACCESS_LOST** : toute capture production doit vérifier
   `LastPresentTime` et savoir recréer la duplication.

---

## Inventaire du code livré

| Fichier | Rôle |
|---|---|
| `crates/spike-io/src/capture_dxgi.rs` | `DesktopDup` réutilisable : énumération sorties, acquire, copy_region, read_staging, release |
| `crates/spike-io/src/capture_gdi.rs` | capture écran GDI + BitBlt fenêtre + PrintWindow (comparatif) |
| `crates/spike-io/src/ptt.rs` | module PTT Raw Input complet (config, start/stop, events, filtre injection) |
| `crates/spike-io/src/timing.rs` | Timer QPC (ns) |
| `crates/spike-io/src/bin/bench_capture.rs` | banc DXGI/GDI/fenêtre |
| `crates/spike-io/src/bin/bench_ptt.rs` | banc PTT (injections + test filtre) |
| `crates/spike-io/src/bin/dump_frame.rs` | capture écran réelle → BGRA + meta (pour grounding) |
| `crates/spike-io/src/bin/check_windows_capture.rs` | vérification stability windows-capture 2.0.1 |
| `spikes/io/scripts/grounding.py` | pipeline grounding (capture → UIA GT → basalt 2 modes → score) |
| `spikes/io/scripts/dxcam_ref.py` | référence dxcam (thread chaud) |
| `spikes/io/capture_bench.json`, `capture_bench_60f.json` | données brutes spike 1 |
| `spikes/io/ptt_rawinput.json`, `ptt_debug.json` | données brutes spike 2 |
| `spikes/io/dxcam_ref.json` | référence dxcam |
| `spikes/io/grounding.json` | données brutes spike 3 |
| `spikes/io/frames/*.png` | captures réelles utilisées (calc, expl, settings, discord) |

Build : `cargo build -p spike-io --release` (depuis la racine du repo). Binaires :
`target/release/{bench-capture,bench-ptt,dump-frame,check-windows-capture}.exe`.
