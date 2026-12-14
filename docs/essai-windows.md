# AlbertBot · Essai privé sur Windows x64 / Private Windows x64 test

NON TESTÉ / NOT TESTED. Un dossier préparé ne prouve pas le démarrage. / A prepared folder is not proof of startup.

## Français

1. Un seul exécutable, deux environnements : d’abord un Windows x64 vierge sans NVIDIA (repli CPU attendu), puis un système NVIDIA compatible. Utilisez chaque fois un compte standard jetable, sans outils de développement, ancienne installation, clé personnelle, session Codex ni variable ALBERTBOT_ROOT ou ALBERTBOT_CONFIG. Aucun partage ni publication.
2. Sur le poste de construction, `.\release.ps1 -Trial` produit l’unique dossier AlbertBot-Auto et son relevé `CONTROLE.txt`. Copiez ce dossier neuf, intact, sur un disque local inscriptible, hors synchronisation, hors Program Files et hors de tout dossier nommé target. Gardez espeak-ng-data à côté de l’exécutable. Vérifiez la copie comme indiqué ci-dessous. Ne recopiez jamais un dossier déjà lancé.
3. Branchez micro et casque. Ouvrez albertbot.exe sans élévation. Si Windows bloque le lancement (SmartScreen, DLL, point d’entrée), ne contournez pas l’alerte. Notez le blocage et le code ou la DLL, sans chemin. DirectML et Visual C++ x64 sont requis. Le GPU est facultatif (voir CUDA ci-dessous). Ne téléchargez pas de DLL isolée. Toute correction ouvre une nouvelle tentative, sans effacer le premier échec.
4. Dans les réglages, choisissez Français. Dans Installation, cliquez sur « Tout installer : transcription et Kokoro ». Attendez « Installé » pour les deux lots. Avant la première demande, vérifiez aussi « Chargé » dans Transcription. Source : Hugging Face. Cliquez sur « Tester » à la ligne Voix. Il faut entendre une phrase en français.
5. Dans Modèle, choisissez un serveur local de test déjà disponible ou un fournisseur de test autorisé dans « Ajout rapide ». Aucun serveur de langage n’est inclus. L’abonnement ChatGPT nécessite une session Codex existante. Vérifiez l’adresse, puis, si nécessaire, cliquez sur « Enregistrer la clé » avec une clé de test. Utilisez « Lister les modèles » pour choisir le modèle ou saisissez son identifiant. Cliquez sur « Utiliser ce fournisseur » s’il n’est pas actif. Sans fournisseur autorisé, notez « bloqué ».
6. Dans Touches, vérifiez le mode agent. Sans bouton latéral, cliquez sur « Enregistrer une combinaison », maintenez une touche ou combinaison disponible, puis relâchez. Ne choisissez pas Échap. Cliquez sur « Appliquer » et attendez la fin du rechargement. Si l’enregistrement est indisponible, appliquez d’abord le modèle, puis revenez dans Touches.
7. Maintenez la touche de parole, demandez « Combien font sept plus cinq ? », relâchez. Il faut entendre douze en français. Demandez de compter jusqu’à trente. Interrompez avec Échap, puis demandez « Combien font deux plus trois ? ». Il faut entendre cinq, sans reprise du compte.
8. Passez à English sans redémarrage. Répétez les trois demandes en anglais. Quittez complètement puis relancez : l’anglais doit rester sélectionné. Revenez en français sans redémarrage et vérifiez la voix. Un modèle listé, un aperçu vocal ou du texte à l’écran ne prouvent pas une réponse vocale complète.

## English

