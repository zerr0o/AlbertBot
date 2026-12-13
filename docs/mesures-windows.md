# AlbertBot · Mesures V2 sur Windows / Windows V2 measurements

NON MESURÉ / NOT MEASURED. Tous les essais ci-dessous restent à faire. / All runs below are pending.

À faire après une fiche [essai-windows.md](essai-windows.md) réussie, sur le même profil jetable. Suit V2 de [audit-v0.4.1.md](audit-v0.4.1.md) et [premier-lancement.md](premier-lancement.md). / Run only after a passing [essai-windows.md](essai-windows.md) record, on the same disposable profile.

## Français

### Règles

- Profil Windows jetable, compte standard, aucun outil installé sur le poste d’essai. Phrases factices ci-dessous uniquement.
- Ne conserver ni voix, ni texte privé, ni nom, chemin, clé, adresse, capture d’écran ou journal brut. Recopier seulement des nombres et des états.
- Une série = un fichier CSV pour une seule combinaison : langue (FR ou EN), environnement (sans NVIDIA ou NVIDIA) et transcription demandée (CPU ou GPU), configuration (transcription, voix, modèle, fournisseur), équipement (PC, casque, micro) et constantes (version, empreinte, réseau, paramètres). Tout changement ouvre une nouvelle série. Nom neutre, par exemple `serie-FR-sansNVIDIA-01.csv`.
- Une valeur absente reste vide. Vide ne vaut jamais 0. Une erreur, un tour sans son ou un blocage est noté, jamais retiré.
- Même dossier `AlbertBot-Auto` et même empreinte sur les deux environnements. Une demande GPU n’est pas une preuve : de la mémoire GPU occupée ne prouve pas l’inférence CUDA. Sans preuve matérielle (activité GPU de `albertbot.exe` pendant la transcription), noter « CUDA non vérifié » ; un repli CPU se note comme tel.

### Mesure du temps

Origine : relâchement de la touche de parole (cold, warm), appui sur Échap (esc) ou sur la touche de parole pendant la réponse (barge).

- `queued_ms` : premier bloc audio placé dans la file. Valeur interne, pas un son entendu.
- `callback_ms` : premier échantillon de voix d’amplitude absolue ≥ 0,001 (−60 dBFS) copié dans un tampon de sortie CPAL. Valeur interne, pas un son entendu.
- `audible_ms` : premier son de la réponse sur la capture externe.
- `clear_ms` : file audio vidée. Valeur interne.
- `stop_ms` : fin du son sur la capture externe.

Capture externe synchronisée, sur un appareil distinct du poste d’essai (enregistreur 2 voies ou interface audio du PC de mesure) :

1. Voie 1 : sortie casque du poste d’essai par un répartiteur, en signal électrique. Ce signal mesure la sortie, pas l’effet acoustique du casque. Confirmez à l’écoute que la réponse est audible. Pas de micro d’ambiance sur cette voie.
2. Voie 2 : repère de touche, par capteur de contact posé sur la touche ou micro très proche à gain bas.
3. Lire sur la forme d’onde l’écart entre le repère de touche et le premier son de réponse (ou la fin du son). Arrondir à la milliseconde.
4. Désactivez les bips et notifications avant la série. Excluez les aperçus de voix et les messages d’erreur. Seule compte la première parole de la réponse.
5. Recopier les nombres, puis supprimer l’enregistrement sur l’appareil externe. Ne jamais le copier. Sans capture externe fiable, laisser `audible_ms` et `stop_ms` vides.

### Questions factices

Questions sans outil, réponse courte attendue. Même ordre dans chaque série. / No tools, short expected answer. Same order in every series.

| N° | Français | English |
|---|---|---|
| 1 | Combien font sept plus cinq ? | What is seven plus five? |
| 2 | Combien font deux plus trois ? | What is two plus three? |
| 3 | Combien de jours compte une semaine ? | How many days are in a week? |
| 4 | Quel est le contraire de chaud ? | What is the opposite of hot? |
| 5 | Combien de pattes a un chat ? | How many legs does a cat have? |
| 6 | Quel jour vient après lundi ? | What day comes after Monday? |
| 7 | Combien font dix moins quatre ? | What is ten minus four? |
| 8 | De quelle couleur est l’herbe ? | What color is grass? |
| 9 | Combien de minutes compte une heure ? | How many minutes are in an hour? |
| 10 | Quelle saison vient après l’hiver ? | Which season comes after winter? |
| L | Compte lentement de un à trente. | Count slowly from one to thirty. |

### Déroulé d’une série

