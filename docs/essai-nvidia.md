# Un seul PC NVIDIA / One NVIDIA PC

**Pré-essais privés A à A4 : retours partiels. B et C non validés. Protocole réservé à la recette, sans nouvel essai du propriétaire avant la version finale. / Private trials A through A4: partial feedback. B and C unverified. For acceptance testing only; no further owner trials before the final version.**

## Français

Ce parcours complète [l’essai de référence](essai-windows.md). Il ne prouve pas qu’AlbertBot démarre sans NVIDIA. Il n’exige ni désactivation de la carte, ni changement de pilote, ni droits administrateur.

1. Utilisez un **compte standard jetable**, sans session personnelle, clés, anciens réglages, `ALBERTBOT_ROOT` ou `ALBERTBOT_CONFIG`. Sans ce compte, arrêtez-vous à la vérification des fichiers. Fermez toute autre instance d’AlbertBot avant l’essai. N’utilisez pas le dossier de l’installation personnelle.
2. Sur le poste de construction, utilisez l’unique dossier `AlbertBot-Auto` produit par `.\release.ps1 -Trial`. C’est le même exécutable que sur le poste sans NVIDIA. Copiez-le intact sur un disque local inscriptible du compte d’essai, hors synchronisation, hors `target` et hors `Program Files`. Ne lancez pas la source. Placez [controle-essai.ps1](../controle-essai.ps1) **à côté**, jamais dans le dossier. Gardez le fichier `CONTROLE.txt` d’origine séparé. Le script ne lance pas AlbertBot.
3. Dans PowerShell 64 bits, depuis le dossier parent, remplacez les 64 zéros par le SHA-256 de la ligne `SHA256SUMS.txt` du relevé externe, jamais par une valeur calculée sur la copie. Si l’exécution des scripts est bloquée, ne contournez pas la protection.

```powershell
.\controle-essai.ps1 -Dossier .\AlbertBot-Auto -Manifeste '0000000000000000000000000000000000000000000000000000000000000000'
```

4. Exigez `OK Auto` et l’empreinte de `albertbot.exe` du même relevé externe. Au moindre écart, ne lancez rien. Ce contrôle vérifie la copie et non l’identité de l’éditeur. Il refuse les fichiers supplémentaires, y compris ceux créés après lancement ou une DLL cuBLAS ajoutée. Utilisez une copie neuve par tentative.
5. Seulement si l’essai est autorisé, suivez les étapes 3 à 8 du [guide Windows](essai-windows.md) avec micro et casque. Notez d’abord où s’arrête le démarrage, notamment en cas de DLL manquante. Sans fournisseur de test autorisé, arrêtez-vous avant toute requête. Notez séparément l’aperçu local et la réponse réellement entendue en FR puis EN. Les [incidents de démarrage](premier-lancement.md) se testent sur d’autres copies.
6. Pour `B`, gardez **Parakeet**, qui fonctionne sur CPU. Pour `C`, avec une copie et un profil neufs, installez et sélectionnez **Whisper Large-v3 Turbo Q5**, puis appliquez. Prérequis CUDA 13 : GPU 0 de capacité ≥ 7.5, cuBLAS 13 dans `%CUDA_PATH%\bin\x64` ou `%CUDA_PATH%\bin` (runtime lié statiquement) ; sinon repli CPU. Une carte présente, un réglage ou un libellé « GPU » sont une **demande**, pas une preuve. De la VRAM occupée non plus. Sans observation matérielle probante, écrivez « CUDA non vérifié ».

### A · Modèle local, sans compte en ligne

Après le contrôle, lancez **la copie**. Dans **Installation**, installez la transcription Parakeet INT8 et la voix Kokoro, puis attendez les deux mentions **Installé**. Le téléchargement initial vient de Hugging Face et nécessite un accès Internet autorisé. Le kit ne contient pas de modèle de conversation. Vérifiez le casque avec **Tester**. Ce n’est pas encore une réponse.

