# Portage « computer use » PrimeAgentGUI → AlbertBot (Rust) — spec condensé

**Cible** : `crates/albertbot` (AlbertBot.exe). **Référence** : `E:\Documents\GitHub\PrimeAgentGUI`
(LECTURE SEULE — ne jamais modifier). **Statut** : spec de portage phase 2 (PLAN.md § « Computer use »,
§ « Politique de sécurité », § « Couche Windows »). Complète le commentaire `ponytail:` de
`crates/albertbot/src/tools.rs` qui référence ce fichier.

---

## 1. Architecture de la référence (ce qu'il faut comprendre avant de porter)

PrimeAgentGUI sépare 5 couches (toutes Windows, backend unique `native`) :

| Couche | Fichier (chemin exact dans PrimeAgentGUI) | Rôle |
|---|---|---|
| Worker natif | `runtime\computer-use-worker.ps1` (1333 l.) | SendInput, SetCursorPos, capture GDI, EnumWindows, focus, hotkey urgence, mutex singleton, latch stop + génération, validation `expectedFrame` |
| Overlay | `runtime\computer-use-overlay.cs` | Bordure orange « desktop piloté », click-through, `SetWindowDisplayAffinity(0x11)` vérifié en lecture retour avant affichage |
| Driver Node | `lib\computer-use-driver.mjs` (754 l.) | Spawn `powershell.exe -NoLogo -NoProfile -NonInteractive -STA -ExecutionPolicy Bypass -File worker.ps1` ; framing JSON-lines stdin/stdout ; handshake `ready` ; timeouts ; génération ; auto-stop sur timeout/abort d'une commande mutante |
| Manager bail | `lib\computer-use.mjs` (1083 l.) | Détenteur unique (tuple runId/agentId/agentSessionId), grants session/run, store frames (≤4, `frameId`, generation), leaseEpoch/stopEpoch, teardown barrier, workers orphelins fail-closed |
| Pont API | `lib\computer-use-bridge.mjs` (1012 l.) | Serveur HTTP sur named pipe `\\.\pipe\prime-studio-computer-<uuid>`, token Bearer 32 octets (comparaison timing-safe), requête ≤128 KiB, réponse ≤10 MiB ; validation des params ; conversion coordonnées screenshot→physiques ; file d'act sérialisée ; mapping d'erreurs ; garde modèle délégué |
| Extension agent | `runtime\studio-computer-use-extension.mjs` (643 l.) | Enregistre `computer_status/windows/observe/act/release` (TypeBox) ; identité venue du contexte natif (jamais des args) ; images en ImageContent (jamais base64 en texte) ; release best-effort à `agent_end`/`session_shutdown` |
| Safety images | `runtime\computer-use-image-safety.mjs` (358 l.) | Normalisation du contexte provider uniquement : capture CU >2000 px → supprimée (JAMAIS redimensionnée : corromprait le repère de coordonnées) ; autres images surnuméraires → downscaled ; sniffage header seul (PNG IHDR / JPEG SOF), fail-open |

Câblage serveur : `server.mjs` lignes ~343-360 (manager+bridge), ~851 (releaseAgent à la fin de run),
~901 (revokeOwner), ~2356-2374 (`GET/POST /api/computer-use`, `POST /api/computer-use/stop`).
Doc utilisateur FR : `docs\computer-use.md`. Tests : `test\computer-use*.test.mjs` (13 fichiers).

**Flux de données (act)** : outil agent → bridge (validation 1-12 actions, coords dans le frame
`0..width-1 / 0..height-1`) → `toPhysicalCoordinates` (scale = bounds/px image, clamp dans
`bounds-1`) → construction `expectedFrame` {windowId, bounds, desktopBounds, foregroundWindowId,
requireForeground si clavier} → driver → worker : `Assert-ExpectedFrame` (layout écran exact,
géométrie fenêtre ±2 px, minimized→erreur, foreground exact) puis `Test-Stop` par action,
`Assert-FocusGuard` avant chaque keypress/type, exécution, `Release-HeldInputs` en `finally`
(donc aussi sur erreur/stop/EOF). Après act : TOUS les frames sont invalidés.