1. One executable, two environments: first clean Windows x64 without NVIDIA (CPU fallback expected), then a compatible NVIDIA system. Each time, use a disposable standard account without development tools, a previous installation, personal keys, a Codex session or ALBERTBOT_ROOT or ALBERTBOT_CONFIG overrides. Do not share or publish the build.
2. On the build PC, `.\release.ps1 -Trial` creates the single AlbertBot-Auto folder and its `CONTROLE.txt` record. Copy this fresh, intact folder to a writable local drive outside synced folders, Program Files and any folder named target. Keep espeak-ng-data next to the executable. Check the copy as described below. Never copy a used folder.
3. Connect a microphone and headphones. Open albertbot.exe without admin rights. If Windows blocks startup (SmartScreen, DLL, entry point), do not bypass the warning. Record the block and the code or DLL, without a path. DirectML and the x64 Visual C++ runtime are required. The GPU is optional (see CUDA below). Do not download individual DLLs. Record any fix as a new attempt. Keep the first failure on record.
4. In Settings, choose English. In Installation, click “Install all: transcription and Kokoro”. Wait for both packs to say “Installed”. Before the first request, also check for “Loaded” under Transcription. Source: Hugging Face. Click “Test” on the Voice row. You must hear an English sentence.
5. In Model, choose an available local test server or an authorized test provider under “Quick add”. No language server is included. The ChatGPT subscription requires an existing Codex session. Check the address, then use “Save key” with a test key if needed. Use “List models” to pick a model or enter its ID. Click “Use this provider” if not active. Without an authorized provider, record “blocked”.
6. Check agent mode on the Shortcuts page. If your mouse has no side button, click “Record a combination”, hold an available key or combination, then release. Do not choose Esc. Click “Apply” and wait for the reload to finish. If recording is unavailable, apply the model first, then return to Shortcuts.
7. Hold the talk key, ask “What is seven plus five?” and release. You must hear twelve in English. Ask AlbertBot to count to thirty. Interrupt with Esc, then ask “What is two plus three?” You must hear five without the count resuming.
8. Switch to Français without restarting and repeat all three requests in French. Quit completely and relaunch: French must still be selected. Switch back to English without restarting and check the voice. A listed model, preview or on-screen text is not an end-to-end voice response.

## Contrôle avant lancement / Check before starting

En PowerShell 64 bits, depuis le **dossier parent**, placez le script de confiance `controle-essai.ps1` à côté du dossier copié, jamais dedans. Remplacez les 64 zéros par le SHA-256 de `SHA256SUMS.txt` lu dans `CONTROLE.txt` sur le poste de construction. Ne prenez pas l’empreinte sur la copie.

Use 64-bit PowerShell in the **parent folder**. Put the trusted `controle-essai.ps1` script next to the copied folder, never inside. Replace the 64 zeros with the SHA-256 of `SHA256SUMS.txt` from `CONTROLE.txt` on the build PC. Do not take the hash from the copy.

```powershell
.\controle-essai.ps1 -Dossier .\AlbertBot-Auto -Manifeste '0000000000000000000000000000000000000000000000000000000000000000'
```

Exigez `OK Auto` et comparez l’empreinte affichée de `albertbot.exe` au même relevé externe : elle doit être identique sur les deux environnements. Le script contrôle aussi les données vocales et refuse les ajouts. En cas de blocage, de référence absente ou d’écart, arrêtez-vous sans contourner la protection. Le contrôle ne prouve ni l’identité de l’éditeur ni le démarrage. Pour relever la version de DirectML, si disponible :

Require `OK Auto`. Compare the reported `albertbot.exe` hash with the same external record: it must match on both environments. The script also checks the voice data and rejects extra files. Stop on a blocked script, missing reference or mismatch. Do not bypass protections. This does not verify publisher identity or startup. To record the DirectML version, if available:

```powershell
(Get-Item -LiteralPath "$env:WINDIR\System32\DirectML.dll" -ErrorAction SilentlyContinue).VersionInfo.FileVersion
```