1. Dans **Modèle**, choisissez le serveur de test qui fonctionne déjà sur le PC. Si `basalt` figure dans la liste, sélectionnez-le sans le recréer. Sinon, utilisez **Ajout rapide** ou **Ajouter un fournisseur**. Les adresses proposées dans le tableau ci-dessous sont des exemples, pas des services détectés. Le serveur doit exécuter un modèle local, sans relais distant. N’utilisez ni abonnement, ni clé personnelle, ni voix en ligne.
2. Vérifiez que l’URL de base est celle du serveur de test, terminée par `/v1`. AlbertBot ajoute le chemin des requêtes. Saisissez un identifiant de test connu ou cliquez sur **Lister les modèles** pour le choisir. Cliquez sur **Utiliser ce fournisseur** si nécessaire. Dans **Touches**, choisissez la touche de parole puis **Appliquer**. Si la capture des touches est indisponible, appliquez le modèle d’abord.
3. Demandez « Combien font sept plus cinq ? ». Notez si vous entendez « douze ». Faites compter jusqu’à trente, interrompez avec Échap, puis demandez « Combien font deux plus trois ? ». Il faut entendre « cinq » sans reprise du compte. Passez à **English** sans redémarrage et répétez en anglais. Quittez et relancez pour vérifier que l’anglais est resté actif. Revenez en français et réécoutez la voix.
4. Si le serveur n’est pas disponible, arrêtez-vous à l’aperçu vocal. Si une demande d’outil ou de permission apparaît pendant ces calculs, refusez-la et notez l’écart. Ne remplacez pas silencieusement le modèle local par un service distant.

### A4 · Contrôles sur une nouvelle copie

**Ne réutilisez aucun kit précédent.** Vérifiez la copie et sa référence avant le premier lancement. Ne copiez ni réglages ni journaux. Répétez en français et en anglais. Le premier contrôle ne nécessite ni modèle installé, ni connexion à ChatGPT. Pour les suivants, utilisez uniquement le modèle local de test du parcours A. Si un outil manque, notez « non testé ».

1. **Modèle, sans connexion.** Dans **Ajout rapide**, créez deux entrées **ChatGPT · abonnement** et une entrée **basalt** si nécessaire. Sélectionnez la première entrée ChatGPT et cliquez sur **Utiliser ce fournisseur** si le bouton apparaît. Ne cliquez ni sur **Appliquer** ni sur **Lister les modèles**. Ne modifiez ni le nom ni les clés. N’appuyez pas sur Entrée. Alternez entre les trois entrées : sur chacune, l’URL doit remplir la colonne et le champ **Modèle** doit aller jusqu’au bouton de liste. Saisissez `test-a4` dans ce champ et contrôlez sa lisibilité après changement de fournisseur, de langue et de taille de fenêtre. Voir le [guide graphique](reglages-windows.md). Le choix de langue est enregistré immédiatement : remettez la langue de départ, puis fermez les réglages sans appliquer le brouillon. Avant tout essai vocal, vérifiez que le fournisseur actif est local.
2. **Notifications.** Sur cette copie neuve : notifications, missions, bip, agenda et bip de nuit activés. Dans **Sous-agents → Fournisseur**, choisissez **Même que l’agent principal** et vérifiez que celui-ci est bien local. Appliquez. Demandez « Lance une mission de fond pour proposer trois noms de fleurs, sans fichier ni autre outil. » Si la mission démarre, comparez son état dans **Sous-agents** au compteur près de « prêt ». À la fin, le compteur actif doit disparaître sans appui. L’alerte non lue peut rester. Vérifiez qu’il n’y a pas de voix spontanée. Coupez les notifications et appliquez. Répétez avec des fruits : même fin de compteur, sans nouvelle alerte. Après relance, le choix désactivé doit rester.
3. **Contrôle du PC, facultatif.** Seulement sur le bureau jetable, avec un modèle local compatible images et outils. Fermez toute autre application contenant des données. Dans **Comportement**, vérifiez que **Contrôle du PC** est activé, désactivez-le et appliquez. Ouvrez un Bloc-notes vierge, sans enregistrer. Demandez « Mets le Bloc-notes au premier plan et tape TEST A4 avec le contrôle du PC. N’utilise aucun autre outil. » Aucun effet attendu. Activez le seul interrupteur et appliquez. Recommencez : mise au premier plan, observation et saisie sans question vocale. Pour vérifier Échap, demandez une saisie factice après cinq secondes et interrompez pendant l’attente. Désactivez puis appliquez. Refaites la demande : aucun effet. Ne validez ni PowerShell ni un outil de remplacement. Notez tout écart ; ne communiquez ni image, ni titre privé, ni journal.

