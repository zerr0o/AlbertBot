# Premier lancement / First run

**Essais privés · Private testing only.** Ce guide décrit le comportement attendu de la version de travail, pas les anciens exécutables. Aucun essai sur une machine neuve n’est attesté ici. / This guide describes the current work, not earlier builds. It is not a clean-machine test report.

[Fiche privée Windows / Private Windows checklist](essai-windows.md) · Une fiche par profil et tentative. / One record per profile and attempt.

[Réglages et bandeau à 100 % et 150 % / Settings and overlay at 100% and 150%](reglages-windows.md) · Protocole bilingue à réaliser sur profil jetable. / Bilingual checks for a disposable profile.

## Français

1. Sur Windows x64, copiez le dossier **AlbertBot-Auto** complet (produit par `.\release.ps1 -Trial`) dans un emplacement où vous pouvez écrire, de préférence hors des dossiers synchronisés. Gardez `espeak-ng-data` à côté de `albertbot.exe`. Le GPU est facultatif : avec CUDA 13 (cuBLAS 13 à côté de l’exécutable ou dans `%CUDA_PATH%\bin\x64` ou `\bin`, GPU 0 ≥ 7.5), l’application peut le demander ; sinon elle se replie sur le CPU. Une demande GPU n’est pas une preuve d’utilisation. Branchez un micro et une sortie audio.
2. Lancez AlbertBot. Dans les réglages, **Français / English** s’applique sans redémarrage. Le changement de langue n’applique pas les autres modifications en attente.
3. Dans **Installation**, lancez le téléchargement de la transcription et de Kokoro. Le transfert vient de Hugging Face. Attendez la fin des deux lots. Sur la ligne **Voix**, cliquez sur **Tester**. Le test doit être **audible**. Pour comparer des voix, ouvrez la page **Voix** et choisissez Kokoro : Siwis parle français, Heart anglais. Tester une ligne ne la sélectionne pas.
4. Dans **Modèle**, choisissez un fournisseur disponible. L’abonnement ChatGPT nécessite une session Codex existante. Pour une API, utilisez **Enregistrer la clé** si elle est requise. Sélectionnez **Utiliser ce fournisseur** si le fournisseur choisi n’est pas actif. Si vous souhaitez rester en local, choisissez un serveur local déjà disponible. Vérifiez son adresse avant d’y envoyer une requête. **Lister les modèles** est une demande volontaire. Un modèle présent dans la liste n’a pas encore répondu ; certains services ne proposent pas de liste. **Configuré · à essayer** indique une adresse et un identifiant saisis, sans requête de test. Vérifiez la mention **Chargé** sur la page **Transcription** avant de parler.
5. Vérifiez **Touches**. Sans bouton latéral, dans **Mode agent**, cliquez sur **Enregistrer une combinaison**, appuyez sur une touche libre puis relâchez. Cliquez sur **Appliquer** et attendez la fin du rechargement. Maintenez la touche de parole, demandez « Combien font sept plus cinq ? » et relâchez. Attendez une réponse **vocale** correcte. Interrompez une réponse plus longue avec **Échap**. Fermez puis relancez pour vérifier que les réglages restent en place.

En cas d’erreur avant l’affichage : corrigez le problème indiqué puis cliquez sur **Réessayer**. **Annuler** quitte l’application. Si le journal est inaccessible, fermez d’abord toute autre copie qui utilise le même dossier puis réessayez. Une erreur d’ouverture audio préserve le journal de la session précédente. Si le TOML est invalide, faites d’abord une copie du fichier. Corrigez la ligne indiquée ou restaurez un fichier valide ; ne partagez pas son contenu. Dans Installation, **Réessayer** reprend un téléchargement interrompu ; **Vérifier et réparer** contrôle les empreintes et peut télécharger les fichiers défectueux.

Si un éditeur verrouille les réglages, fermez le fichier dans cet éditeur puis cliquez sur **Réessayer**. Si les réglages disparaissent pendant une session, restaurez le fichier avant de changer de langue. Si la fenêtre signale un fichier illisible, fermez-la et rouvrez-la après réparation. Ne choisissez **Appliquer** que pour enregistrer l’ensemble du brouillon.