**CUDA 13.** Le runtime CUDA est lié statiquement. cuBLAS 13 n’est pas dans le dossier : l’application le cherche à côté de l’exécutable, puis dans `%CUDA_PATH%\bin\x64` ou `%CUDA_PATH%\bin`. Il faut aussi un GPU NVIDIA 0 de capacité de calcul ≥ 7.5 et un pilote compatible. Sinon, l’application se replie sur le CPU : ce n’est pas un échec de démarrage. Préférez une installation CUDA 13 existante ; une DLL ajoutée à côté de l’exécutable fait échouer les contrôles suivants et se note comme prérequis ajouté. « Tout installer » utilise Parakeet sur CPU. Pour l’essai GPU, installez aussi Whisper Large-v3 Turbo Q5, sélectionnez-le dans Transcription, appliquez et répétez les demandes. Notez séparément la **demande GPU** (réglage, libellé) et la **preuve matérielle** (activité observée du GPU pour albertbot.exe pendant la transcription). Sans preuve, écrivez « CUDA non vérifié ».

**CUDA 13.** The CUDA runtime is statically linked. cuBLAS 13 is not in the folder: the app looks next to the executable, then in `%CUDA_PATH%\bin\x64` or `%CUDA_PATH%\bin`. It also needs NVIDIA GPU 0 with compute capability ≥ 7.5 and a compatible driver. Otherwise the app falls back to the CPU: this is not a startup failure. Prefer an existing CUDA 13 installation; a DLL added next to the executable makes later checks fail and counts as an added prerequisite. “Install all” uses Parakeet on the CPU. For the GPU test, also install Whisper Large-v3 Turbo Q5, select it under Transcription, apply and repeat the requests. Record the **GPU request** (setting, label) separately from **hardware evidence** (observed GPU activity for albertbot.exe during speech recognition). Without evidence, record “CUDA not verified”.

## 0.5 · Regarde ça / Look at this

**FR.** Sur le profil d’essai, utilisez une voix locale et un modèle de test acceptant les images. Observez les requêtes côté modèle sans les conserver. Activez le contrôle du PC pour cet essai seulement. Deux fenêtres du Bloc-notes, sur un seul écran : A contient `TEST-A : fichier absent`, B contient `TEST-B`. Vérifiez l’adresse sur le bandeau pendant chaque appui.

1. Dans A, sélectionnez `fichier absent` puis dites « Albert, regarde ça : reformule ce passage ». Attendu : uniquement cette sélection comme contexte, sans image, sans outil, texte d’origine intact. Sans sélection, aucune requête.
2. Maximisez A : « Regarde cette fenêtre : explique l’erreur ». Attendu : une image de la zone cliente de A, pas de barre des tâches ni de B. Couvrez une partie de la zone avec une fenêtre toujours au premier plan sans changer la cible : refus.
3. Recommencez en passant de A à B avant de relâcher la touche : refus, aucun contexte envoyé. Désactivez le contrôle du PC et appliquez : les deux commandes sont refusées. Aucune analyse dans l’historique.

**EN.** Use a local voice and a test vision model on the trial profile. Inspect requests at the model without retaining them. Enable computer use only for this check. On one display, open two Notepad windows: A contains `TEST-A: file missing`, B contains `TEST-B`. Check the address on the overlay while holding the key each time.

1. In A select `file missing`, then say “Hey Albert, look at this: rewrite the passage”. Expect only the selected context, no image, no tools and no edits. With no selection, expect no request.
2. Maximize A: “Look at this window: explain the error”. Expect one image of A’s client area, no taskbar or B. Cover part of the client area with an always-on-top window without switching focus: expect refusal.
3. Switch from A to B before releasing the key: expect refusal and no context sent. Turn off computer use and apply: both commands must be refused. No analysis in history.

## 1.0-dev · Mains libres facultatif / Optional hands-free mode

Essai privé, sans action sensible. Déconnecter les outils non nécessaires. Noter les écarts, jamais les paroles privées. / Private test, no sensitive actions. Disconnect unnecessary tools. Record discrepancies, not private speech.