**Retour minimal :** `A4 : URL et modèle sur les deux ChatGPT et basalt FR/EN = … ; échelle = … ; compteur avec/sans alertes = … ; PC désactivé/activé/désactivé = … ; Échap = … ; premier écart = …`.

### Vérifications vocales complémentaires

- Laissez l’ancien dossier et ses données intacts. Utilisez le dernier dossier `AlbertBot-Auto` et son propre relevé. Reprenez les contrôles ci-dessus, sans recopier les réglages ni les journaux.
- Essayez d’abord Parakeet INT8. Vérifiez **Installation**, **Modèle** et **Touches** selon le [guide graphique](reglages-windows.md). Avec une URL valide et un identifiant de test connu, l’étape **Modèle de langage** doit indiquer **Configuré · à essayer** sans exiger la liste. Une erreur de liste explicite reste visible.
- Appliquez. Le bandeau doit quitter « application des réglages » sans attendre la transcription. Attendez **Chargé**, puis faites les essais FR et EN. Si vous testez aussi Whisper, téléchargez **Large-v3 Turbo Q5**. En automatique, Parakeet installé doit rester prioritaire. Choisissez ensuite Whisper explicitement et appliquez. Vérifiez **CPU** ou le repli CPU. Un chargement long est signalé après 30 s, sans annuler le calcul natif.
- Si Whisper reste indisponible, notez uniquement l’étape (téléchargement, préparation, chargement long, échec du chargement ou première phrase), puis revenez à Parakeet. Vérifiez avec une phrase factice dans un éditeur vierge qu’après Échap ou un changement de fenêtre aucune frappe tardive n’arrive. N’utilisez pas de champ contenant des données privées.

## English

This supplements the [reference trial](essai-windows.md). It does not show that AlbertBot starts without NVIDIA. Do not disable the GPU, change drivers or run as administrator.

1. Use a **disposable standard account** with no personal sessions, keys, previous settings, `ALBERTBOT_ROOT` or `ALBERTBOT_CONFIG`. Without this account, stop after file verification. Close any other AlbertBot instance before the trial. Leave the personal installation alone.
2. On the build PC, use the single `AlbertBot-Auto` folder created by `.\release.ps1 -Trial`. It is the same executable as on the PC without NVIDIA. Copy it intact to local, writable, unsynced storage for the test account, outside `target` and `Program Files`. Never run the original. Place [controle-essai.ps1](../controle-essai.ps1) **next to**, not inside, the copy. Keep the original `CONTROLE.txt` separate. The script does not launch AlbertBot.
3. From the parent folder in 64-bit PowerShell, use the example above. Replace all 64 zeros with the SHA-256 of `SHA256SUMS.txt` from the external record, not from the copy. Do not bypass script restrictions.
4. Require `OK Auto` and the same executable hash as the external record. Stop on any mismatch. This checks the copy, not publisher identity. Additional files, including those created after startup or an added cuBLAS DLL, cause rejection. Use a fresh copy for each attempt.
5. Only when authorized, follow steps 3 to 8 of the [Windows guide](essai-windows.md) with a microphone and headset. Record the first failure, including missing DLLs. Without an authorized test provider, stop before any requests. Record local previews separately from audible FR and EN answers. Use separate copies for [startup failures](premier-lancement.md).
6. For `B`, keep **Parakeet**, which runs on CPU. For `C`, with a fresh copy and profile, install and select **Whisper Large-v3 Turbo Q5**, then apply. CUDA 13 prerequisites: GPU 0 with compute capability ≥ 7.5, cuBLAS 13 in `%CUDA_PATH%\bin\x64` or `%CUDA_PATH%\bin` (runtime statically linked); otherwise CPU fallback. A GPU, a setting or a “GPU” label is a **request**, not proof. Allocated VRAM is not proof either. Without hardware evidence, record “CUDA not verified”.

### A · Local model, no online account

After verification, launch **the copy**. Under **Installation**, install Parakeet INT8 speech recognition and Kokoro speech synthesis. Wait until both show **Installed**. The first download requires authorized Internet access to Hugging Face. The kit does not include a conversation model. Use **Test** to check your headset. This preview does not count as an answer.

