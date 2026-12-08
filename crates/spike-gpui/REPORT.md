# REPORT — Spike GPUI pour AlbertBot (HUD + HWND + tokio + tray)

**Date** : 08/12/2026 · **Machine** : Windows x64, i9-13900KF, RTX 5080, Rust 1.98.0, edition 2024
**Crate** : `crates/spike-gpui` (bins `spike-gpui`, `repro-topmost`) · **Objectif** : PLAN.md §2/§3 phase 0 item 1

---

## 0. TL;DR / VERDICT

**Verdict : GO gpui pour la HUD AlbertBot** (gpui 0.2.2 de crates.io), avec 2 réserves documentées :
1. **gpui-component 0.13 est incompatible avec gpui 0.2.2** (écosystèmes de types distincts — §1). Le pairing
   « gpui 0.2.2 + gpui-component 0.13 » du PLAN.md est impossible ; il faut choisir : gpui seul (ce spike)
   ou la stack longbridge gpui-kit (`gpui-pre` + `gpui-component`, §6).
2. **WS_EX_TOPMOST posé à l'exécution est non déterministe sur cette machine** (un processus environnemental
   semble le retirer) — §4.2. À la création de la fenêtre le bit tient toujours, mais gpui crée la fenêtre
   sans exposer d'ex-styles. Mitigations : garde périodique de re-application (implémentée ici), vérification
   au démarrage, et en dernier repli HUD Win32 natif (PLAN plan B) où le topmost de création fonctionne.
3. **Deux quirks gpui 0.2.2 à connaître** (§4.4) : la fenêtre PopUp reste invisible sans
   `ShowWindow(SW_SHOW)` forcé après `open_window`, et toute mutation d'état depuis le pont
   doit appeler `cx.notify()` pour redessiner. Les deux workarounds sont dans `main.rs`.

Tous les autres mécanismes sont validés : fenêtre semi-transparente (transparence visible en capture),
WS_EX_NOACTIVATE (focus jamais volé), WS_EX_TRANSPARENT (click-through), SetWindowDisplayAffinity
(WDA_EXCLUDEFROMCAPTURE prouvé en A/B contre capture DXGI), clic réel UI→tokio en mode interactif,
pont gpui↔tokio bidirectionnel, tray Shell_NotifyIcon avec menu « Quitter », build debug/release.

---

## 1. gpui 0.2.2 vs gpui-component 0.13 : incompatibles (preuve)