1. **Cold, 5 tours (id 1 à 5).** Démarrage à froid applicatif : quittez complètement AlbertBot, vérifiez dans le Gestionnaire des tâches qu’aucun `albertbot.exe` ne reste, attendez 30 s, relancez. Windows n’est pas redémarré. Attendez la fin du chargement sans rien toucher, puis posez la question N° id. Seul ce premier tour est noté `cold`.
2. **Warm, 50 tours (id 1 à 50).** Après le 5e cold, sans relance : questions 1 à 10, cinq fois de suite. id = rang du tour. Attendez la fin de chaque réponse puis 3 s.
3. **Esc, 10 tours.** Question L. Au premier mot entendu, appuyez sur Échap. Puis posez la question 2 : le compte ne doit pas reprendre. `ok` si le son s’arrête et que la nouvelle réponse est correcte, sans reprise.
4. **Barge, 10 tours.** Question L. Au premier mot entendu, maintenez la touche de parole, posez la question 2, relâchez. `ok` si le son s’arrête et que la nouvelle réponse est correcte, sans reprise du compte.

États : `ok`, `error` (erreur affichée, réponse fausse, reprise du compte), `silent` (aucun son de réponse), `blocked` (tour impossible : fournisseur, matériel, installation). Une réponse correcte uniquement à l’écran est `silent`.

### Ressources Windows

Avec le Gestionnaire des tâches, onglet Détails, sans outil ajouté. Colonnes : Processeur, Mémoire (jeu de travail privé actif), Taille de validation (mémoire privée engagée), Mémoire GPU dédiée, Moteur GPU. Relevez les deux mémoires séparément en Mio. Indiquez « non disponible » si un compteur manque. Vitesse d’actualisation : Normale.

| Point | Moment |
|---|---|
| Avant | Poste au repos, AlbertBot fermé : mémoire GPU dédiée totale (onglet Performances). |
| Chargé | AlbertBot chargé, 60 s de repos : RAM privée, CPU moyen observé, VRAM dédiée. |
| Pic | Valeurs maximales vues pendant la série warm. |
| Après | 60 s après le dernier tour : mêmes valeurs. |

- Noter `albertbot.exe` seul. Un serveur de langage local est un autre processus : relevez-le à part et ne l’ajoutez pas. Objectif du profil léger : environ 1 Go de VRAM dédiée pour AlbertBot, hors modèle de langage.
- CPU en % de tous les cœurs, comme affiché. L’échantillonnage d’environ 1 s manque les pics brefs : un pic relevé est une borne basse.
- Sans GPU NVIDIA, DirectML peut utiliser un autre GPU : noter le moteur GPU affiché, sans conclure.

### Fiche CSV

Saisie manuelle dans un éditeur de texte, une ligne par tour. Ne rien ajouter d’autre au fichier.

```csv
phase,id,status,queued_ms,callback_ms,audible_ms,clear_ms,stop_ms
cold,1,ok,,,,,
warm,1,silent,,,,,
esc,1,ok,,,,,
barge,1,error,,,,,
```

- `phase` : `cold`, `warm`, `esc` ou `barge`. `id` : entier positif, unique dans sa phase.
- `status` : `ok`, `error`, `silent` ou `blocked`.
- Durées en millisecondes entières, 0 ou plus. Non mesuré : vide.
- `cold` et `warm` : `queued_ms`, `callback_ms`, `audible_ms`. `esc` et `barge` : `clear_ms`, `stop_ms`. Autres colonnes vides.

**Où lire les mesures internes.** Sur le seul profil jetable, après chaque série et avant toute relance (le fichier est remis à zéro), ouvrez localement `logs/albertbot-latency.jsonl`. Pour chaque démarrage à froid, relevez les valeurs avant de quitter. Ne transférez pas le journal. Le repère logiciel est la réception de la touche par le relais d’entrée de l’application, pas le contact physique. Les millisecondes internes sont tronquées. `callback_ms` date la copie, sans corriger la position de l’échantillon dans le tampon ni la latence du périphérique. Le bip de relâchement dure 90 ms et peut retarder la voix : si les bips étaient actifs, conservez la série à part et recommencez sans bips.

- Pour `cold` et `warm`, relevez `queued_ms` et `callback_ms` sur la ligne `turn_done` avec `ptt:true` du tour correspondant. Le bip et l’aperçu sont exclus. L’ancien événement `tts_first_audio` ne doit pas servir de référence. `silent:true` signale l’absence de signal détecté par le logiciel, sans prouver ce qui a été entendu.
- Pour `esc` et `barge`, relevez `clear_ms` uniquement pour un appui réel, sur la ligne `escape_stop` ou `barge_in`. Le champ `ms` est la durée du tour, pas le délai de coupure.
- Gardez la correspondance avec l’ordre des essais. Ni la question de reprise après interruption, ni un tour tapé au clavier ne comptent dans les 50 tours. Marquez `error` en cas d’appel d’outil, de transcription ou de réponse en échec. S’il manque une ligne ou si l’association est ambiguë, laissez la mesure vide.