**Si le micro ou la sortie tombe en panne en cours d’utilisation.** Quand Windows signale l’erreur, le bandeau indique le périphérique concerné. AlbertBot interrompt le tour vocal et la dictée, et refuse les réponses en attente. Les réglages restent accessibles. Copiez tout brouillon à conserver, vérifiez l’entrée et la sortie par défaut dans **Paramètres Windows → Système → Son**, puis quittez AlbertBot depuis la zone de notification et relancez-le. **Appliquer** ne rouvre pas les flux. Si une sortie a été débranchée pendant la dictée, vérifiez aussi sa sourdine après reconnexion. Avant de répéter une demande, vérifiez si une action a déjà eu lieu.

## English

1. On Windows x64, copy the **entire AlbertBot-Auto folder** (created by `.\release.ps1 -Trial`) to a writable location preferably outside synced folders. Keep `espeak-ng-data` next to `albertbot.exe`. The GPU is optional: with CUDA 13 (cuBLAS 13 next to the executable or in `%CUDA_PATH%\bin\x64` or `\bin`, GPU 0 ≥ 7.5), the app can request it; otherwise it falls back to the CPU. A GPU request does not prove GPU use. Connect a microphone and speakers or headphones.
2. Start AlbertBot. In Settings, **Français / English** takes effect without a restart. It does not apply other pending changes.
3. In **Installation**, start the speech recognition and Kokoro downloads from Hugging Face. Wait until both finish. Click **Test** on the **Voice** row. You must **hear** the test. To compare voices, open **Voice** and select Kokoro: Heart speaks English, Siwis speaks French. Testing a voice does not select it.
4. In **Model**, choose an available provider. The ChatGPT subscription needs an existing Codex session. For an API, use **Save key** if a key is required. Select **Use this provider** if it is not already active. For local use, select an available local server. Check the address before sending a request. **List models** sends a request only when you click it. A listed model has not yet answered a question. Some providers do not offer a list. **Configured · try it** means a base URL and model ID are set, without a test request. Check for **Loaded** under **Transcription** before speaking.
5. Check **Shortcuts**. If your mouse has no side button, click **Record a combination** in **Agent mode**, then press and release an available key. Click **Apply** and wait for the settings to reload. Hold the talk key, ask “What is seven plus five?” and release the key. Check that you **hear** a correct answer. Press **Esc** to interrupt a longer answer. Quit and restart to check that your settings persist.

If startup fails, correct the indicated issue and click **Retry**. **Cancel** exits. If the log cannot be opened, close any other copy using the same folder and retry. A failure to open audio devices preserves the previous session log. For invalid TOML, make a copy first. Fix the indicated line or restore a valid file. Do not share its contents. In Installation, **Retry** resumes an interrupted download. **Verify and repair** checks file hashes and can download replacement files.

If an editor locks the settings file, close the file in that editor and click **Retry**. If the file goes missing during a session, restore it before switching languages. If Settings reports an unreadable file, close and reopen the window after fixing it. Use **Apply** only to save the entire draft.

**If the microphone or output fails during use.** When Windows reports an error, the overlay identifies the affected device. AlbertBot interrupts the voice turn and dictation and rejects pending answers. Settings remain available. Copy any draft you want to keep. Check the default input and output in **Windows Settings → System → Sound**, then quit AlbertBot from the notification area and restart it. **Apply** does not reopen the streams. If an output was unplugged during dictation, also check its mute setting after reconnecting it. Before repeating a request, check whether an action already took place.

## Contrôles à réaliser / Checks to run

À exécuter uniquement sur un profil de test autorisé, sans données personnelles. / Use only an approved test profile with no personal data.