1. Profil neuf : vérifier que la touche fonctionne et que l’option est éteinte. Passer en français, activer **Touches → Mains libres (français)** et appliquer. / On a fresh profile verify push-to-talk and the default off state. Switch to French, enable hands-free in Shortcuts and apply.
2. Attendre « Micro actif ». Tester 30 s de silence, clavier, bruit ambiant, parole sans « Albert », phrase commençant par « Albert » : aucun bip ni demande, sauf pour « Albert » dit seul. / Wait for the microphone indicator. Try 30 s of silence, typing, ambient noise, unrelated speech and a sentence starting with “Albert”: no beep or request, only “Albert” alone wakes it.
3. Dire « Albert » seul. Vérifier le bip habituel (Sons d’appui activés), puis refaire sons coupés : bandeau seul. Dire « Quelle heure est-il ? » : derniers mots provisoires visibles sur le bandeau pendant la parole, départ après 0,5 s de silence, sans délai de 2 s, bip descendant à la capture (aucun bip sons coupés). Une seule demande. Bandeau de veille stable, sans clignotement, pendant 2 min. / Say “Albert” alone. Check the usual beep, then the banner with press sounds off. Ask the time: provisional last words show on the overlay while speaking; it runs after 0.5 s of silence, no 2 s delay, descending capture beep (none with sounds off), one request only. Standby banner stays steady, no flicker, for 2 min.
4. Dire « Albert » puis rester muet 5 s : retour en veille, aucune action. Dire « Albert » puis « Annule » : aucune action. Dire « Albert » puis appuyer sur la touche avant la parole, puis pendant la transcription : annulation, pas de lecture des notifications ni nouvelle demande. / Check 5 s timeout, “Annule” alone and talk-key cancel before speech and during transcription: no action, no notification readout, no new request.
5. Pendant une réponse au haut-parleur : pas d’auto-déclenchement. Couper avec la touche et poser une autre question : comportement habituel. Échap après le bip puis pendant la réponse : suspension, retour à la touche. Confirmation demandée : inchangée. / Check speaker feedback, normal push-to-talk interruption, Esc after the beep and during playback, and unchanged confirmations.
6. Réponse affirmative (« Quelle heure est-il ? ») jouée : bip (bandeau seul sons coupés), puis répondre sans « Albert » (« Je préfère le format 24 heures. ») : demande envoyée. Enchaîner une deuxième réponse directe ; « oui/non » accepté comme réponse. Après une réponse, rester muet 5 s : retour en veille, « Albert » de nouveau requis ; appuyer sur la touche : annulation simple. Erreur, réponse interrompue, notification ou confirmation : pas de réponse directe, « oui » parlé refusé, touche exigée. / Played statement answer (time): beep (banner only with sounds off), then say “Je préfère le format 24 heures” without “Albert”: request sent. Chain a second direct reply; “oui/non” accepted. After an answer, 5 s silence returns to standby and “Albert” is needed again; the talk key cancels. Error, interrupted answer, notification or confirmation: no direct reply, spoken “oui” refused, key required.
7. Réappliquer. Verrouiller Windows après le bip, déverrouiller : aucune reprise. Passer en anglais : pas de réveil. Désactiver et appliquer ; retour en français sans réactivation. / Apply again, lock Windows after the beep and unlock: no replay. English: no wake. Turn off and apply; switching back to French must not re-enable listening.
8. Avec les haut-parleurs puis avec un casque, dire « Albert », attendre une seconde après le bip, puis commencer fort et terminer doucement, sans pause. Pas de bip de fin avant les 0,5 s de silence. Refaire sons coupés. Si l’écoute se ferme, relever dans **Journal** le dernier événement `hands_free` et sa durée avant de relancer AlbertBot. / On speakers, then headphones, say “Albert”, wait one second after the beep, then start loudly and finish softly without a pause. No end beep before 0.5 s of silence. Repeat with cues off. If listening stops, note the last `hands_free` event and duration in **Journal** before restarting AlbertBot.
9. Phrase longue : dire « Albert » puis, sans pause, une phrase de plus de 96 caractères et d’environ 20 s (ex. décrire une journée). Les derniers mots évoluent sur le bandeau ; la demande part entière après 0,5 s de silence, rien n’est coupé. Refaire avec la touche maintenue, sans destination de capture affichée : même aperçu, même texte final complet. Dépasser une minute en mains libres : avertissement, aucun envoi partiel. Pendant une autre phrase longue, appuyer sur la touche (mains libres) ou Échap : aperçu effacé, rien d’envoyé. Veille, dictée et confirmation : aucun aperçu. / Long sentence: say “Albert”, then without pausing a sentence over 96 characters and about 20 s. The last words update on the overlay; the full request is sent after 0.5 s of silence, nothing cut. Repeat holding the talk key with no capture destination displayed: same preview, same full final text. Speak for over a minute hands-free: warning, no partial request. During another long sentence, press the talk key (hands-free) or Esc: preview cleared, nothing sent. Standby, dictation and confirmations: no preview.