Synthèse hors ligne sur le PC de construction, avec le CSV seul : `.\mesures.ps1 -Csv .\serie.csv`. Cible à chaud : p95 de `audible_ms` strictement inférieur à 2 000 ms. Sans 50 tours `warm` corrects et 50 mesures externes, la cible n’est pas démontrée. Le script ne donne pas de verdict. Il calcule la médiane usuelle et le p95 au rang supérieur (48e sur 50) sur les valeurs présentes des seuls tours `ok`, par phase et mesure. Rapporter médiane, p95, nombre de mesures et chaque état.

## English

### Rules

- Disposable Windows profile, standard account, no tools installed on the test PC. Use only the dummy questions above.
- Keep no voice, private text, names, paths, keys, addresses, screenshots or raw logs. Copy only numbers and states.
- One series = one CSV file for one combination: language (FR or EN), environment (without NVIDIA or NVIDIA) and requested speech recognition (CPU or GPU), configuration (speech recognition, voice, model, provider), hardware (PC, headset, mic) and constants (version, hash, network, settings). Any change starts a new series. Use a neutral name such as `serie-EN-noNVIDIA-01.csv`.
- A missing value stays empty. Empty never means 0. Record errors, silent turns and blocks. Never drop them.
- Same `AlbertBot-Auto` folder and hash on both environments. A GPU request is not proof: used GPU memory does not prove CUDA inference. Without hardware evidence (GPU activity of `albertbot.exe` during speech recognition), record “CUDA not verified”; record a CPU fallback as such.

### Timing

Origin: talk key release (cold, warm), Esc press (esc) or talk key press during the answer (barge).

- `queued_ms`: first audio block queued. Internal value, not heard sound.
- `callback_ms`: first voice sample at absolute amplitude ≥ 0.001 (−60 dBFS) copied into a CPAL output buffer. Internal value, not heard sound.
- `audible_ms`: first sound of the answer on the external capture.
- `clear_ms`: audio queue cleared. Internal value.
- `stop_ms`: end of sound on the external capture.

Synchronized external capture, on a device separate from the test PC (2-channel recorder or the audio interface of a measuring PC):

1. Channel 1: test PC headphone output through a splitter, electrical signal. This measures the output, not the acoustic response of the headphones. Listen to confirm the answer is audible. No room mic on this channel.
2. Channel 2: key marker, from a contact sensor on the key or a very close mic at low gain.
3. Read on the waveform the gap between the key marker and the first answer sound (or the end of sound). Round to the millisecond.
4. Disable beeps and notifications before the series. Exclude voice previews and error messages. Only the first speech of the answer counts.
5. Copy the numbers, then delete the recording on the external device. Never copy it. Without a reliable external capture, leave `audible_ms` and `stop_ms` empty.

### Series steps

1. **Cold, 5 turns (id 1 to 5).** App cold start: quit AlbertBot completely, check in Task Manager that no `albertbot.exe` remains, wait 30 s, relaunch. Windows is not restarted. Wait for loading to finish without input, then ask question number id. Only this first turn is recorded as `cold`.
2. **Warm, 50 turns (id 1 to 50).** After the 5th cold turn, without relaunch: questions 1 to 10, five times in a row. id = turn rank. Wait for each answer to end, then 3 s.
3. **Esc, 10 turns.** Question L. At the first heard word, press Esc. Then ask question 2: counting must not resume. `ok` if sound stops and the new answer is correct without resuming the count.
4. **Barge, 10 turns.** Question L. At the first heard word, hold the talk key, ask question 2, release. `ok` if sound stops and the new answer is correct, without the count resuming.

States: `ok`, `error` (error shown, wrong answer, count resumes), `silent` (no answer sound), `blocked` (turn impossible: provider, hardware, installation). A correct on-screen-only answer is `silent`.

### Windows resources

Use Task Manager, Details tab, no added tools. Columns: CPU, Memory (active private working set), Commit size (private committed memory), Dedicated GPU memory, GPU engine. Record both memory figures separately in MiB. Mark missing counters as unavailable. Update speed: Normal.

| Point | When |
|---|---|
| Before | Idle PC, AlbertBot closed: total dedicated GPU memory (Performance tab). |
| Loaded | AlbertBot loaded, 60 s idle: private RAM, observed average CPU, dedicated VRAM. |
| Peak | Highest values seen during the warm series. |
| After | 60 s after the last turn: same values. |

- Record `albertbot.exe` only. A local language server is another process: record it separately and do not add it. Light profile target: about 1 GB of dedicated VRAM for AlbertBot, excluding the language model.
- CPU as a percentage of all cores, as displayed. Sampling at about 1 s misses short peaks: a recorded peak is a lower bound.
- Without an NVIDIA GPU, DirectML may use another GPU: record the GPU engine shown, draw no conclusion.

### CSV record