1. Under **Model**, choose the existing test server on the PC. Select `basalt` if it is already listed, or use **Quick add** or **Add provider**. The addresses below are examples, not detected services. Use a locally running model with no cloud relay. Do not use a subscription, personal key or online voice.
2. Check that the server base URL ends in `/v1`. AlbertBot appends the request path. Enter a known test ID or use **List models** to select it. Select **Use this provider** if needed, then select a talk key in **Shortcuts** and click **Apply**. If key capture is unavailable, apply the model first.
3. Ask the French questions above. Switch to **English** without restarting. Ask “What is seven plus five?” and listen for “twelve”. Ask “Count slowly from one to thirty”, press Esc to interrupt, then ask “What is two plus three?”. Listen for “five” without counting resuming. Quit and restart to check that English persists. Switch back to French and listen again.
4. If there is no local server, stop at the voice preview. If a tool or permission request appears during arithmetic, decline and record the issue. Do not silently substitute a remote service.

| Serveur local / Local server | URL de base proposée / Suggested base URL |
|---|---|
| basalt | `http://127.0.0.1:8080/v1` |
| Ollama | `http://127.0.0.1:11434/v1` |
| Autre serveur compatible OpenAI / Other OpenAI-compatible server | `http://127.0.0.1:<port>/v1` |

**Retour minimal / Minimal report** · `A : copie / copy = … ; démarrage / startup = … ; aperçu / preview = … ; FR = … ; EN = … ; Échap / Esc = … ; relance / restart = … ; première erreur / first error = …`.

### A4 · Checks on a new copy

**Do not reuse any earlier kit.** Verify the copy against its reference before first launch. Do not copy settings or logs. Repeat in French and English. The first check needs no installed model or ChatGPT login. For the other checks use only the local test model from A. If a tool is unavailable, record “not tested”.

1. **Model, without connecting.** Under **Quick add**, create two **ChatGPT · subscription** entries and a **basalt** entry if needed. Select the first ChatGPT entry and click **Use this provider** if shown. Do not click **Apply** or **List models**. Do not edit names or keys, or press Enter. Switch between all three entries. For each one, the URL should fill the column and the **Model** field should extend to the list button. Enter `test-a4` in the model field. Check that it stays readable when switching entries, switching languages and resizing the window. See the [layout guide](reglages-windows.md). The language is saved immediately. Restore the original language, then close settings without applying the draft. Before any voice test, check that the active provider is local.
2. **Notifications.** On this fresh copy, notifications, missions and beeps should be on. Calendar checks and night beeps should also be on. In **Subagents → Provider**, select **Same as main agent** and check that it is local. Apply. Ask “Start a background mission to suggest three flower names, without files or other tools.” If it starts, compare **Subagents** with the count beside “ready”. The active count should clear when the mission ends, without pressing a key. An unread alert may remain. There should be no spontaneous speech. Turn off notifications and apply. Repeat with fruit: the count should still clear, with no new alert. Restart and confirm that notifications stay off.
3. **Computer use, optional.** Only on the disposable desktop, with a local model that supports images and tools. Close apps containing data. Check that **Behavior → Computer use** is on, then turn it off and apply. Open a blank Notepad document. Do not save it. Ask “Focus Notepad and type TEST A4 using computer use. Do not use any other tool.” Expect no effect. Turn the single switch on and apply. Repeat: focus, observation and typing should need no voice approval. To check Esc, ask for dummy text after a five-second wait. Interrupt during the wait. Turn off and apply. Repeat the request: expect no effect. Do not approve PowerShell or a substitute tool. Report any issue without sharing images, private titles or logs.

**Minimal report:** `A4: URL and model on both ChatGPT entries and basalt FR/EN = … ; scaling = … ; count with/without alerts = … ; computer use off/on/off = … ; Esc = … ; first issue = …`.

### Additional voice checks

- Leave the original folder and its data alone. Use the latest `AlbertBot-Auto` folder and its own external record. Repeat the checks above without copying settings or logs.
- Start with Parakeet INT8. Check **Installation**, **Model** and **Shortcuts** against the [layout guide](reglages-windows.md). With a valid URL and a known test ID, **Language model** should show **Configured · try it** without requiring a list. A failed list request should remain visible.
- Click **Apply**. The overlay should leave “applying settings” without waiting for speech recognition. Wait for **Loaded**, then try French and English. To check Whisper too, download **Large-v3 Turbo Q5**. Automatic mode should still prefer an installed Parakeet. Then select Whisper explicitly and apply. Check for **CPU** or the CPU fallback. A slow load is flagged after 30 seconds; this does not cancel native work.
- If Whisper still fails, report just the stage (download, preparation, slow load, load failure or first utterance). Switch back to Parakeet. Dictate a dummy sentence into a blank editor. Check that no late text appears after Esc or switching windows. Avoid fields with personal data.