**Point clé** : la référence est 100 % vision (aucun UIA desktop — le « inspect »/AX tree n'existe
que dans le backend CUA retiré, cf. `planning\cua-driver-adapter-notes.md`, archive). Le grounding
UIA est une ADDITION d'AlbertBot (mesure spike-io : voir §6), pas un portage.

---

## 2. Chiffres durs à reprendre (limites + timeouts de la référence)

| Limite | Valeur référence | Où |
|---|---|---|
| Actions par batch act | 1-12 (schéma/bridge) ; worker/driver acceptent jusqu'à 20 → garder 12 | bridge `validateActParams`, worker `$script:MaxActions` |
| Texte typé | ≤ 2000 caractères | worker/driver/bridge |
| Touches par press | ≤ 8, nom ≤ 32 caractères | idem |
| Chemin drag | ≤ 20 points | idem |
| Scroll | entier ±100 ticks ; chunk ±3 × WHEEL_DELTA 120 ; **Y inversé** (Windows positif = haut) ; 15 ms entre chunks ; Test-Stop par chunk | worker `Invoke-ScrollTicks` |
| Wait | 1-5000 ms, tranché en tranches de 50 ms préemptibles | worker `Invoke-Wait` |
| Clic | move (SetCursorPos + 20 ms) → down + 40 ms → up ; double-clic : 60 ms entre les 2 clics | worker `Invoke-Click` |
| Type | 1 événement KEYEVENTF_UNICODE par unité UTF-16 (paires surrogates = les 2 moitiés) ; checkpoint stop toutes les 32 unités ; sleep 5 ms / 16 unités | worker `Invoke-TypeText` |
| Image | maxWidth défaut 1280, clamp [16, 4096] ; plafond dur **2000 px sur les 2 axes** (portrait compris) ; jamais d'upscale ; JPEG q75 ; budget base64 6 MiB (`COMPUTER_USE_MAX_IMAGE_BYTES`) | worker `Get-CaptureSize`, bridge `observeFor` |
| Frames stockées | ≤ 4, `frameId` `f{seq}` + `generation` ; consommé/invalidé par act, focus, timeout, stale | manager `setFrame`/`clearFrames` |
| Tolérance expectedFrame | géométrie fenêtre ±2 px ; desktopBounds exact ; foregroundWindowId exact | worker `Assert-ExpectedFrame` |
| Focus | 4 tentatives × 150 ms settle ; restore minimized `ShowWindowAsync(9)` + polling 10×50 ms ; échec → `FOCUS_REFUSED` + diagnostic (cible vs foreground), **jamais d'elevation bypass** | worker `Focus-Window`, `ActivateWindow` (AttachThreadInput current↔foreground + current↔target, detach en finally) |
| Timeouts driver | requête 30 s défaut ; startup worker 15 s ; stop 3 s ; close 3 s | driver |
| Window wait | timeoutMs 100-20000 (défaut 10000), polling 250 ms, au moins 1 filtre non vide | bridge `waitForWindow` |
| IPC | requête ≤128 KiB, réponse ≤10 MiB, timeout HTTP 35 s | bridge/extension |

Codes d'erreur à porter (enum Rust) : `INVALID`, `STALE_FRAME`, `STALE_GENERATION`, `STOPPED`,
`WINDOW_NOT_FOUND`, `WINDOW_MINIMIZED`, `FOCUS_CHANGED`, `FOCUS_REFUSED`, `CONTROLLER_BUSY`,
`TIMEOUT`, `TOO_LARGE`. (Codes delegate/busy/denied/no_image_model : non applicables, AlbertBot
est mono-agent — voir décision D5.)

---

## 3. Modules Rust à créer dans `crates/albertbot`

Arborescence proposée (tout nouveau sous `src/desktop/`, branché dans `main.rs`/`orchestrator.rs`) :