| Fait | Source |
|---|---|
| `gpui` 0.2.2 (crates.io) publié 2025-10-22 ; deps propres : `gpui_util`, `gpui_collections`, `gpui_macros`, `windows 0.61`, `raw-window-handle 0.6`, `smol`, `postage`, `flume`… | crates.io API |
| `gpui-component` 0.13.0 (publié 2026-12-07) dépend de `gpui-base ^0.13`, `gpui-pre-macros =0.3.16`, `gpui-pre-sum-tree =0.3.16`, `gpui-fast`, `gpui-kit-assets`… — **aucune dépendance vers `gpui` 0.2.x** | crates.io API (déps complètes) |
| `gpui-pre` = « Zed's GPU-accelerated UI framework (gpui-pre snapshot of zed@344bcda) », repo zed-industries/zed, **snapshot hebdomadaire** (0.3.9→0.3.16 entre oct. et déc. 2026) | crates.io |
| Le workspace gpui-kit fait `gpui = { package = "gpui-pre", version = "=0.3.16" }`, commentaire expliquant que le pin est exact (API gpui change entre snapshots, #3156) | github.com/longbridge/gpui-kit `Cargo.toml` |

**Conséquence** : `gpui-component` attend les types de `gpui-pre 0.3.16` (View, App, Window…). Mélanger avec
`gpui 0.2.2` dans un binaire est impossible (deux systèmes de types distincts + conflit de nom de lib).
Les deux écosystèmes sont réels et actifs :
- `gpui` 0.2.2 = publication officielle zed sur crates.io (oct. 2025), API gelée, **pas de composants** ;
- gpui-kit = bundle longbridge (gpui-pre + gpui-base + gpui-component + gpui-kit-assets), 60+ composants,
  releases hebdomadaires (dernière : 0.13.0 le jour même du spike), WebView, shell JS, éditeur, tables, dock…

---

## 2. Ce qui a été construit (crates/spike-gpui)

Un binaire, ~750 lignes, valide les 5 objectifs du spike :

1. **Fenêtre HUD gpui** : `WindowOptions { window_bounds, titlebar: None,
   window_background: WindowBackgroundAppearance::Transparent, kind: WindowKind::PopUp, focus: false,
   show: true, is_movable: false, is_resizable: false, is_minimizable: false }`, 420×140 px logiques,
   position configurable (`SPIKE_HUD_CORNER=br|bl|tr|tl`, défaut bas-droite via `cx.primary_display().bounds()`),
   fond `hsla(0,0,0.07, 0.75)` (noir, alpha 0.75), statut qui cycle idle/écoute/réflexion/parole.
2. **Styles HWND via `windows` 0.61** : HWND extrait via `raw-window-handle` (`Window` implémente
   `HasWindowHandle` → `RawWindowHandle::Win32`). Appliqués : `WS_EX_TOPMOST` (+ `SetWindowPos(HWND_TOPMOST)`),
   `WS_EX_NOACTIVATE`, `WS_EX_TRANSPARENT` (mode click-through), `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`.
   Vérifs in-app : ex-style avant/après, topmost revérifié à +1,5 s puis garde périodique 700 ms,
   `GetForegroundWindow()` comparé au HWND HUD, `GetWindowRect` (taille physique/DPI).
3. **Pont gpui↔tokio** : runtime tokio multi-thread à côté de `Application::run`.
   - tokio → UI : `std::sync::mpsc::Sender<AppMsg>` ; tâche gpui (`window.spawn` → executor gpui,
     `AsyncWindowContext`) qui poll le receiver toutes les 80 ms et applique via
     `cx.update(|window, app| hud.update(app, |h, _| h.apply(msg)))`.
   - UI → tokio : `tokio::sync::mpsc::UnboundedSender<UiCmd>` cloné dans la vue ; clic bouton (`on_click`
     via `cx.listener`) et heartbeat timer gpui (3 s) → `select!` côté tokio.
   - Tray → UI : `AppMsg::Quit` sur le même canal std mpsc → `app.quit()`.
4. **Tray** : thread dédié + boucle de messages propre ; fenêtre message-only (`HWND_MESSAGE`) ;
   `Shell_NotifyIconW(NIM_ADD)` (icône système `IDI_APPLICATION`, tooltip) ; clic droit → `TrackPopupMenu`
   « Quitter » → `WM_COMMAND` → `AppMsg::Quit` → quit gpui proprement. `NIM_DELETE` au `WM_DESTROY`.
5. **Build** : voir §5.

Modes : défaut = HUD click-through (conforme spec AlbertBot) ; `--interactive` = `WS_EX_TRANSPARENT` retiré
(pour tester les clics réels). Env : `SPIKE_HUD_CORNER`, `SPIKE_HUD_NO_AFFINITY=1` (test A/B captures).
Outils de vérification dans la crate : `verify_hud.py` (capture GDI + stats région), `click_test.py`
(SendInput), `monitor_topmost.py`, bin `repro-topmost` (repros Win32 pures).

---

## 3. Notes d'API gpui 0.2.2 (référence rapide)

- **App** : `Application::new().run(|cx: &mut App| …)` bloquant jusqu'à `cx.quit()`. `cx.open_window(opts, build)`,
  `cx.primary_display()`/`cx.displays()` (bounds en px logiques), `cx.on_window_closed(…)` (Subscription →
  `.detach()`), `cx.on_action`, `cx.bind_keys`, macro `actions!`.
- **Fenêtre** : `WindowOptions` — champs utilisés : `window_bounds: Option<WindowBounds>`, `titlebar`
  (`None` = sans bordure), `window_background: WindowBackgroundAppearance::{Transparent, Blurred, Opaque}`,
  `kind: WindowKind::{Normal, PopUp}` (PopUp → `WS_EX_TOOLWINDOW`, `dwStyle=0`, pas de bouton barre des tâches),
  `focus`, `show`, `is_movable`, `is_resizable`, `is_minimizable`, `display_id`, `app_id`, `window_min_size`,
  `window_decorations`, `tabbing_identifier`.
- **Transparence Windows** : `WindowBackgroundAppearance::Transparent` → `set_window_composition_attribute(hwnd,
  None, 2)` (DWM ACCENT_ENABLE_TRANSPARENTGRADIENT) — gpui gère déjà Windows ; le fond de vue se met en alpha
  classique (`hsla(_,_,_,0.75)`). gpui ajoute aussi `WS_EX_NOREDIRECTIONBITMAP` (direct composition).
- **HWND** : `Window` implémente `raw_window_handle::HasWindowHandle`. **Piège** : `Window` a une méthode inhérente
  `window_handle() -> AnyWindowHandle` qui masque le trait — utiliser `<Window as HasWindowHandle>::window_handle(window)`.
  Sur Windows : `RawWindowHandle::Win32 { hwnd: NonZeroIsize, .. }`.
- **Async/executor** : `window.spawn(cx, async move |cx: &mut AsyncWindowContext| …)` (executor gpui, `Timer::after`),
  `cx.update(|window, app| …)`, `Entity<T>::update(app, |t, cx| …)` (`App: AppContext`), `App::spawn` (foreground),
  `AsyncApp::update(|app| …)`.
- **Texte/fontes Windows** : `DirectWriteTextSystem` fallback automatique sur la police UI système (Segoe UI) via
  la collection de polices système DirectWrite — **aucune police à embarquer** pour du texte UI.
  `TextSystem::add_fonts(Vec<Cow<[u8]>>)` si polices custom.
- **Éléments** : builder `div().flex().bg().child()…` ; styles texte (`text_xl`, `text_sm`, `text_color`) **sur les
  div conteneurs** (hérités par les enfants texte — inexistants sur `SharedString`/`String`) ; `.on_click(cx.listener(M))`
  avec `M(&mut self, &ClickEvent, &mut Window, &mut Context<Self>)` ; `.when(cond, |el| …)`, `.active(…)`,
  `.cursor_pointer()`, `.id(…)`, `.opacity()`, `.rounded_md()`.
- **Assets** : `Application::new().with_assets(AssetSource)` non requis ici (pas d'images/polices custom).
- **DPI** : feature `windows-manifest` (défaut) embarque le manifest Per-Monitor v2 — cohérent avec l'exigence
  PLAN « manifeste Per-Monitor-V2 ». Les bounds gpui sont en px logiques, convertis physiquement par gpui.

---

## 4. Résultats des validations

### 4.1 Styles HWND — validés (log run défaut)
```
[spike] HWND HWND(0x650aba) ex-style 00200180 -> 082001A0 | TOPMOST=false NOACTIVATE=true CLICK_THROUGH=true | display_affinity(exclu capture)=true
[spike] GetWindowRect : left=1996 top=2670 right=2539 bottom=2855 => 543x185 px physiques
[spike] focus : hwnd HUD=HWND(0x650aba) foreground=HWND(0x1040c2a) -> focus non volé = true
```
- ex-style avant : `0x00200180` = gpui PopUp (`WS_EX_TOOLWINDOW|WS_EX_NOREDIRECTIONBITMAP|WS_EX_WINDOWEDGE`).
- `WS_EX_NOACTIVATE` ✓ (focus jamais volé, vérifié via `GetForegroundWindow`).
- `WS_EX_TRANSPARENT` ✓ posé en mode défaut (le bit est dans `0x…A0` : 0x20).
- `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` ✓ (`is_ok()` ; vérification par capture : §4.4).
- 543×185 physiques pour 420×140 logiques → écran de test en **~130 % de scale** ; gpui convertit cohéremment.

### 4.2 WS_EX_TOPMOST — anomalie environnementale non déterministe (documentée)
**Symptôme** : le bit `WS_EX_TOPMOST` posé à l'exécution ne « tient » pas de façon fiable sur cette machine.

**Preuves** (toutes dans la crate) :
- Run initial du spike (1er build) : bit posé et **conservé 18 s** (`ex 00200180 -> 082001A8`, vérif +1.5 s OK).
- Runs suivants (même code) : bit **absent immédiatement** après `SetWindowLongPtrW` ET après
  `SetWindowPos(HWND_TOPMOST)` (diagnostics `[diag]` in-app), puis absent à chaque contrôle de la garde 700 ms.
- Repro Win32 pure (`repro-topmost`, sans gpui) :
  - v2 : `SetWindowLongPtrW` runtime → bit absent (retour = ancienne valeur, appel « réussi ») ;
    `SetWindowPos(HWND_TOPMOST)` → `ok=true` mais bit absent (avec ou sans `SWP_NOACTIVATE`, immédiat ou après 200 ms) ;
    **par contre fenêtre créée AVEC `WS_EX_TOPMOST` au `CreateWindowExW` → bit présent et conservé (+2 s)**.
  - v3 : mêmes échecs avec les styles exacts de gpui PopUp, avec ou sans message loop démarré.
  - v4 (minutes plus tard) : `SetWindowPos(HWND_TOPMOST)` **réussit** (bit `0x108`, fenêtre remontée de la
    position 74 à 5 de la Z-order EnumWindows).
- Conclusion : **ce n'est pas gpui** (repro Win32 brute affectée), **ce n'est pas le contexte de lancement**
  (bash() et Popen donnent le même résultat), **c'est transitoire** : un processus environnemental de cette
  machine retire parfois les ex-styles topmost (outils de gestion de fenêtres, layer Studio/desktop, autre
  spike…). Le même code réussit ou échoue selon le moment.

**Mitigations retenues pour AlbertBot** :
1. Garde périodique de re-application + vérif (implémentée : `ensure_topmost()` tous les 700 ms dans la tâche
   de pont) — suffisante dès que l'environnement ne clearrera pas ;
2. Vérification au démarrage + log (déjà en place) ;
3. Repli PLAN B : **HUD Win32 natif** où le topmost peut être demandé **à la création** (cas fiable d'après la
   repro v2) — à ré-évaluer si l'anomalie persiste sur la machine cible d'AlbertBot.

### 4.3 Pont gpui↔tokio — validé bidirectionnel (log)
```
[tokio] orchestrateur démarré
[spike] UI <- tokio : statut « idle » appliqué à la HUD
[spike] UI <- tokio : statut « écoute » appliqué à la HUD
[tokio] ← heartbeat de la UI (timer gpui, toutes les 3 s)
[spike] UI <- tokio : statut « réflexion » appliqué à la HUD
```
- tokio → UI : statuts cyclés 1,5 s reçus et appliqués (rendu visuel vérifié par capture, §4.4).
- UI → tokio : heartbeat timer gpui OK ; clic réel OK en mode `--interactive` (§4.5).
- Mécanisme retenu : **poll 80 ms d'un `std::sync::mpsc::Receiver` dans une tâche gpui** — simple, pas de
  deadlock, `AsyncWindowContext::update` repointe le thread principal. Alternatives notées : gpui embarque
  `postage`/`flume` (canaux cross-runtime) pour du push sans poll ; `tokio::sync::Notify` + executor gpui.

### 4.4 Transparence + exclusion capture (tests A/B) — validés

**Piège méthodologique majeur : la capture GDI ne voit pas la fenêtre gpui.** gpui crée sa
fenêtre avec `WS_EX_NOREDIRECTIONBITMAP` (ex-style initial `0x00200180`) : il n'existe pas de
surface GDI à blitter. `PIL.ImageGrab.grab()` (BitBlt) renvoie donc le bureau *sans* la HUD,
même quand celle-ci est visible à l'écran — premiers tests A/B falsely négatifs (crops
identiques). Second piège : le bureau virtuel fait 7680×2880 avec **origine virtuelle
(-2560, 0)** (3 outputs 2560×2880 côte à côte) ; un crop aux coordonnées physiques brutes
tombe à côté. `verify_hud.py` v2 traduit le rect en coordonnées locales de l'output DXGI
(`DXGI_OUTPUT_DESC.DesktopCoordinates`) et capture via **DXGI Desktop Duplication (dxcam)**.

**Run B (`SPIKE_HUD_NO_AFFINITY=1`, HUD capturée normalement)** : la HUD apparaît — panneau
sombre arrondi, bord clair, point de statut vert/blanc, texte de statut qui cycle
(« écoute », « parole »), ligne « maj t+Xs » qui progresse. **Transparence vérifiée** : le
texte du fuseau de saisie de la fenêtre située derrière (Prime Agent Studio) transparaît à
travers le panneau (`rgba(0,0,0,0.75)` + fond gpui transparent via DWM
`set_window_composition_attribute`). Stats crop B : mean RGB ≈ (27.4, 27.5, 30.7), stdev 25.3.

**Run A (défaut, `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`)** : la HUD **disparaît**
de la capture DXGI ; la région montre ce qu'il y a derrière. Stats crop A : mean RGB ≈
(33.1, 33.9, 41.0), stdev 18.8 — distinctes de B → exclusion effective contre les APIs de
capture composées (DXGI ; idem Windows.Graphics.Capture par conception WDA).

**Preuve croisée indépendante** : `PrintWindow(hwnd, hdc, PW_RENDERFULLCONTENT)` sur le hwnd
rend bien le contenu gpui (panneau, point, texte) → gpui dessine ; seul le chemin GDI
(BitBlt) était aveugle.

**Deux bugs gpui 0.2.2 débusqués au passage (workarounds dans `main.rs`)** :
1. *Fenêtre jamais visible* : la fenêtre `WindowKind::PopUp` est créée sans `WS_VISIBLE` et
   gpui « la montre » via `SetWindowPlacement` avec le `showCmd` courant — qui vaut `SW_HIDE`
   pour une fenêtre neuve → la fenêtre reste cachée (`IsWindowVisible=false`, invisible dans
   toute capture). Workaround : `ShowWindow(hwnd, SW_SHOW)` après `open_window`, loggé.
2. *Pas de redraw* : les statuts appliqués via `hud.update(app, |h, _| h.apply(..))` sans
   `cx.notify()` ne redessinent pas → l'écran restait figé à « démarrage… / maj t+0.0s »
   alors que les logs disaient « statut appliqué ». Workaround : `cx.notify()` dans la
   closure `hud.update`. Sans ce fix, la HUD semble morte alors qu'elle vit.

Méthode prête (`verify_hud.py`) : run A défaut (affinité active → HUD absente de la capture GDI), run B
`SPIKE_HUD_NO_AFFINITY=1` (HUD visible, semi-transparente, texte changeant entre 2 captures).

### 4.5 Clic réel (mode --interactive) — validé (avec un piège topmost)

Mode `--interactive` : `WS_EX_TRANSPARENT` retiré (ex-style `0x08200180`), HUD cliquable.

Premier essai du clic (coin bas-droit) : échec. `WindowFromPoint(2091, 2825)` renvoie
**Shell_TrayWnd** : la barre des tâches (topmost système) couvre le bas de la HUD puisque,
sur cette machine, le bit `WS_EX_TOPMOST` de la HUD ne tient pas à runtime (§4.2) → Z-order
sous la taskbar. Le clic partait donc à la taskbar, pas à la HUD. Anomalie environnementale,
pas un défaut gpui.

Re-test coin haut-droit (`SPIKE_HUD_CORNER=tr`, loin de la taskbar) :
`WindowFromPoint` = `Zed::Window` ; clic (`SetCursorPos` + `mouse_event` LEFTDOWN/LEFTUP)
sur le bouton « Ping → tokio » → log :

```
[tokio] ← ping #1 reçu de la UI (clic bouton)
[spike] UI <- tokio : statut « ping #1 reçu ✓ » appliqué à la HUD
```

→ pont UI→tokio prouvé avec un vrai clic souris ; le statut de retour repasse bien dans la
vue. En mode défaut, la HUD reste entièrement click-through (`WS_EX_TRANSPARENT`) conforme
spec : le mode interactif n'est là que pour ce test.

`click_test.py` prêt : lance le spike, SendInput sur le bouton « Ping », vérifie « ping #N reçu » côté tokio.

---

## 5. Build — mesures

Contrainte repo : tout dans `E:\Documents\GitHub\AlbertBot`, `target/` partagé du workspace
(pas de `CARGO_TARGET_DIR` externe).

| Mesure | Valeur |
| --- | --- |
| Build debug complet (cold, deps compilées) | ~1 min 40 s |
| Build debug incrémental (edit d'un fichier) | ~10-12 s |
| Build release complet | 1 min 54 s (cargo, `Finished release profile`) |
| `spike-gpui.exe` debug | ~28 Mo |
| `spike-gpui.exe` release | 7.2 Mo |

Commande : `cargo build -p spike-gpui --release` (workspace AlbertBot, crate `crates/spike-gpui`).
Deux bins : `spike-gpui` (HUD) et `repro-topmost` (diagnostic Win32 brut du §4.2).

Debug : deps gpui recompilées en ~1 min 40 s (cold, E:), incrémental ~10 s. Release : à mesurer après gel.

---

## 6. Friction rencontrée

1. **Pairing gpui/gpui-component faux dans le PLAN** (§1) — découverte n°1 du spike.
2. **Docs gpui quasi inexistantes** : la source du crate (registry cargo) + ses `examples/` (hello_world,
   window, window_positioning, opacity, on_window_close_quit) ont été la seule référence fiable.
3. **`Window::window_handle()` inhérente** masque le trait `HasWindowHandle` de raw-window-handle (erreur
   sournoise) — utiliser l'UFCS `<Window as HasWindowHandle>::window_handle(window)`.
4. **Méthodes texte sur les div, pas sur les strings** (`text_xl` inexistant sur `SharedString`).
5. **Signatures `windows` 0.61** : `CreateWindowExW` retourne `Result<HWND>` + `Option<…>` partout ;
   `TrackPopupMenu` typé `BOOL` (pas l'id du menu → passer par `WM_COMMAND`) ; `GetModuleHandleW` n'accepte
   pas `None` (→ `GetModuleHandleExW(UNCHANGED_REFCOUNT, None::<&PCWSTR>, …)` pour le module de l'exe) ;
   `NOTIFYICONDATAW` sans `Default` sur x64 → `mem::zeroed()` + champs.
6. **Topmost non déterministe** (§4.2) — investigation la plus coûteuse du spike (4 repros).
7. **Coordination multi-spikes** : dossier target partagé supprimé en cours de route (→ contrainte parent :
   builds dans `E:\Documents\GitHub\AlbertBot\target`) ; workspace bloqué temporairement par
   `crates/spike-tts` d'un sibling en cours de création.
8. gpui compile **sans bindgen/clang** sur Windows pour ce spike (libclang présent quand même en secours).

---

### 6bis. Pièges spécifiques découverts pendant le spike (à retenir pour AlbertBot)

1. **Capture** : tester la HUD avec une capture DXGI/DWM-aware (dxcam, Windows.Graphics.Capture),
   jamais avec BitBlt/GDI pur (`WS_EX_NOREDIRECTIONBITMAP` de gpui).
2. **Visibilité** : fenêtre PopUp gpui 0.2.2 jamais visible sans `ShowWindow(SW_SHOW)` forcé
   (§4.4 point 1).
3. **Redraw** : toute mutation d'état poussée depuis le pont tokio doit appeler `cx.notify()`.
4. **Z-order** : si `WS_EX_TOPMOST` ne tient pas (anomalie §4.2), la taskbar (topmost) passe
   au-dessus de la HUD — prévoir un coin d'écran dégagé ou investiguer le garde topmost.
5. **Coordonnées multi-écrans** : origine virtuelle ≠ (0,0) ; toujours traduire via
   `DesktopCoordinates` avant de croiser rect fenêtre et capture.

## 7. RECOMMANDATION

**Continuer avec gpui pour AlbertBot, en deux temps :**

1. **HUD (phase 1) : gpui 0.2.2 seul suffit** — ce spike le prouve de bout en bout (fenêtre transparente
   topmost-ish, styles HWND, pont tokio, tray). Le code du spike est directement réutilisable (la HUD 420×140
   est déjà écrite). Coût : zéro dépendance composants.
2. **Fenêtre principale / composants riches (phase 2+) : basculer sur la stack gpui-kit**
   (`gpui-kit`/`gpui-component` 0.13 + `gpui-pre` pinning hebdo) quand les composants seront utiles
   (tables, éditeur, dock…). Attention : API gpui snapshot → **pinner `gpui-pre` exactement** (comme le fait
   gpui-kit) et surveiller les releases hebdo. Ne pas mélanger les deux écosystèmes dans un binaire.
3. **Garde-fous à porter dans AlbertBot** : (a) garde topmost périodique + vérif démarrage (§4.2) ;
   (b) si le HUD doit être *garanti* topmost sur la machine cible : test de l'anomalie §4.2 sur cette machine
   au moment du build AlbertBot, et au besoin repli HUD Win32 natif (topmost de création fiable) avec gpui
   réservé à la fenêtre principale ; (c) click-through : garder `WS_EX_TRANSPARENT` en mode HUD seul,
   retirer le style quand la HUD doit recevoir des clics (comme le mode `--interactive` du spike).

**Points bloquants** : aucun bloquant pour démarrer la phase 1. Le pairing PLAN gpui 0.2.2 + gpui-component
0.13 doit être corrigé dans le PLAN (choix : gpui seul, ou stack gpui-kit).


## Correctif position HUD (08/12/2026, post-spike)

Retour utilisateur : la popup s'affichait en bas à droite, derrière la barre des tâches.
Configuration machine révélée : **3 écrans** côte à côte (2560×2880 physiques chacun,
2048×2304 logiques @125 %), primaire = central ; work area primaire (0,0)-(2560,2820)
physiques (taskbar 60 px en bas).

Correctif dans `src/main.rs` :
- coin par défaut `br` → **`tr`** (haut-droite), variable `SPIKE_HUD_CORNER` toujours
  configurable (`tl`/`tr`/`bl`/`br`) ;
- `apply_styles(..., corner)` repositionne la fenêtre via Win32 :
  `MonitorFromWindow(MONITOR_DEFAULTTONEAREST)` + `GetMonitorInfoW` (zone de travail du
  moniteur, px physiques) + `GetDpiForWindow` (marge 24 px logiques convertie) +
  `SetWindowPos(SWP_NOSIZE|SWP_NOACTIVATE)` ;
- features windows-rs ajoutées : `Win32_UI_HiDpi` (GetDpiForWindow) ; les fonctions
  moniteurs vivent dans `Win32::Graphics::Gdi` (déjà présent).

Vérification release : `[spike] HUD repositionnée coin='tr' : (1987,30) 543x185 phys |
work=(0,0)-(2560,2820) | DPI=120 ok=true` — haut-droite de l'écran principal, TOPMOST
conservé, focus non volé. Démo vocale validée (SAPI Hortense + échantillon piper siwis).