10. Fin d’échange : après une réponse jouée, dire « Merci » seul : aucune requête au modèle (rien côté serveur de test), retour en veille ; « Albert » la réactive. Refaire avec « OK », « okay » et « Stop », puis avec la touche maintenue. Dire « Merci de dire bonjour » : la demande part à l’agent. Échap et « Suspends l’écoute » : suspension générale, inchangée. / End of exchange: after a played answer, say “Merci” alone: no model request (nothing at the test server), back to standby; “Albert” wakes it again. Repeat with “OK”, “okay” and “Stop”, then holding the talk key. “Merci de dire bonjour” goes to the agent. Esc and “Suspends l’écoute”: unchanged general suspend.

## 1.0-dev · Droits des missions de fond / Background mission permissions

Profil d’essai, dossier de travail jetable, serveur MCP de test seulement. / Trial profile, disposable working folder, test MCP server only.

1. Demander une mission qui exécute une commande PowerShell inoffensive (ex. afficher la date), puis `python --version` si Python est installé : même comportement que l’agent principal. Avec **Confirmer chaque commande PowerShell** activé : demande d’accord par la touche agent, refusée sans réponse. / Ask a mission to run a harmless PowerShell command (e.g. show the date), then `python --version` if Python is installed: same behavior as the main agent. With **Confirm each PowerShell command** on: talk-key approval requested, refused without an answer.
2. Mission qui appelle un outil du serveur MCP de test : appel permis seulement si le serveur et l’outil sont activés. Mission dans le dossier de travail puis hors des dossiers autorisés : mêmes confirmations que l’agent principal. / Mission calling a test MCP tool: allowed only when the server and tool are enabled. Mission inside the working folder, then outside allowed folders: same approvals as the main agent.
3. Contrôle du PC activé : aucun outil Computer Use dans la mission, même si le principal en dispose. Le journal reste indisponible si l’historique est coupé. / Computer use on: the mission has no Computer Use tools even when the main agent does. With history off, journal access is disabled.

`hf_request` / `hf_follow_up` : début après réveil / réponse directe · start after wake / follow-up. `hf_empty` : premier son bref sans parole reconnue, même écoute maintenue jusqu’au délai initial · early empty fragment, same listening window and original deadline. `hf_captured` : fin de phrase · phrase end. `hf_timeout` : pas de parole · no speech. `hf_audio_gap` / `hf_overflow` : flux interrompu / tampon plein · input gap / full buffer. `hf_hud` / `hf_guard` / `hf_output` : bandeau / protection / autre audio · overlay / guard / other audio. `hf_discard` / `hf_rejected` : segment / transcription écarté · discarded segment / transcript. Ces événements ne contiennent ni voix ni texte de la demande. / These events contain no voice or request text.

## 1.0-dev · Écran du HUD et instance unique / HUD display and single instance

Profil d’essai avec au moins deux écrans. Ne noter ni identifiant d’écran ni chemin. / Trial profile with at least two displays. Do not record display IDs or paths.