```
crates/albertbot/src/desktop/
  mod.rs          // trait Desktop (backend injectable pour tests), état global du bail, point d'entrée outils
  lease.rs        // enable/disable/stop, stop generation (latch), mutex singleton, watchdog thread input
  input.rs        // SendInput taggé (dwExtraInfo), bookkeeping held inputs, release, vk map, type unicode, scroll, drag, click
  capture.rs      // capture DXGI (réutilise spike-io capture_dxgi), rognage fenêtre/région, resize ≤1280, JPEG q75, FrameMeta
  windows.rs      // EnumWindows (liste), focus (danse AttachThreadInput), restore minimized, diagnostic fenêtre
  frames.rs       // store frames borné (≤4), frameId + generation, validation ExpectedFrame (±2 px), conversion coordonnées
  hotkey.rs       // RegisterHotKey Ctrl+Alt+Shift+F10 + thread message pump ( GetMessageW ), ConsumePress
  physical.rs     // détection entrée physique (Raw Input non-taggé, réutilise spike-io ptt.rs) → pause agent
  uia.rs          // grounding UIA texte : thread STA dédié, CacheRequest, plafond 150 éléments, timeout 300 ms, Invoke/Value par id
  perms.rs        // classification T0/T1/T2 + confirmation physique T2 (HUD + PTT + STT « oui », jamais VAD seul)
  tools.rs        // schémas JSON figés computer_* + dispatch vers les modules ci-dessus (étend tools.rs Registry)
```

Dépendances à ajouter : `windows` (déjà 0.61 dans albertbot — pousser les features :
`Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Input`, `Win32_Graphics_Dxgi`, `Win32_Graphics_Direct3D11`,
`Win32_System_Com`, `Win32_UI_Accessibility` pour UIA ; ou réutiliser spike-io windows 0.101 via le
path-dépend déjà présent), `image` (ou `zune-jpeg` + redimensionnement maison) pour JPEG q75,
`parking_lot` optionnel. UIA : bindings `windows` `Win32_UI_Accessibility` (IUIAutomation) ou crate
`uiautomation` — à trancher au premier jet (le spike Python utilisait `uiautomation` py, non portable).

### API proposée (signatures minimales)

```rust
// mod.rs — backend injectable (critère de sortie phase 2 : « test avec trait Desktop simulé »)
pub trait Desktop: Send + Sync {
    fn status(&self) -> DesktopStatus;
    fn list_windows(&self) -> Result<Vec<WindowInfo>, DesktopError>;
    fn focus_window(&self, hwnd: i64) -> Result<FocusResult, DesktopError>;
    fn observe(&self, scope: ObserveScope) -> Result<Frame, DesktopError>;   // capture + FrameMeta
    fn act(&self, actions: Vec<Action>, expected: &ExpectedFrame) -> Result<ActResult, DesktopError>;
    fn stop(&self, reason: &str);                                            // latch + release held inputs
    fn release(&self);                                                       // idempotent, fin de tour
}
pub struct RealDesktop; // impl sur input.rs/capture.rs/windows.rs/frames.rs

// frames.rs
pub struct FrameMeta {
    pub frame_id: String, pub generation: u64,
    pub width: u32, pub height: u32,               // px de l'image émise (≤2000, ≤1280 par défaut)
    pub bounds: Rect,                              // px physiques écran (origines négatives OK)
    pub scale_x: f64, pub scale_y: f64,            // bounds / image
    pub captured_at: SystemTime,
    pub window_id: Option<i64>, pub desktop_bounds: Rect,
    pub foreground_window_id: Option<i64>, pub dpi_awareness: DpiAwareness,
}
pub struct Frame { pub meta: FrameMeta, pub jpeg: Vec<u8> }  // pixels RAM uniquement, JAMAIS loggés
pub struct ExpectedFrame { pub window_id: Option<i64>, pub bounds: Option<Rect>,
    pub desktop_bounds: Option<Rect>, pub foreground_window_id: Option<i64>, pub require_foreground: bool }
pub fn to_physical(a: &Action, frame: &FrameMeta) -> Action; // norm 0-1000 → px physiques, clamp bounds-1

// input.rs
pub struct InputSession { held_vks: HashSet<u16>, held_buttons: HashSet<u8>, tag: u64 } // tag dwExtraInfo
pub fn release_held_inputs(s: &mut InputSession);            // uniquement NOS presses (jamais de key-up large)
pub enum Action { Click{x:f64,y:f64,button:Button}, DoubleClick{..}, Move{x,y},
    Drag{x,y,path:Vec<(f64,f64)>,button}, Scroll{delta_x:i32,delta_y:i32},
    KeyPress{keys:Vec<String>}, Type{text:String}, Wait{ms:u32} }   // coords normalisées 0-1000 (décision D2)

// lease.rs
pub struct Lease { enabled: bool, stop_generation: u64, latched_stop: bool, generation: u64 /*frames*/,
    act_serialized: Mutex<()>, physical_pause: bool }
// stop(): latched_stop=true, stop_generation+=1, release_held_inputs ; toute commande mutante
// avec generation < stop_generation → STALE_GENERATION ; le latch ne se lève que sur travail frais accepté.

// uia.rs (ADDITION AlbertBot, pas dans la référence)
pub fn list_elements(hwnd: i64, max_elems: usize, budget: Duration) -> Result<Vec<UiaElement>, DesktopError>;
// thread STA dédié, ControlFromHandle, CacheRequest (Name, ControlType, BoundingRectangle, IsPassword,
// AutomationId), walk plafonné 150 éléments / 300 ms ; UiaElement { id, role, name, rect, is_password }
pub fn invoke_by_id(hwnd: i64, elem_id: &str) -> Result<(), DesktopError>;   // InvokePattern / ValuePattern
```