Type it by hand in a text editor, one line per turn, following the CSV record above. Add nothing else to the file. Same fields, values and empty-cell rules.

**Where to find internal timings.** On the disposable profile only, open `logs/albertbot-latency.jsonl` locally after each series, before relaunching (the file resets). For each cold start, take the measurements before quitting. Do not transfer the log. The internal reference is the key event reaching the app’s input relay, not physical contact. Internal milliseconds are truncated. `callback_ms` timestamps the copy, without adjusting for the position of the sample in the buffer or for device latency. The 90 ms release cue can delay speech. If cues were enabled, keep that series separate and repeat with cues off.

- For `cold` and `warm`, take `queued_ms` and `callback_ms` from the matching `turn_done` line with `ptt:true`. Cues and previews are excluded. Do not use the old `tts_first_audio` event. `silent:true` means the software detected no signal, not proof of what was heard.
- For `esc` and `barge`, take `clear_ms` only for an actual key press, on `escape_stop` or `barge_in`. The `ms` field is turn duration, not stop delay.
- Match rows in test order. Follow-up questions after interruptions and typed input do not count toward the 50 turns. Mark tool calls, transcription failures and failed answers as `error`. If a record is missing or ambiguous, leave the field blank.

Offline summary on the build PC, with the CSV only: `.\mesures.ps1 -Csv .\serie.csv`. Warm target: `audible_ms` p95 strictly below 2,000 ms. Without 50 correct `warm` turns and 50 external timings, the target remains unproven. The script gives no verdict. It computes the usual median and nearest-rank p95 (48th of 50) for each phase and metric using only available values on `ok` turns. Report median, p95, number of measurements and every state.

## Autocontrôle sans matériel / Offline self-check

**Données fictives, jamais une mesure d’AlbertBot. / Dummy data, never an AlbertBot measurement.**

Depuis la racine du dépôt, le [banc Windows](../tests/scripts.ps1) exécute les contrôles de copie et de statistiques dans un dossier temporaire local. Il vérifie une série complète de 75 tentatives fictives, l’extrait ci-dessous et les refus de CSV mal formés. Il ne consulte aucun journal et ne lance pas AlbertBot. Utilisez un dossier `%TEMP%` NTFS hors synchronisation, liens et `target`.

From the repository root, the [Windows tests](../tests/scripts.ps1) run copy and statistics checks in a local temporary folder. They verify a full sample of 75 dummy attempts, the example below and malformed CSV rejections. They neither read logs nor start AlbertBot. Use a local NTFS `%TEMP%` outside synced folders, links and `target`.

```powershell
powershell.exe -NonInteractive -NoProfile -File ./tests/scripts.ps1
pwsh.exe -NonInteractive -NoProfile -File ./tests/scripts.ps1
```

Les colonnes et les états doivent correspondre exactement. Une durée non mesurée est une cellule vide, sans espace ni caractère invisible. L’identifiant et les durées acceptent au plus neuf chiffres ASCII, sans signe. L’identifiant ne commence pas par zéro.

Columns and statuses must match exactly. Leave unmeasured cells empty, without spaces or invisible characters. IDs and timings accept up to nine ASCII digits without signs. IDs cannot start with zero.

Copiez ce bloc dans un nouveau fichier `simulation.csv`, puis exécutez `.\mesures.ps1 -Csv .\simulation.csv` depuis la racine du dépôt. / Copy this block into a new `simulation.csv`, then run `.\mesures.ps1 -Csv .\simulation.csv` from the repository root.

```csv
phase,id,status,queued_ms,callback_ms,audible_ms,clear_ms,stop_ms
warm,1,ok,0,9,13,,
warm,2,ok,,0,,,
warm,3,silent,1,,,,
warm,4,error,332,334,8000,,
warm,5,blocked,,,,,
esc,1,ok,,,,0,1
```

Extrait des résultats attendus / Excerpt of expected results:

```text
phase=warm mesure=queued_ms n_ok=2 n=1 manquants=1 p50=0 p95=0
phase=warm mesure=callback_ms n_ok=2 n=2 manquants=0 p50=4.5 p95=9
phase=warm mesure=audible_ms n_ok=2 n=1 manquants=1 p50=13 p95=13
phase=barge mesure=stop_ms n_ok=0 n=0 manquants=0 p50=NA p95=NA
total tentatives=6 prevu=75 ok=3 error=1 silent=1 blocked=1
```

Les colonnes `manquants` comptent les valeurs absentes parmi les tours `ok`. La valeur `8000` de la ligne `error` ne doit pas entrer dans le calcul. Dupliquez la première ligne de données : le script doit refuser le doublon (code 1).

`manquants` counts missing values among `ok` turns. The `8000` on the `error` row must not enter the calculation. Duplicate the first data row: the script should reject the duplicate (exit code 1).