1. Depuis une ancienne configuration : **Réglages → Comportement → Écran du HUD**, choisir l’écran secondaire, **Appliquer** une fois. Quitter puis relancer : HUD sur ce même écran. / From an older configuration: **Settings → Behavior → HUD display**, select the secondary display, click **Apply** once. Quit and relaunch: the HUD stays on that display.
2. Changer l’écran principal ou l’ordre des écrans dans Windows : le HUD reste sur l’écran choisi. Avec **Écran principal**, il suit le nouveau principal. / Change the primary display or display order in Windows: the HUD stays on the selected display. With **Main display**, it follows the new primary display.
3. Débrancher l’écran choisi : HUD sur le principal. Le rebrancher : HUD de retour sur l’écran choisi, sans nouveau réglage. Un changement de port ou de pilote peut exiger un nouveau choix. / Unplug the selected display: the HUD moves to the primary display. Plug it back in: the HUD returns without a new setting. A port or driver change may require a new choice.
4. Épingler `albertbot.exe` depuis son dossier définitif. AlbertBot dans la zone de notification, recliquer : les réglages s’ouvrent. Recliquer avec les réglages ouverts, puis réduits, puis fermés : la même fenêtre revient ou s’ouvre. Double lancement rapide : une seule icône, un seul assistant, une seule réponse par demande. / Pin `albertbot.exe` from its final folder. With AlbertBot in the notification area, launch it again: settings open. Repeat with settings open, minimized, then closed: the same window returns or opens. Quick double launch: one icon, one assistant, one answer per request.
5. **Quitter** depuis l’icône, puis relancer : AlbertBot démarre normalement. L’épinglage reste inchangé. Une icône masquée par Windows n’est pas un échec. / Use **Quit** from the icon, then relaunch: AlbertBot starts normally. Pinning is unchanged. An icon hidden by Windows is not a failure.

## 1.0 · Notifications dans le fil, appui silencieux / Notifications in the thread, silent press

Profil d’essai, serveur de modèle de test : observer les requêtes sans les conserver. / Trial profile, test model server: inspect requests without retaining them.

1. Créer deux rappels (« Rappelle-moi dans une minute… »). À l’échéance, appui bref : lecture complète, puis les éléments apparaissent comme réponse d’Albert dans le fil de l’agent principal, dans l’ordre entendu. Aucune requête côté serveur de test. / Create two reminders. When due, tap the talk key: full readout, then the items appear as Albert replies in the main thread, in spoken order. No request at the test server.
2. Demander « Et celle d’après ? » puis « Ça veut dire quoi ? » sans citer la notification : réponse cohérente ; la requête suivante contient les éléments entendus, filtrés, sans cible de veille. / Ask “Et celle d’après ?” then “Ça veut dire quoi ?” without quoting it: the answer matches; the next request contains the heard items, filtered, with no watch target.
3. Refaire avec « Lis mes notifications » : même résultat. Puis interrompre une lecture (touche ou Échap), rendre la sortie audio indisponible, ou utiliser « Tout marquer comme lu » : rien d’ajouté au fil. Aucune réponse spontanée après une notification. / Repeat with “Lis mes notifications”: same result. Interrupt a readout (key or Esc), mute the audio output, or use “mark all as read”: nothing added. No spontaneous answer after a notification.
4. Maintenir la touche agent 3 s sans parler, puis relâcher : retour au repos, aucune erreur affichée, aucune requête. Mains libres actif : « Albert » réveille ensuite normalement. Débrancher le micro pendant un appui : erreur signalée. / Hold the talk key 3 s silently and release: back to idle, no error shown, no request. With hands-free on, “Albert” then wakes normally. Unplug the microphone during a press: the error is reported.

## 1.0 · Activité et lancement direct / Activity and direct launch

Profil de test isolé, sans documents ouverts ; deux serveurs jetables sur des ports locaux distincts. / Isolated test profile with no open work; two disposable servers on distinct local ports.