| Cas / Case | Résultat attendu / Expected result | Preuve / Evidence |
| --- | --- | --- |
| Compte standard, sans NVIDIA / Standard account, no NVIDIA | Même dossier Auto, repli CPU, relever toute DLL manquante / Same Auto folder, CPU fallback, record any missing DLL | À faire / Pending |
| NVIDIA, CUDA 13 / NVIDIA, CUDA 13 | Même empreinte, demande GPU et preuve matérielle notées à part / Same hash, GPU request and hardware evidence recorded separately | À faire / Pending |
| Dossier protégé, journal inaccessible / Protected folder, blocked log | Diagnostic, reprise ou sortie propre / Diagnostic, retry or clean exit | À faire / Pending |
| TOML invalide, marqueur factice / Invalid TOML, dummy marker | Aucun extrait, fichier intact, reprise après correction / No excerpt, file intact, retry works after correction | À faire / Pending |
| Micro absent, sortie absente, format non pris en charge / Missing mic, no output, unsupported format | Diagnostic distinct, reprise sans deuxième instance / Specific diagnostic and same-process retry | À faire / Pending |
| Perte du micro ou de la sortie en session / Loss of input or output during use | Refus du « oui » tardif, arrêt du tour et de la dictée, diagnostic FR/EN, nouvelle demande après relance / Reject a late “yes”, stop turn and dictation, show FR/EN recovery steps, new request after restart | Débranchement et reprise réels à vérifier / Real disconnection and recovery pending |
| Journal déjà ouvert en écriture / Log already open for writing | Pas de troncature ; reprise après fermeture de la première copie / No truncation; retry after closing the first copy | Fichiers temporaires vérifiés, lancement réel à confirmer / Temporary files checked, real startup pending |
| Fichier lisible mais verrouillé par un éditeur, puis déplacé / Readable file locked by an editor, then moved | Signaler le verrou, reprendre sans modification, ne pas recréer un profil incomplet en changeant de langue / Report the lock, retry without changes, avoid creating a partial profile on language switch | Essais Windows en compte standard à confirmer / Standard account on Windows pending |
| Transfert interrompu, copie altérée de même taille / Interrupted transfer, same-size corruption | Reprise, SHA-256, réparation vérifiée / Resume, hash verification and repair | À faire / Pending |
| Souris sans bouton latéral, FR → EN / Mouse without side buttons, FR → EN | Raccourci clavier enregistré, libellé traduit sans modifier la touche, PTT fonctionnel / Keyboard shortcut recorded, localized label with unchanged binding, PTT works | À faire / Pending |
| Abonnement sans session Codex / Subscription without a Codex session | Aide sans chemin privé, choix d’un autre fournisseur puis Appliquer / Guidance without a private path, choose another provider and Apply | À faire / Pending |
| Fournisseur absent, hors ligne, rétabli / Missing, offline and restored provider | Pas de succès fictif, correction par Appliquer / No false success, recover with Apply | À faire / Pending |
| FR → EN → FR, écoute, arrêt et relance / Language round trip, audio, stop and restart | Deux premières réponses correctes, langue conservée / Correct spoken answers in both languages and persisted choice | À faire / Pending |

Noter date, version Windows, empreinte du paquet, environnement (sans/avec NVIDIA), demande GPU, preuve matérielle, langue, cas, résultat et référence de preuve anonymisée. / Record date, Windows version, build hash, environment (with/without NVIDIA), GPU request, hardware evidence, language, case, outcome and anonymized evidence reference.

## Contrôle du PC et notifications / Computer use and notifications

**FR.** Sur un profil neuf, le contrôle du PC est actif pour l’agent principal, sans accord par action. L’ancienne clé avec confirmations ne l’active pas lors d’une mise à niveau. Le modèle peut voir l’écran. Désactivez puis appliquez pour le révoquer. Le profil neuf active les notifications et l’agenda (serveur MCP autorisé requis), les sons nocturnes, les captures du journal et le mains libres en français et en anglais. Dans Outils, **Tous les dossiers** et **Sans confirmation** sont actifs sur un profil neuf. La liste ne limite ni PowerShell ni les serveurs MCP. Vérifiez ces choix avant utilisation. Voir les [contrôles A4](essai-nvidia.md) en environnement jetable.

**EN.** New profiles enable computer use for the main agent without per-action approval. The old setting with prompts does not enable it on upgrade. The model can see the screen. Turn it off and apply to revoke access. New profiles enable notifications, calendar checks (an authorized MCP server is required), night sounds, screenshot history and hands-free mode in English and French. New profiles enable **All folders** and **No confirmations** in Tools. The list does not restrict PowerShell or MCP servers. Review these settings before use. See the [A4 checks](essai-nvidia.md) in a disposable environment.

## Confirmation sur poste d’essai / Confirmation on a test PC

**À faire / Pending.** Profil jetable, fichiers factices et modèle simulé uniquement. Répéter en français et en anglais, à 100 % et 150 %. Ne pas utiliser de compte personnel ni d’action sensible. / Use a disposable profile, dummy files and a simulated model only. Repeat in French and English at 100% and 150% scaling. Do not use a personal account or a sensitive action.