---

## 4. Schémas d'outils (JSON figés, triés — contrainte cache PLAN.md § discipline de cache)

Reprendre la forme des 5 outils de la référence (`studio-computer-use-extension.mjs` lignes 505-643),
adaptés AlbertBot :

- `computer_status` — lecture seule, jamais de pixels ni d'input. Renvoie enabled, latch stop,
  generation, fenêtre foreground, limites, état hotkey (honnête : false + erreur si RegisterHotKey échoue).
- `computer_windows` — `{action: list|focus|wait, windowId?, processName?, title?, timeoutMs? 100-20000}`.
  `wait` : au moins 1 filtre non vide, polling 250 ms borné, `found` ≠ application prête (note incluse).
- `computer_observe` — `{windowId?, region?{x,y,width,height ≤8192}, maxWidth? 16-4096}`.
  Retour : image (≤1280 px) + FrameMeta JSON (frameId, width, height, bounds, scale).
- `computer_act` — `{frameId, actions: [1-12 × ActionSchema], observeAfter?, observeOptions?}`.
  ActionSchema : `{type: click|double_click|move|drag|scroll|keypress|type|wait, x?, y? (0-1000),
  button?, text? ≤2000, keys? ≤8×32, deltaX?/deltaY? ±100, path? ≤20, ms? 1-5000}`.
  **Différence référence** : coords normalisées 0-1000 (décision D2), pas px image.
- `computer_release` — idempotent, best-effort ; envoyé automatiquement en fin de tour.
- **`computer_uia` (ADDITION)** — `{hwnd?, action: list|invoke|set_value, elementId?, value?}` :
  grounding texte sans image (ordre de grounding PLAN.md). Retour compact `id|rôle|nom|bbox`.
  Détection Electron : arbre < ~20 éléments → renvoyer « vision seule recommandée ».

Boucle d'outils (`orchestrator.rs run_turn`, déjà `MAX_TOOL_ITERS=8`) : ajouter timeout par outil
(observe 10 s, act 30 s, uia 2 s), élagage des images **à une frontière de tour** (garder 1-2 images),
earcons/accusés pré-synthétisés pendant les chaînes d'outils, réponse orale forcée au-delà de 8 itérations
(déjà en place).