1. Contrôle du PC désactivé : « Lance le serveur de démo ». Vérifier l’absence de fenêtre Exécuter. Tester la page séparément ; noter l’id et le changement de l’heure de contrôle dans Activité après 15 s. / Disable computer use. “Start the demo server.” No Run dialog. Check the page separately, note the id and verify the check time advances after 15 s in Activity.
2. Changer de sujet, quitter réellement AlbertBot puis rouvrir dans la même session Windows. « Quels serveurs tournent ? » Un groupe introuvable est indiqué comme tel. Aucun arrêt par PID. / Change topic, quit AlbertBot fully and reopen in the same Windows session. “Which servers are running?” No PID fallback for a missing group.
3. Lancer le second serveur. « Arrête le serveur » doit demander lequel. Nommer son id. Avec la confirmation PowerShell activée, refuser : les deux doivent rester actifs. Nouvelle demande, accepter : seul le groupe choisi doit disparaître. Arrêter le serveur restant et vérifier les deux ports. / Launch the second server. “Stop the server” needs clarification. Name its id. With PowerShell confirmation enabled, decline: both stay up. Ask again, approve: only the chosen group stops. Stop the remaining server and check both ports.
4. Avec au moins 11 missions, vérifier les réglages en haut, 10 lignes par page et une navigation sans perte après rafraîchissement. / With at least 11 missions, check settings at the top, 10 rows per page and navigation after refresh.

## Fiche à remplir séparément / Record separately

Une fiche par machine et tentative. Ne pas noter de noms, chemins, clés, adresses, texte privé ni données audio. / One record per machine and attempt. Exclude names, paths, keys, addresses, private text and audio data.

Date UTC : ____   Windows x64 (build) : ____   Environnement / Environment (sans/with NVIDIA) : ____
SHA-256 albertbot.exe : ____   Tentative / Attempt : ____
SHA-256 SHA256SUMS.txt : ____   Concordance / Match : ____
Compte standard et profil neuf / Fresh standard profile : ____
GPU 0 et capacité / GPU 0 and compute capability : ____   cuBLAS 13 (source) : ____
DirectML (version ou absent / version or missing) : ____
Prérequis ajoutés / Added prerequisites : ____
Transcription / Speech recognition : ____   Demande GPU / GPU request : ____   Preuve matérielle / Hardware evidence : ____
Modèle de test et voix / Test model and voices : ____

Pour chaque ligne : non testé, réussi, échec ou bloqué + référence anonymisée.
For each row: not tested, pass, fail or blocked + anonymized evidence ID.

Démarrage / Startup : ____
Installation et voix / Installation and voice preview : ____
Modèle actif + touche de parole / Active model + talk key : ____
Première réponse audible FR / First audible FR answer : ____
Mains libres FR : « Albert » seul, bip, 0,5 s, 5 s, annulation, arrêt, verrouillage, bip de fin, réponse directe après affirmation, enchaînement, protections, sans clignotement, phrase longue + texte en direct, fin par « Merci »/« OK »/« Stop » / Hands-free: “Albert” alone, beep, 0.5 s, 5 s, cancel, stop, lock, end beep, direct reply after statement, chaining, protections, no flicker, long sentence + live text, end with “Merci”/“OK”/“Stop” : ____
Missions : PowerShell, Python, MCP, dossiers, confirmations, sans contrôle du PC / Missions: PowerShell, Python, MCP, folders, approvals, no computer use : ____
Première réponse audible EN / First audible EN answer : ____
Interruption + demande suivante FR / Interrupt + next request FR : ____
Interruption + demande suivante EN / Interrupt + next request EN : ____
Langue à chaud, relance et retour / Live switch, restart and switch back : ____
Écran du HUD : choix, ordre, principal, absence / HUD display: choice, order, primary, missing : ____
Instance unique : relance, double lancement, réglages fermés ou réduits, Quitter / Single instance: relaunch, double launch, closed or minimized settings, Quit : ____
Erreur ou prérequis manquant / Error code or missing prerequisite : ____