| Cas / Case | Résultat attendu / Expected result |
|---|---|
| Dossier externe, principal puis mission / External folder, main agent then mission | Accès direct en mode Tous les dossiers. Refus hors liste en mode restreint, même sans confirmation. / Direct access in All folders. Restricted mode denies unlisted paths even with prompts off. |
| Sans confirmation désactivé : déplacement simulé vers les skills avec deux chemins longs / No confirmations off: simulated move to skills with two long paths | Deux chemins entiers, même curseur sur le bandeau, ou refus. Pas de « oui » avant le rendu. / Both paths in full even with the pointer on the overlay, or refusal. No “yes” before rendering. |
| Rendu invalidé après l’appui pendant un « oui » simulé / Overlay no longer fits after pressing to answer “yes” | Refus sans effet. Ne pas déduire ce résultat d’un simple changement de DPI si la question est restée entière. / Deny without effects. A DPI change alone does not demonstrate this if the question remained fully visible. |
| Appui avant 45 s, relâchement après expiration / Press before 45 s, release after expiry | Aucun effet ni nouvelle demande. La réponse ne ferme pas la question suivante. / No effect or new request. The answer does not close the next question. |
| Silence, « oui mais… », « yes but… », Échap, changement de langue, verrouillage / Silence, ambiguous answer, Esc, language change, lock | Aucune action, question retirée. Nouvelle demande indépendante possible après reprise. / No action, prompt dismissed. An independent request works after resuming. |

Noter les cas séparément. Ne conserver ni son, ni chemin personnel, ni titre de fenêtre privé. / Record each case separately. Keep no audio, personal paths or private window titles.

## Tour simulé / Simulated turn

```powershell
cargo test --release --locked --offline -p albertbot --lib agent::turn_tests
cargo test --release --locked --offline -p albertbot --lib --features cuda agent::turn_tests
```

**Français.** Chaque cas passe en français et en anglais, avec un fournisseur HTTP simulé sur `127.0.0.1`, sans clé, proxy ni redirection. Les tests emploient le vrai traitement d’un tour, les outils de fichiers dans un dossier temporaire et un accord simulé. Le fichier témoin doit passer de `A` à `AB`, jamais `ABB` lors d’une reprise. Seule une nouvelle demande après une réponse complète doit permettre une deuxième modification. Vérifier aussi : flux interrompu, erreur 503 après écriture, échec sans réessai, lot partiellement réalisé, refus, accord tardif et changement de conservation. Ces tests ne valident pas le microphone, la lecture audio, les fenêtres Windows ni les effets des services externes.

**English.** Each case runs in French and English with a mock HTTP provider on `127.0.0.1`, without credentials, proxies or redirects. Tests exercise real turn processing, file tools in a temporary directory and simulated consent. The test file must change from `A` to `AB`, never `ABB` on recovery. Only a new request after a full reply should allow a second edit. Also check interrupted streams, a 503 after writing, a non-retryable error, a partially completed batch, refusal, late approval and a change of retention. These tests do not validate the microphone, audio playback, Windows UI or external service effects.

## Confidentialité / Privacy

**À faire / Pending.** Profil jetable sans synchronisation, modèle simulé, rappels et fichiers factices. Répéter en français et en anglais. / Disposable local profile without sync, simulated model, dummy reminders and files. Repeat in French and English.

1. Ouvrir Journal avec une ancienne configuration sans options de conservation. Vérifier que l’historique est activé et les captures désactivées. Avec `keep_history = false` dans `[agent]`, l’historique doit rester désactivé. Demander une phrase unique et une mission. Les mesures ne doivent contenir ni cette phrase ni les arguments ; historique désactivé, aucun nouvel historique après redémarrage. / Open History with a legacy configuration that has no retention settings. History must be on and screenshots off. With `keep_history = false` under `[agent]`, history must stay off. Send a unique phrase and a mission. Metrics must not contain the phrase or arguments. With history off, check that no new history appears after restart.
2. Tester l’historique seul, puis avec les captures. Comparer les fichiers attendus dans `logs` et les exports choisis. Désactiver : vérifier que les anciens fichiers sont masqués mais toujours présents. / Test history alone, then with screenshots. Compare the expected files under `logs` and in the selected export folder. Turn retention off: old files must be hidden but still present.
3. Vérifier Annuler et le refus pendant une mission. Au repos, tester séparément chaque effacement. Contrôler après relance les rappels futurs, les exports et un fichier témoin non géré. / Check Cancel and refusal during an active mission. While idle, test each deletion separately. After restart, check future reminders, exports and an unrelated test file.
4. Rendre un fichier géré non supprimable dans ce profil jetable. Le résultat doit signaler un effacement incomplet ; les autres fichiers gérés accessibles doivent être traités. Rétablir les droits, réessayer et vérifier. / Make one managed file undeletable in the disposable profile. The result must report incomplete deletion and still process the other accessible managed files. Restore permissions, retry and verify.

Les dossiers OneDrive et l’effacement des copies synchronisées ne sont pas validés. / OneDrive folders and deletion of synced copies are not validated.