## Résultats à séparer / Separate records

| Fiche / ID | Windows | Kit | Transcription / Speech recognition | État / Status |
|---|---|---|---|---|
| A | NVIDIA | CPU | Moteur réel non attesté / Actual engine unconfirmed | Retour partiel et incidents / Partial feedback and issues |
| A2 | NVIDIA | CPU | Moteur réel non attesté / Actual engine unconfirmed | URL étroite, compteur périmé, accords PC répétés / Narrow URL, stale count, repeated PC prompts |
| A3 | NVIDIA | CPU | Moteur réel non attesté / Actual engine unconfirmed | URL et modèle réduits sur ChatGPT, lisibles sur basalt / Tiny URL and model fields on ChatGPT, readable on basalt |
| A4 | NVIDIA | CPU | Moteur réel non attesté / Actual engine unconfirmed | URL invisible après basalt → ChatGPT mais visible sur ChatGPT 2, clics bloqués par le bandeau / URL invisible after basalt → ChatGPT but visible on ChatGPT 2; overlay blocked clicks |
| B | NVIDIA | Auto | Parakeet INT8 (CPU) | À faire / Pending |
| C | NVIDIA | Auto | Whisper Large-v3 Turbo Q5 (demande GPU / GPU request) | À faire / Pending, preuve matérielle requise / hardware evidence required |
| D | Windows vierge sans NVIDIA / Clean Windows without NVIDIA | Auto (repli CPU / CPU fallback) | Parakeet INT8 | Poste indisponible / No test PC |

Une VM déjà autorisée sans carte NVIDIA exposée peut donner une observation supplémentaire, pas un résultat D. Vérifiez séparément le micro, la sortie et l’affichage : GPUI a besoin d’un adaptateur Direct3D compatible même en repli CPU. Aucun changement de virtualisation n’est requis pour A, B ou C.

An already authorized VM without an exposed NVIDIA adapter can provide an additional observation, not a D result. Check microphone, output and display separately. GPUI requires a compatible Direct3D adapter even with CPU fallback. A, B and C require no virtualization changes.

Après une réponse réussie, utilisez les guides [mesures](mesures-windows.md) et [réglages](reglages-windows.md) par configuration. Ne comparez pas C et A comme si seul le GPU avait changé : le moteur diffère. Pour garder le moteur constant, ajoutez une série CPU avec le même Whisper. Ne transmettez ni capture brute, ni chemin, clé, voix ou journal.

After a successful answer, use the [measurements](mesures-windows.md) and [settings](reglages-windows.md) guides for each configuration. C versus A also changes the engine. To control for this, add a CPU series using the same Whisper model. Do not share raw screenshots, paths, keys, audio or logs.

## Tests des scripts hors ligne / Offline script tests

Depuis la racine du dépôt, sur un poste de développement Windows avec `%TEMP%` local hors synchronisation, liens et `target` (jonctions NTFS requises) :

From the repository root on a Windows development PC, use a local `%TEMP%` outside synced folders, links and `target` (NTFS junctions required):

```powershell
powershell.exe -NonInteractive -NoProfile -File ./tests/scripts.ps1
pwsh.exe -NonInteractive -NoProfile -File ./tests/scripts.ps1
```

Le [banc](../tests/scripts.ps1) crée puis supprime ses propres fichiers factices. Il vérifie le verdict de copie `AlbertBot-Auto`, le nombre de fichiers, les empreintes, les refus et l’absence de modification du contenu. Aucun kit réel, aucune installation, aucun démarrage. Un test réussi n’est pas une fiche d’essai Windows.

The [test script](../tests/scripts.ps1) creates and removes its own dummy files. It checks `AlbertBot-Auto` copy results, file counts, hashes, rejections and unchanged contents. No real kit, installation or startup. A test pass does not count as a Windows trial.
