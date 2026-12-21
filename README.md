<p align="center">
  <img src="crates/albertbot/assets/albertbot.png" width="96" alt="AlbertBot">
</p>

<h1 align="center">AlbertBot</h1>

<p align="center">
  <b>Parlez. Il agit.</b><br>
  Un assistant vocal de bureau pour Windows, en français et en anglais.
</p>

<p align="center">
  <code>Windows x64</code> · <code>Rust</code> · <code>Transcription locale CPU ou CUDA</code>
</p>

---

## En trois gestes

1. Pour les essais privés, copiez le dossier **AlbertBot-Auto** complet, avec `espeak-ng-data`, dans un dossier accessible en écriture.
2. Lancez AlbertBot, choisissez **Français / English** puis installez la transcription et une voix. Testez la voix et configurez le modèle de langage.
3. Maintenez la touche de parole, parlez, puis relâchez-la.

[Guide de premier lancement et dépannage · First run and troubleshooting](docs/premier-lancement.md)

[Un seul PC NVIDIA · One NVIDIA PC](docs/essai-nvidia.md) : vérifier une copie neuve avant lancement. / Check a fresh copy before starting.

[Mesures privées Windows · Private Windows measurements](docs/mesures-windows.md) : le délai de mise en file et le premier signal transmis au pilote ne prouvent pas le délai audible. / Neither queue time nor delivery to the audio callback proves audible latency.

[Réglages au clavier · Keyboard settings](docs/reglages-windows.md) : **Tab** et **Maj+Tab** pour naviguer, **F6** pour changer de zone, **Entrée** ou **Espace** pour activer un bouton. / Use **Tab** and **Shift+Tab** to move, **F6** to switch panes and **Enter** or **Space** to activate a button.

## Ce qu'il sait faire

| | |
|---|---|
| **Écouter** | Parakeet sur CPU ; Whisper Medium, Large-v3, Large-v3 Q5 et Large-v3 Turbo Q5 sur CPU ou avec détection automatique de CUDA |
| **Répondre** | Trois voix locales : Piper, Kokoro, Supertonic 3 |
| **Agir** | Fichiers, PowerShell, pilotage de l'écran, serveurs MCP |
| **Déléguer** | Des missions de fond avancent en arrière-plan, avec les mêmes outils que l'agent principal sauf le contrôle du PC ; suivi dans **Sous-agent** |
| **Dicter** | Votre voix tapée au clavier, sans passer par un modèle |
| **Apprendre** | « Retiens cette méthode » propose une fiche Markdown à relire dans **Skills** |

## Votre modèle, votre choix

Toute API compatible OpenAI, locale ou distante : llama.cpp, Ollama, OpenRouter, OpenAI.
Ou votre abonnement ChatGPT, par la connexion de Codex.

**Claude · abonnement** : Claude Desktop et la [commande native Claude Code](https://code.claude.com/docs/en/setup) sont distincts. Si `claude auth status` confirme déjà votre connexion à Claude.ai, inutile de réinstaller ou de vous reconnecter. Sinon, utilisez `claude auth login` une fois la commande disponible. Dans Réglages → Modèle → **Lister les modèles**, AlbertBot demande la liste à Claude Code sans envoyer de message au modèle. Il affiche la version indiquée par le client (champ `resolvedModel` à partir de la version 2.1.197, si disponible) et conserve l’identifiant sélectionné. Un alias peut changer de version. Les demandes, l’historique fourni et les images éventuelles passent par Claude Code et consomment votre quota. AlbertBot ne lit pas les jetons et n’utilise pas de clé API de secours. La réponse est remise à la fin de chaque appel. Les actions passent par AlbertBot, pas par les outils intégrés du client Claude Code.

**Claude · subscription**: Claude Desktop and the native Claude Code command are separate. If `claude auth status` already confirms a Claude.ai sign-in, there is no need to reinstall or sign in again. Otherwise use `claude auth login` once the CLI is available. Under Settings → Model, list models to query Claude Code without sending a user message. The picker shows versions reported by the CLI (`resolvedModel` on 2.1.197 or later when available) and preserves the selected ID. Aliases may change versions. Requests, supplied history and any attached images go through Claude Code and count against your quota. No token access or fallback API key. Replies arrive at the end of each call; AlbertBot handles tool execution.

### Décision / Decision · OpenRouter

**Aucun appel par défaut.** Dans Réglages → Modèle, ajoutez OpenRouter (`https://openrouter.ai/api/v1`) et enregistrez une clé ou utilisez `OPENROUTER_API_KEY`. Dans **Décision**, choisissez ce compte, réglez les options indépendamment puis cliquez sur **Appliquer**. Le modèle principal reste indépendant. Dans les deux catalogues, recherchez un nom ou un identifiant. Un clic sur une ligne sélectionne son identifiant et referme la liste. **Modèles et tarifs** interroge le catalogue public sans clé : modèles de décision acceptant texte et image, USD par million de tokens et éventuels frais unitaires. **Par défaut** restaure `perplexity/pplx-decider-v1.3:free`.

- **Filtrer les demandes vocales** : après les commandes locales, l’[API Decisions](https://openrouter.ai/docs/guides/features/decisions) reçoit la phrase finale en mains libres. La touche de parole évite ce filtre. Les relances peuvent inclure deux échanges récents de la conversation en cours, y compris celui commencé par la touche (240 caractères par demande et les 480 derniers caractères de la réponse filtrée effectivement jouée).
- **Décider de relancer l’écoute** (désactivé par défaut) : si une relance mains libres est possible, Albert envoie seulement la fin filtrée de sa réponse (480 caractères maximum), même après un appui manuel. Ce contrôle peut se faire pendant la synthèse. Un sujet clos ramène Albert en veille. Une question ou un choix à préciser permet de répondre après la fin de la voix. Les réponses locales, les actions silencieuses et les questions de mission gardent leur fonctionnement habituel.

Sept options supplémentaires sont désactivées par défaut :

- **Attendre la fin d’une phrase** : en mains libres, une fois la phrase transcrite après une pause, une demande clairement inachevée ouvre une attente de trois secondes pour commencer la suite. Les deux parties sont réunies une seule fois. Sans suite, rien n’est exécuté. La touche de parole évite ce contrôle.
- **Détecter un nouveau sujet** : la demande et jusqu’à deux échanges oraux récents servent à décider si le modèle principal a besoin des tours précédents. Un sujet indépendant les omet pour ce tour sans les effacer. Si le sujet revient, la mémoire et les outils d’historique habituels restent disponibles.
- **Adapter la longueur** : la demande oriente le modèle principal vers un résultat bref ou une explication développée.
- **Choisir les outils utiles** : la demande et les noms des outils permettent de masquer les familles manifestement inutiles, y compris par serveur MCP. `request_tools` peut réexaminer les familles masquées ou rétablir toute la liste du tour. Aucun outil n’est exécuté par cette récupération.
- **Valider une note de projet** : seuls les champs de la note proposée sont soumis avant création ou correction. Le modèle ne choisit pas les souvenirs. Sans validation nette, y compris en cas de panne, Albert n’écrit rien et le signale. Lecture et oubli restent locaux.
- **Proposer d’enregistrer une méthode** : après une action vérifiée, Albert peut envoyer des extraits filtrés de la demande et du résultat pour suggérer « Retiens cette méthode ». L’aperçu et l’accord explicite restent nécessaires.
- **Vérifier une fenêtre par image** : la demande et une capture déjà autorisée peuvent partir vers OpenRouter, destinataire distinct du fournisseur principal. Tout ce qui est visible peut être transmis. Si une simple ouverture paraît réussie, un court constat remplace l’image pour le modèle principal. Pas de nouvelle capture automatique, pas d’action sur une image écartée, pas de preuve d’effet fondée sur ce jugement seul.

Les options de sujet, longueur et outils s’appliquent aussi aux demandes manuelles. Les questions compatibles partagent une requête ; les contrôles à d’autres moments sont distincts et peuvent être facturés. Une réponse manquante ou douteuse conserve le comportement habituel, sauf pour la validation des notes. Aucune décision ne donne de droit. Aucun son, aperçu, échantillon de veille, dictée, confirmation, archive ou lecture de notification n’est envoyé au modèle de décision.

**Pré-roll de la touche de parole : 0 s par défaut**, sans modifier une durée déjà enregistrée.

**No calls by default.** In Settings → Model, add OpenRouter and save a key or set `OPENROUTER_API_KEY`. Under **Decision**, choose that account, set the switches independently, then click **Apply**. The main model stays independent. Search either catalog by name or ID. Clicking a row selects its ID and closes the list. **Models and pricing** fetches the public catalog without a key: decision models with text and image input, USD per million tokens and any unit fees. **Default** restores `perplexity/pplx-decider-v1.3:free`.

- **Filter voice requests** sends the final hands-free transcript after local commands. Push-to-talk bypasses this filter. Automatic follow-ups may include two recent exchanges in this conversation, including one started with push-to-talk (240 characters per request and up to 480 characters from the end of each filtered, delivered reply).
- **Decide whether to listen again** (off by default) sends only the filtered end of Albert’s reply (up to 480 characters) when a hands-free follow-up is possible, even after push-to-talk. This can run during synthesis. A closed topic returns to standby. A question or choice lets you answer after speech ends. Local replies, silent actions and mission questions retain their usual behavior.

Seven additional options are off by default:

- **Wait for unfinished sentences**: in hands-free mode, after a pause and final transcription, a clearly unfinished request gets three seconds to start a continuation. The two parts are joined once. No continuation means no execution. Push-to-talk bypasses this check.
- **Detect a new topic**: the request and up to two recent spoken exchanges help decide whether the main model needs earlier turns. A standalone topic skips them for this turn without deleting them. Normal memory and history tools remain available for returning to an older topic.
- **Adapt reply length**: the request guides the main model toward a short answer or a fuller explanation.
- **Select useful tools**: the request and tool names help hide clearly irrelevant families, including tools grouped by MCP server. `request_tools` can reconsider hidden families or restore the full list for this turn. It executes no action.
- **Confirm a project note**: only the proposed fields are submitted before creation or correction. The model never chooses what to remember. Without clear approval, even on failure, Albert saves nothing and tells you. Recall and deletion stay local.
- **Suggest saving a method**: after a verified action, Albert can send filtered excerpts of the request and result to suggest “Remember this method”. Preview and explicit approval are still required.
- **Check a window by image**: OpenRouter, a separate destination from the main provider, can receive the request and an already approved screenshot. Anything visible may be shared. When a simple window launch looks successful, a short observation replaces the image for the main model. No extra automatic capture, no acting on a hidden frame and no proof of an effect from this judgment alone.

Topic, length and tool selection also apply to push-to-talk requests. Compatible questions share a request. Checks at other stages are separate and may incur charges. Missing or uncertain answers keep the usual behavior, except for note validation. Decisions never grant permission. No audio, previews, standby samples, dictation, confirmations, archives or notification readings go to the decision model.

**Push-to-talk pre-roll defaults to 0 s** without changing a saved duration.

## Les touches

| | |
|---|---|
| Touche agent, maintenue | Parler à l'assistant |
| Appui bref au repos | Écouter les notifications non lues |
| Touche dictée, maintenue | Dicter du texte |
| Nouvel appui | Couper et reprendre la parole |
| `Échap` | Interrompre l’action en cours sans couper la veille « Albert » |
| « Merci », « OK », « Stop » seuls | Terminer l'échange vocal, sans requête au modèle |

Touches et combinaisons se règlent depuis l'icône de la zone de notification, comme tout le reste.

Un appui long sans parole, ou une transcription vide, ramène au repos sans erreur. Si **Mains libres** est actif, « Albert » reste disponible. Une vraie panne (micro, transcription) reste signalée. Le silence est normal ; un flux micro bloqué ou en erreur est une interruption : la prise est annulée, rien n’est envoyé en partie et un accord en attente est refusé. AlbertBot reconnecte seul l’entrée par défaut de Windows, en espaçant les essais en cas d’échec, sans modifier vos réglages. Réessayez quand le son revient. Si le pilote reste bloqué ou si la sortie est indisponible, vérifiez le périphérique dans Windows et relancez AlbertBot au besoin. En veille, une coupure courte ne fait pas clignoter le bandeau. La détection mains libres attend que le témoin soit visible. / A silent long press or an empty transcript returns to idle with no error. With hands-free on, “Albert” stays available. Real failures (microphone, transcription) are still reported. Silence is normal; a stalled or failing microphone stream is an interruption: the capture is cancelled, nothing partial is sent and a pending approval is refused. AlbertBot reconnects the Windows default input on its own, spacing out retries after failures, without changing your settings. Try again once audio is back. If the driver stays stuck or the output is unavailable, check the device in Windows and restart AlbertBot if needed. In standby, a short dropout does not make the overlay flicker. Hands-free detection waits for the microphone indicator to be visible.

## Regarde ça / Look at this · 0.5

Avec **Contrôle du PC** activé, sélectionnez du texte dans une autre application. Maintenez la touche de parole et dites « **Regarde ça : reformule ce passage** ». La sélection doit être accessible à Windows et ne pas dépasser 4 000 caractères. AlbertBot ne lit pas le presse-papiers. Sans sélection lisible, il n’envoie pas d’image à sa place. Pour montrer une erreur à un modèle qui accepte les images, dites explicitement « **Regarde cette fenêtre : explique l’erreur** ». Gardez la fenêtre active, dégagée et sur un seul écran.

Pendant l’appui, vérifiez sur le bandeau l’adresse du modèle et, le cas échéant, du service vocal. Si le bandeau n’a pas pu les afficher en entier ou si la fenêtre active change, AlbertBot refuse l’envoi du contexte. La sélection ou la zone cliente de la fenêtre est envoyée au modèle. Cette analyse ne lance aucun outil et n’est pas ajoutée à l’historique local. Les services distants ont leurs propres conditions de conservation. Ne montrez pas de secrets. `Échap` arrête la demande, sans retirer les données déjà envoyées.

With **Computer use** on, select text in another app and hold the talk key. Say “**Look at this: rewrite this passage**” for one accessible selection of up to 4,000 characters, or “**Look at this window: explain the error**” for a vision model. Keep the window in focus, unobstructed and on one display. No clipboard access or automatic image fallback. While holding the key, check the model and optional voice service addresses on the overlay. If the addresses cannot be shown in full or the active window changes, AlbertBot refuses to send context. The selected text or window content goes to the model. No tools or local history for this analysis. Remote services may retain data. Hide sensitive information. Esc cannot recall data already sent.

## Ce que vous autorisez / What you approve

**Français.** Lisez l’action et sa cible dans le bandeau avant de répondre avec la touche agent. Un « oui » vaut **une fois**, pour l’opération affichée. Un déplacement indique les deux chemins. Une lecture n’autorise pas une suppression. Un « non », une réponse ambiguë, le silence ou l’expiration (45 s) arrêtent la suite de la demande. `Échap` annule le tour. Une réponse tardive ne s’applique jamais à une autre question. Les opérations déjà terminées ne sont pas annulées.

**Contrôle du PC.** Dans **Réglages → Comportement → Contrôle du PC**, activez l’interrupteur puis cliquez sur **Appliquer**. Seul l’agent principal peut alors lister, attendre ou activer des fenêtres, voir l’écran, cliquer et taper **sans accord par action**. Le modèle sélectionné reçoit les titres et les captures, même si vous n’enregistrez pas l’historique. Fermez les contenus privés. Les dossiers autorisés ne limitent pas les actions possibles dans les applications ouvertes. `Échap` arrête la demande, sans annuler les effets déjà produits. Désactivez puis appliquez pour retirer l’accès aux outils du bureau. La dictée et les autres permissions restent distinctes. Le choix est conservé après relance. Sur un profil vierge, il est activé, limité aux demandes qui l’exigent ; désactivez-le puis appliquez si vous n’en avez pas besoin. Après une ancienne version avec confirmations, il reste désactivé : l’ancienne clé `computer_use` ne donne pas le nouveau droit `computer_use_enabled`.

**Après une interruption.** Si une action locale a réussi avant la coupure de la réponse, vérifiez son résultat avant de la redemander. Pendant la reprise, AlbertBot bloque les appels locaux identiques déjà réussis (fichiers, rappels, missions de l’agent principal). Il compare en mémoire des empreintes du nom de l’outil et des arguments, indépendamment de l’ordre des champs JSON. Ces empreintes ne donnent aucun droit. Elles survivent à un changement de conservation et disparaissent à la prochaine réponse complète sans refus, à l’effacement de l’historique ou à la fermeture. Des arguments différents, une autre façon de désigner le même fichier ou une opération externe peuvent produire un doublon. Vérifiez aussi l’état du service concerné.

**Réglages → Outils → Accès aux dossiers** : **Tous les dossiers** (par défaut) permet aux outils de fichiers de lire, modifier et supprimer partout où Windows vous y autorise, sauf les fichiers internes protégés. La liste est grisée mais conservée. **Dossiers autorisés uniquement** limite ces outils à la liste et aux dossiers intégrés `travail` et `skills`, même sans confirmation. Le premier dossier de la liste reste le dossier de travail. Une ancienne option `ask_outside = true` passe en mode restreint.

**Sans confirmation** est actif sur les profils neufs. Les autres profils conservent leurs choix. Pour valider chaque commande, désactivez cette option, activez **Confirmer chaque commande PowerShell**, puis cliquez sur **Appliquer**. La liste de dossiers n’est pas un bac à sable : PowerShell, Python et les outils MCP activés peuvent agir hors de la liste, avec vos droits Windows ou ceux du service. Une liste d’outils vide autorise tous les outils du serveur MCP.

Les **missions de fond** ont les mêmes outils et autorisations qu’Albert, sauf Computer Use. Elles peuvent consulter le journal si l’historique est activé. Modifier les droits interrompt les missions en cours ; reprenez-les dans Sous-agent. Quand la mission demande uniquement une réponse, Albert la donne directement, y compris après une reprise. Un sous-agent peut consulter le modèle principal en arrière-plan (deux conseils au maximum par exécution, sans outil ni autorisation supplémentaire). Une simple déclaration de réussite ne valide pas une action externe.

**English.** Read the action and target in the overlay before answering with the talk key. A “yes” applies **once**, to the displayed operation. A move shows both paths. Reading a file never approves deleting it. “No”, an unclear answer, silence or expiry (45 s) stops the rest of the request. `Esc` cancels the turn. A late answer cannot approve another question. Completed actions are not undone.

**Computer use.** Go to **Settings → Behavior → Computer use**, turn it on and click **Apply**. Only the main agent can then list, wait for or focus windows, see the screen, click and type **without per-action approval**. The selected model receives titles and screenshots even if history is off. Close private content. Allowed folders do not limit what can happen inside open applications. `Esc` stops the request but does not undo completed actions. Turn it off and apply to revoke desktop tool access. Dictation and other permissions remain separate. The choice persists after restart. On a blank profile it starts on, limited to requests that need it; turn it off and apply if you do not need it. After upgrades from per-action approval it stays off: the old `computer_use` key does not grant `computer_use_enabled`.

**After an interruption.** If a local action succeeded before the reply was interrupted, check its result before requesting it again. During recovery, AlbertBot blocks identical local calls already completed by the main agent (files, reminders and missions). It compares in-memory fingerprints of tool names and arguments regardless of JSON field order. These grant no permissions. They survive retention changes and are removed after the next complete reply without a refusal, when clearing history or when closing the app. Different arguments, an alternative file path or a call to an external service can still lead to duplicates. Check the service’s actual state too.

**Settings → Tools → Folder access**: **All folders** (default) lets file tools read, change and delete files wherever Windows allows, except protected internal files. The list is disabled but preserved. **Allowed folders only** confines file tools to the list and the built-in `travail` and `skills` folders, even with confirmations off. The first listed folder remains the working folder. A previous `ask_outside = true` selects restricted mode.

**No confirmations** is on for new profiles. Existing profiles keep their choice. To approve each command, turn it off, enable **Confirm each PowerShell command** and click **Apply**. The folder list is not a sandbox: PowerShell, Python and enabled MCP tools can operate outside it with your Windows or service permissions. An empty MCP tool list enables all tools on that server.

**Background missions** share Albert’s tools and permissions except Computer Use. They can consult the journal when history is enabled. Changing permissions interrupts active missions; resume them in Subagent. When the task calls only for a reply, Albert gives it directly, even on resume. A subagent can consult the main model in the background (up to two consultations per run, without tools or additional permissions). A success claim alone does not establish an external action.

## Questions de mission / Mission questions

**FR.** Une mission qui attend votre décision libère sa place et ne produit pas de notification d’échec. Le HUD indique le nombre de questions (**Q** en mode compact). Consultez-les dans **Sous-agent**, ou dites ou écrivez **« Questions »**, puis **« Question suivante »** si nécessaire. Après la lecture complète, répondez par exemple **« Réponse, la deuxième option »**. Une autre demande ou Échap ne répond pas à votre place : relisez la question. Une réponse ne remplace jamais une autorisation. **Arrêter** annule la mission et sa question. Avec historique, les questions en attente sont restaurées au redémarrage, même au-delà des 30 missions récentes ; sans historique elles restent limitées à la session.

**EN.** A mission waiting for your decision frees its slot without sending a failure notification. The HUD shows the number of questions (**Q** in compact mode). See **Subagent**, or say or type **“Questions”**, then **“Next question”** if needed. After playback finishes, say **“Answer, the second option”**. Other requests and Escape do not answer for you: read the question again. An answer never grants permission. **Stop** cancels the mission and its question. With history on, pending questions survive restart even beyond the last 30 missions. Otherwise they last only for this session.

## Processus de fond et Sous-agent / Background processes and Subagent

**FR.** Dans **Réglages → Sous-agent**, les réglages des missions précèdent les listes. Les missions sont classées de la plus récente à la plus ancienne, 10 par page. Le changement de page n’arrête et ne supprime rien. Avec historique, les 30 dernières missions sont rechargées au démarrage.

Demandez « Lance le serveur de la page web », puis, même après un autre sujet, « Quels serveurs tournent ? » ou « Arrête le serveur de la page web ». Albert privilégie PowerShell plutôt que Windows + R. `shell` reste réservé aux commandes courtes. Pour les lancements suivis, `process_start` crée un groupe Windows indépendant, sans délai maximal. Le contrôle du PC n’est pas requis. `process_list` actualise le journal. En cas d’ambiguïté, précisez l’identifiant affiché, par exemple « Arrête P 2 ». `process_stop` **force l’arrêt de tout le groupe**, y compris ses programmes enfants : enregistrez votre travail. Le réglage **Confirmer chaque commande PowerShell** s’applique séparément au lancement et à l’arrêt, y compris pour les missions. Un refus est terminal.

Le suivi local vérifie les groupes toutes les 15 secondes pendant qu’AlbertBot tourne, sans envoyer ces contrôles au modèle. **Actif** ne signifie pas que la page répond : sa disponibilité doit être vérifiée séparément. Quitter AlbertBot ou interrompre la réponse n’arrête pas un groupe déjà lancé. À la réouverture, si Windows ne permet plus d’identifier le groupe, Albert indique **suivi perdu** et ne tente pas d’arrêt par nom ou numéro de processus. Les programmes lancés hors de cet outil, ou qui se détachent du groupe, ne sont pas suivis.

`logs/processes.json` garde jusqu’à 32 lancements (identifiant, libellé, type, horaires, état et clé de groupe, sans commande ni sortie). Le suivi des groupes actifs est conservé même sans historique. Dans ce mode, les nouveaux lancements disparaissent du journal une fois terminés. **Effacer l’historique** retire les lignes terminées, sans couper les groupes actifs. À 32 groupes actifs, aucun nouveau lancement suivi n’est accepté. Seuls trois terminés apparaissent par défaut ; vous pouvez déplier les autres.

**EN.** **Settings → Subagent** shows mission settings first, then missions newest first, 10 per page. Changing pages never stops or deletes a mission. With history on, the last 30 missions reload at startup.

Ask “Start the web page server”, then “Which servers are running?” or “Stop the web page server”. Albert prefers PowerShell to Win+R: `shell` for short commands and `process_start` for tracked groups without a timeout. No computer use required. `process_list` refreshes the log. If ambiguous, give the displayed id, e.g. “Stop P 2”. `process_stop` **force stops the group and its children**. Save your work first. **Confirm each PowerShell command** applies separately to starts and stops, including missions. Denial ends the operation.

Albert checks groups locally every 15 seconds while running. The check never calls the model. Running is not proof of readiness. Quitting AlbertBot or interrupting the reply does not stop existing groups. If Windows loses a group on reopening, Albert reports **tracking lost**, never falling back to a name or PID. Detached or externally launched programs are not tracked. `logs/processes.json` stores up to 32 entries with id, label, kind, timestamps, state and group key, no command or output. Active records are kept even with history off; new launches in this mode are removed on completion. Clearing history removes finished records, not active groups. At 32 active groups, new launches are refused. Expand the list to see more than the three most recent finished entries.

## Transcription et réactivité

Une seule application. Dans **Réglages → Transcription**, choisissez un moteur et cliquez sur **Appliquer**. Le mode **Automatique** privilégie Whisper si CUDA est disponible, sinon Parakeet INT8 puis Parakeet complet. Un choix explicite prime. Parakeet utilise toujours le CPU. Whisper réessaie sur CPU si l’initialisation GPU renvoie une erreur.

La dictée, les confirmations et la parole partagent un seul moteur. Attendez la mention **Chargé** avant de parler. La préparation se fait en arrière-plan ; un chargement natif déjà en cours peut encore retarder le suivant. **Installé** signifie que les fichiers sont présents, pas que la transcription a réussi.

**Texte en direct.** Pendant que vous parlez à l’agent (touche ou mains libres), le bandeau affiche les derniers mots reconnus. Ce texte est provisoire : il peut changer. Il est calculé localement, plus ou moins souvent selon la rapidité du moteur. Seule la transcription finale complète est envoyée au modèle. Pas d’aperçu en veille, en dictée ni pendant une confirmation, ni lorsqu’une destination de capture est affichée. Les aperçus ne sont pas conservés dans l’historique.

**English.** There is only one application. In **Settings → Transcription**, select an engine and click **Apply**. Automatic mode prefers Whisper with compatible CUDA, otherwise Parakeet INT8 then full Parakeet. An explicit choice takes priority. Parakeet uses the CPU. Whisper retries on CPU if GPU initialization returns an error. Wait for **Loaded** before speaking. **Installed** indicates files only. Neither label proves successful transcription or GPU use.

**Live text.** While you speak to the agent (key or hands-free), the overlay shows the last recognized words. This text is provisional and may change. It is computed locally, as often as the engine allows. Only the full final transcript reaches the model. No preview in standby, dictation or confirmations, or when a capture destination is displayed. Previews are not kept in history.

Les bruits très brefs et les génériques isolés de sous-titres sont filtrés sans second décodage Whisper. Une mention intégrée à une phrase reste dictée.

Dans **Réglages → Voix**, **Tester** fait lire la même phrase à chaque voix locale sans changer la sélection ni enregistrer les réglages. **Arrêter**, la touche Échap ou le choix d’un autre essai interrompt la lecture.

Ajustez la vitesse de 0,80× à 1,25× par pas de 0,05×. Chaque moteur conserve son réglage : 1,05× pour Supertonic par défaut, 1,00× pour les autres. Si le service HTTP refuse une vitesse personnalisée (400 ou 422), Albert réessaie une fois sans `speed`. Après réussite, il garde la vitesse standard pour cette connexion, sans changer le réglage enregistré. / If the HTTP service rejects a custom rate (400 or 422), Albert retries once without `speed`. On success, it uses the standard rate for this client without changing the saved preference. **Phrasé naturel** synthétise les phrases ensemble plutôt que de les couper aux premières virgules. Il est activé sur un profil vierge. Le début de la réponse peut alors arriver un peu plus tard ; désactivez-le pour un départ plus rapide. / **Natural phrasing** is on for blank profiles; the answer may start slightly later.

**Annoncer l’activité des outils / Announce tool activity.** Dans **Réglages → Voix**, cette option indépendante est désactivée par défaut. Sans commentaire public du modèle, Albert décrit l’outil utilisé dans le HUD et à voix haute si la voix est libre. Les descriptions ne contiennent ni arguments ni noms de fichiers. Aucun appel supplémentaire au modèle.

In **Settings → Voice**, this independent option is off by default. When the model gives no public update, Albert describes tool activity on the HUD and aloud if the voice is free. No arguments, filenames or extra model calls.

**Lire les points d’avancement / Speak progress updates.** Dans **Réglages → Voix**, ce choix facultatif est indépendant de **Annoncer la réflexion**. Albert peut lire une phrase publique du modèle principal pendant un travail long, si le modèle en fournit une. Les commentaires publics explicites sont lus une fois complets. Si le fournisseur mélange texte et outils, Albert retient au plus 72 caractères avant de commencer une réponse longue. Il ne demande pas le raisonnement interne. Les phrases trop longues (plus de 72 caractères), sensibles ou répétées sont ignorées. Une annonce n’est ni une confirmation ni le résultat. Une voix en ligne reçoit le texte lu.

In **Settings → Voice**, this option is off by default and independent of **Announce thinking**. Albert can speak short public progress messages from the main model, when available. With providers that mix text and tool calls, Albert buffers up to 72 characters before streaming a long answer. Hidden reasoning is not requested. Updates are limited to 72 characters, are not confirmations or final answers, and go to the selected voice service if online.

**OpenRouter · HeyGen Voice Turbo.** Dans **Réglages → Voix → Service en ligne**, sélectionnez **OpenRouter**, enregistrez une clé OpenRouter dédiée à la voix ou définissez `OPENROUTER_API_KEY`, puis appliquez. Le [modèle gratuit](https://openrouter.ai/heygen/heygen-voice-1-turbo:free) utilise `nadine` par défaut, la détection automatique de la langue et du PCM mono à 44 100 Hz, sans vitesse personnalisée. Le texte à lire est envoyé au service.

**OpenRouter · HeyGen Voice Turbo.** In **Settings → Voice → Online service**, choose **OpenRouter**, save a separate OpenRouter voice key or set `OPENROUTER_API_KEY`, then apply. The free preset uses `nadine`, automatic language detection and 44,100 Hz mono PCM at standard speed. Text to speak is sent to the service.

**Voix IA facultative / Optional AI voice — OpenAI Realtime Mini.** Dans **Réglages → Voix → Service en ligne**, sélectionnez **OpenAI Realtime Mini**, puis **Appliquer**. Le préréglage propose **Cedar** (`cedar`), PCM mono 24 kHz. Il utilise la clé de voix enregistrée dans Windows ou la variable de repli (`OPENAI_API_KEY` par défaut), jamais une clé dans le profil. Chaque passage à lire, y compris les notes ou notifications prononcées, est envoyé à OpenAI par WebSocket sécurisé à la demande. Pas de connexion au repos, de son du micro ni d’historique de conversation. La consigne demande une lecture en français mot pour mot sans répondre ; comme il s’agit d’un modèle génératif, la fidélité n’est pas garantie. La lecture commence au premier bloc audio. Une interruption coupe la file et ferme la connexion ; aucun nouvel essai automatique. Service payant selon votre compte.

**Settings → Voice → Online service → OpenAI Realtime Mini → Apply.** The preset uses the AI-generated Cedar voice and the saved Windows voice key or the fallback environment variable. Each spoken passage, including notes and notifications, is sent over a separate on-demand WebSocket. No idle connection, microphone audio or conversation history. The model is instructed to read verbatim in French, not answer; exact reproduction is not guaranteed. Playback starts as audio arrives. The connection closes on completion or interruption. Charges may apply.

[OpenAI recommends](https://developers.openai.com/api/docs/guides/text-to-speech/) `gpt-realtime-2.1-mini` over the [Realtime WebSocket](https://developers.openai.com/api/docs/guides/realtime-websocket/), not `/audio/speech`. The older `gpt-realtime-mini` ID can be entered manually until [retirement](https://developers.openai.com/api/docs/deprecations/).

Dans **Modèle**, `none` demande au fournisseur de désactiver le raisonnement s’il le permet ; « Non envoyé » conserve le choix du fournisseur.

## Notifications à la demande

Les notifications locales, les missions et le bip de jour sont activés par défaut. Un choix `enabled = false` enregistré reste respecté. Modifiez les sources dans **Réglages → Notifications**, puis cliquez sur **Appliquer**. Sur un profil vierge, **Agenda** et **Bip aussi la nuit** sont aussi activés ; l’agenda n’est lu que si un serveur MCP activé et autorisé propose `agenda_lire`. Après une mise à niveau, activez **Agenda** séparément : l’ancienne case était précochée et ne donne pas le nouveau droit `agenda_opt_in`. Le nombre de missions en cours figure près de « prêt » et disparaît à la dernière fin de mission, même si les notifications sont coupées. Les missions ne déclenchent plus de réponse spontanée ; une opération de fond exigeant un accord reste bloquée sans rien autoriser. Les fins de mission sont regroupées sur cinq secondes. Le compteur de l’overlay indique les éléments non lus, même si Windows n’affiche pas la notification. Le bip est joué sur la sortie audio d’AlbertBot, indépendamment de la bulle Windows. Utilisez **Tester le bip**, et **Bip aussi la nuit** pour le garder de 22 h à 8 h. Les bips automatiques respectent le mode Ne pas déranger ; pendant une conversation, ils attendent au maximum 20 secondes. Verrouillage et suspension (une heure) masquent les alertes.

Appuyez brièvement sur la touche agent (moins de 250 ms), ou dites « Lis mes notifications ». Albert lit jusqu’à trois éléments à la fois, d’abord les rendez-vous et rappels, puis les blocages et échecs. Le reste attend la prochaine lecture. Une interruption de cette lecture conserve le lot. Quand l’agent consulte une notification, elle est aussitôt marquée comme vue, même s’il ne la lit pas à voix haute. Les autres restent en attente. Sans alerte, un appui bref au repos ne lance ni transcription ni réponse.

Chaque bilan doit nommer l’objectif et expliquer ce qui a fonctionné, les conséquences pratiques et, si nécessaire, le blocage et la suite. Les **Réglages** et la lecture vocale utilisent le même texte filtré, sans seconde reformulation. La bulle Windows ne donne que le nombre de notifications. Un blocage n’efface pas les résultats partiels. Les rapports détaillés ne sont écrits dans `logs/subagents` que si l’historique est activé. La file persistante conserve alors les références de mission, pas leurs bilans.

Après l’écoute, demandez « Que dit la deuxième ? », « Qu’est-ce qui a déjà été fait ? » ou « Vas-y, termine toi-même ». Pendant quinze minutes, Albert peut retrouver l’exécution entendue, même si la mission a été relancée. S’il y a plusieurs cibles possibles, précisez laquelle. Une notification ne lance aucune action et ne remplace jamais une autorisation.

Une lecture complète (appui bref ou « Lis mes notifications ») s’ajoute au fil de l’agent principal comme une réponse d’Albert, dans l’ordre entendu. Elle n’appelle pas le modèle. Au prochain tour ordinaire, le modèle reçoit ces éléments (contexte filtré), avec les règles habituelles de conservation de l’historique. « Et celle d’après ? » ou « Ça veut dire quoi ? » suffit donc, sans citer la notification. Les cibles des veilles restent protégées. Une lecture interrompue ou non jouée, ou « Tout marquer comme lu », n’ajoute rien au fil. Il n’y a pas de relance automatique du modèle après une notification.

« Rappelle-moi dans deux minutes » lance un minuteur AlbertBot sans événement d’agenda ni requête au modèle. Les rappels locaux sont enregistrés avec leur échéance et leur libellé et restent disponibles 24 h après échéance. Ils sont indépendants des sources Missions et Agenda, mais nécessitent les notifications activées. Désactiver les notifications conserve les rappels futurs mais empêche leur annonce. AlbertBot doit tourner pour les diffuser. Pour inscrire un rendez-vous, demandez explicitement un événement dans l’agenda.

L’agenda nécessite le serveur MCP proposant `agenda_lire`. Tant qu’AlbertBot tourne, il consulte les prochaines 24 h toutes les cinq minutes, puis vérifie les rendez-vous dix minutes avant leur début. Après une création ou modification via le serveur d’agenda, AlbertBot relit aussitôt la liste. Un rendez-vous ajouté tardivement est signalé à sa découverte, sans rappel après son début. Aucun titre n’est annoncé. Sans identifiant fourni par le serveur, deux rendez-vous simultanés sont distingués par leur rang dans le créneau. Ce suivi ne réveille pas Windows et ne lance aucune action suggérée par un événement.

**English.** Local notifications, mission alerts and daytime beeps are on by default. A saved `enabled = false` is preserved. Choose sources in **Settings → Notifications**, then click **Apply**. On a blank profile, **Calendar** and **Beep at night too** are also on; the calendar is read only through an enabled, allowed MCP server that offers `agenda_lire`. After an upgrade, calendar checks require a separate opt-in: the old preselected calendar setting does not grant `agenda_opt_in`. The active mission count beside “ready” clears when the last mission ends, even if notifications are off. Unread notifications have their own count. Tap the talk key or say “Read my notifications” to listen. Esc stops reading. There is no automatic speech. Mission reports should identify the goal, the result, its practical impact and any blocker or next step. Settings and speech use the same filtered text, including partial results, without a second model pass. Windows shows the count only. A fully read batch appears in the main agent thread as an Albert reply, in spoken order, with no model call. The model sees these items (filtered context) on your next ordinary turn, under the usual history retention rules, so “What about the next one?” or “What does that mean?” works without quoting them. Watch targets stay protected. An interrupted or unplayed readout, or “mark all as read”, adds nothing. Nothing restarts the model automatically after a notification.

## On en était où ? / Where did we leave off? · 0.6

| Action | Français | English |
|---|---|---|
| Enregistrer / Save | Retiens le projet Atlas pour Lyon, décision bleu, suite tester. | Remember project Atlas for Lyon, decision blue, next test. |
| Reprendre / Recall | On en était où ? | Where did we leave off? |
| Préciser / Specify | On en était où sur Atlas pour Lyon ? | Where were we on Atlas for Lyon? |
| Corriger / Correct | Corrige le projet Atlas pour Lyon, décision vert, suite publier. | Correct project Atlas for Lyon, decision green, next ship. |
| Oublier / Forget | Oublie le projet Atlas pour Lyon. | Forget project Atlas for Lyon. |

**FR.** Les commandes de création, de correction et d’oubli prennent effet sans confirmation. Redémarrez puis demandez « On en était où ? » : AlbertBot indique la dernière décision, la suite et la date de votre note. « Pour Lyon » est facultatif. Pour deux projets Atlas, ajoutez par exemple « pour Paris » à l’autre note. En cas d’ambiguïté, répétez la commande complète avec le contexte.

**EN.** Save, correct and forget commands take effect without confirmation. Restart and ask “Where did we leave off?” to hear the decision, next step and date of your note. “For Lyon” is optional. For another Atlas, add “for Paris”. If asked to clarify, repeat the full command with the context.

**Confidentialité / Privacy.** `logs/projects.json` : 256 notes locales maximum, non chiffrées, indépendantes de l’historique et des préférences. Effacer l’historique ne les supprime pas. Seules les commandes explicites créent des notes. Aucune note n’accorde de droit. Ne dictez pas de secrets. Si vous avez choisi une voix distante, elle reçoit le texte lu sans autre confirmation.

Up to 256 local, unencrypted notes, separate from preferences and history. Clearing history does not remove them. Only explicit commands create notes. Notes grant no permissions. Never dictate secrets. If you selected a remote voice, it receives the text read aloud without further confirmation.

## Termine et vérifie / Finish and verify · 0.7

**FR.** Mini-essai :

1. Lancez une mission, puis ouvrez **Réglages → Sous-agent**. Notez son identifiant, par exemple `s1`.
2. Cliquez sur **Arrêter**. La mission passe à « arrêté ». Les effets déjà produits restent.
3. Maintenez la touche agent et dites « **Termine et vérifie s1** », ou cliquez sur **Reprendre**. La phrase doit ouvrir la demande ; « Albert, » est accepté. Sans identifiant, AlbertBot reprend la seule mission possible. S’il y en a plusieurs, il demande laquelle.
4. Dans **Sous-agent**, suivez l’en-tête « en cours · à décider ». Dépliez la ligne pour lire le **Bilan**. « À décider » indique qui doit intervenir.

AlbertBot reprend la même mission et ne répète pas les opérations de fichiers reconnues. Il ne compare plus les anciens fichiers et dossiers à leur état passé. Une modification ultérieure ne bloque pas la mission. Les contrôles au moment de l’écriture restent actifs. Une opération interrompue sans reçu de fin reste signalée et n’est pas rejouée. Cette protection ne couvre pas les actions externes. La reprise après fermeture nécessite **Conserver l’historique** (activé par défaut) au lancement de la mission. Sans cette option, la reprise reste possible pendant la session seulement.

**EN.** Quick test:

1. Start a mission, then open **Settings → Subagent**. Note its ID, for example `s1`.
2. Click **Stop**. The mission shows “stopped”. Completed effects remain.
3. Hold the talk key and say “**Finish and verify s1**”, or click **Resume**. The phrase must start the request; “Albert,” is accepted. Without an ID, AlbertBot resumes the only eligible mission. If several are eligible, it asks which one.
4. In **Subagent**, follow the “running · to decide” header. Expand the row to read the **Outcome**. “To decide” shows who must act.

AlbertBot resumes the same mission without repeating recognized file operations. Later changes to files and folders no longer block a mission. There is no comparison against old file contents. Write-time safeguards remain active. Interrupted operations with no completion receipt are flagged and not replayed. This protection does not cover external actions. Resuming after closing AlbertBot requires **Keep history** (on by default) when the mission starts. Otherwise, you can only resume during the current session.

## Retiens cette méthode / Remember this method · 0.8

Après un échange, dites **« Retiens cette méthode »**. Le modèle configuré reçoit une version filtrée de la dernière demande et de sa réponse, sans outils ni captures. Vérifiez le nom et les étapes sur le bandeau. Dites « oui » pour enregistrer ou « non » pour annuler. Si le brouillon est trop long ou inadapté, dictez directement les étapes.

After an exchange, say **“Remember this method”**. The configured model receives a filtered version of the last request and reply, without tools or screenshots. Review the name and steps on the banner. Say “yes” to save or “no” to cancel. You can also dictate your own steps.

| Action | Français | English |
|---|---|---|
| Dicter / Dictate | Retiens cette méthode revue, étapes relire les textes et résumer les erreurs. | Remember this method review, steps read the texts and summarize errors. |
| Réutiliser / Reuse | Applique la méthode revue au projet Boréal. | Apply method review to project Boreal. |
| Modifier / Edit | Modifie la méthode revue, étapes vérifier les liens. | Edit method review, steps check the links. |
| Supprimer / Delete | Supprime la méthode revue. | Delete method review. |

**Réglages → Skills → Actualiser** affiche les fiches locales `skills/method-<nom>.md`. Nom : 20 caractères maximum ; étapes : 56. Utilisez des mots simples sans nom propre, secret, chemin ni autorisation. `{project}` est remplacé à chaque demande, sans reprendre la conversation d’origine. La création, la modification et la suppression exigent un accord. Les fiches sont indépendantes de l’historique.

**Settings → Skills → Refresh** shows the local Markdown sheets. Use a short name (20 characters) and steps (56 characters), without proper names, secrets, paths or permissions. Each use supplies a new `{project}` without the old conversation. Creating, editing and deleting require approval. Clearing history does not remove methods.

## Préviens-moi quand… / Notify me when…

| Action | Français | English |
|---|---|---|
| Arrivée / Arrival | Préviens-moi quand le fichier rapport.pdf arrive. | Notify me when the file report.pdf arrives. |
| Modification / Change | Préviens-moi quand le fichier rapport point pdf change. | Notify me when the file report dot pdf changes. |
| Pluie / Rain | Préviens-moi quand il va pleuvoir à Lyon. | Notify me when it will rain in Lyon. |
| Règle MCP / MCP rule | Préviens-moi quand la température dépasse 25 degrés. | Notify me when the temperature exceeds 25 degrees. |
| Lister / List | Liste mes surveillances. | List my watches. |
| Suspendre / Pause | Suspends la surveillance 1. | Pause watch 1. |
| Reprendre / Resume | Reprends la surveillance 1. | Resume watch 1. |
| Supprimer / Delete | Supprime la surveillance 1. | Delete watch 1. |

**FR.** Mini-essai : activez les notifications, demandez l’arrivée de `rapport.pdf`, puis relancez AlbertBot. Créez ensuite ce fichier dans le dossier de travail. Après quelques secondes, appuyez brièvement sur la touche agent : Albert annonce l’arrivée de `rapport.pdf`. Les surveillances figurent aussi dans **Réglages → Notifications**, avec **Pause**, **Reprendre** et **Supprimer**.

Limites :

- Un nom de fichier simple du dossier de travail, sans chemin. 16 surveillances maximum. Créer ou reprendre exige les notifications activées.
- AlbertBot lit seulement les métadonnées (date de création, date d’écriture, taille) toutes les 5 secondes, pas le contenu. Il doit tourner pour détecter un changement.
- Les événements intermédiaires ne sont pas garantis : plusieurs changements entre deux lectures donnent une seule alerte. Si le fichier existe déjà, seule la prochaine arrivée est signalée.
- Une pause ignore les changements survenus pendant la pause. Si le dossier de travail change, la surveillance se met en pause ; recréez-la.
- Suspendre ou supprimer agit seulement sur le suivi. Le fichier est conservé. Aucune action n’est lancée par une alerte.
- Les surveillances et leurs alertes sont enregistrées dans `logs/notifications.json`, indépendamment de l’historique. Le chemin du dossier n’y est pas écrit, seulement une empreinte.

**EN.** Quick test: turn notifications on, ask to watch for `report.pdf`, then restart AlbertBot. Create the file in the working folder. After a few seconds, tap the talk key: Albert reports that `report.pdf` arrived. **Settings → Notifications** also lists watches with **Pause**, **Resume** and **Delete**.

Limits:

- A simple file name in the working folder, no path. Up to 16 watches. Creating or resuming requires notifications on.
- AlbertBot reads only metadata (creation time, write time, size) every 5 seconds, never the content. It must be running to detect a change.
- Intermediate events are not guaranteed: several changes between two checks give one alert. If the file already exists, only the next arrival is reported.
- Changes made during a pause are ignored. If the working folder changes, the watch pauses; create a new one.
- Pause and delete affect only the watch. The file is kept. An alert never starts an action.
- Watches and their alerts are saved in `logs/notifications.json`, separate from history. The folder path is not stored, only a hash.

### Surveillances personnalisées / Custom watches

**FR.** Activez les notifications et autorisez un lecteur MCP compatible (lecture seule déclarée, sans argument obligatoire). Exemple : « Préviens-moi quand la température du salon dépasse 25 degrés ». Le modèle reçoit la demande et les descriptions des lecteurs pour proposer une règle. Vérifiez le lecteur, le champ, la condition et la fréquence avant de confirmer par touche. Sans lecteur compatible, Albert ne peut pas créer la règle. Toutes les 30 secondes à 1 heure, Albert appelle le lecteur avec `{}` et compare localement un champ JSON : changement, égalité ou seuil. La première lecture sert de référence, sans alerte. Les lectures périodiques ne sont pas envoyées au modèle. Pause, reprise et suppression dans **Réglages → Notifications**.

**EN.** Enable notifications and allow a compatible MCP reader (declared read-only, no required arguments). Try “Notify me when the living room temperature exceeds 25 degrees”. The model receives your request and reader descriptions to propose a rule. Check the reader, field, condition and interval before confirming by key. A compatible reader is required. Every 30 seconds to 1 hour, Albert calls it with `{}` and checks a JSON field locally for a change, match or threshold crossing. The first reading sets a baseline without an alert. Periodic readings are not sent to the model. Pause, resume or remove rules in **Settings → Notifications**.

### Actions groupées et performances / Grouped actions and performance

**FR.** Albert peut demander plusieurs actions indépendantes en un seul appel au modèle. Elles restent exécutées dans l’ordre, avec leurs autorisations individuelles. Un refus arrête le lot. **Réglages → Journal** affiche jusqu’à 20 échanges terminés de la session : durée côté agent (hors fin de lecture audio), premier token, appels, outils et tokens d’entrée/sortie déclarés par le fournisseur. Les valeurs partielles ou absentes sont signalées ; les sous-agents ne sont pas inclus.

**EN.** Albert can request several independent actions in one model call. They run in order with separate permissions. A refusal stops the batch. **Settings → History** shows up to 20 completed turns from this session: agent time (excluding remaining audio playback), first token, calls, tools and provider-reported input/output tokens. Partial or missing counts are marked. Subagents are excluded.

### Mises à jour / Updates

**FR.** Dans **Réglages → Mises à jour**, activez **Démarrer avec Windows** puis cliquez sur **Appliquer** pour lancer AlbertBot à l’ouverture de votre session. Désactivez-le avant de déplacer le programme. Cette option ne déclenche pas la vérification GitHub.

**EN.** In **Settings → Updates**, enable **Start with Windows** and click **Apply** to launch AlbertBot when you sign in. Disable it before moving the program. This option does not enable GitHub checks.

**FR.** Depuis la bêta 6, activez **Vérifier au démarrage** puis appliquez pour consulter GitHub au prochain lancement. L’option est désactivée par défaut. Activez aussi les notifications pour recevoir une alerte. Les notes de version et la progression du téléchargement sont affichées dans cet onglet. L’installation reste sur clic.

**EN.** From beta 6, enable **Check at startup** and apply to query GitHub on next launch. This is off by default. Also enable notifications to receive an alert. The tab shows release notes and download progress. Installation still requires a click.

**FR.** Dans **Réglages → Mises à jour**, cliquez sur **Vérifier les mises à jour**. Une version stable ignore les préversions. Dès la bêta 5, **Installer et redémarrer** télécharge le ZIP Windows officiel, vérifie son SHA-256 fourni par GitHub et prépare les fichiers avant de quitter AlbertBot. Appliquez vos réglages et terminez les missions avant de lancer l’installation. Windows PowerShell et un dossier accessible en écriture sont nécessaires. Pour une installation manuelle, quittez depuis la zone de notification, sauvegardez le profil et remplacez uniquement `albertbot.exe` et `espeak-ng-data`.

**EN.** In **Settings → Updates**, choose **Check for updates**. Stable builds ignore prereleases. Starting with beta 5, **Install and restart** downloads the official Windows ZIP, checks its SHA-256 against GitHub and prepares files before quitting AlbertBot. Apply settings and finish missions first. Requires Windows PowerShell and a writable folder. To update manually, quit from the tray, back up your profile and replace only `albertbot.exe` and `espeak-ng-data`.

### Connecteurs à la demande / On-demand connectors

**FR.** Au démarrage, AlbertBot crée `MCP` à côté de `albertbot.exe` si l’emplacement est accessible en écriture. Demandez-lui de développer un connecteur : par défaut, il utilise un sous-dossier dédié dans `MCP`. L’agent principal et ses missions respectent les autorisations ordinaires. Aucun script n’est activé par sa simple présence. Vérifiez la commande et les arguments dans **Réglages → Serveurs MCP**, testez le serveur et choisissez ses outils avant d’appliquer. Ne partagez pas ce dossier avec une distribution publique.

Les anciennes surveillances spécifiques et leurs alertes sont retirées au chargement, puis effacées à la prochaine sauvegarde. Les serveurs configurés, rappels, règles MCP personnalisées et surveillances de fichiers restent disponibles. La pluie reste une option locale de la page Notifications : la ville demandée est transmise à Open-Meteo, vérification toutes les dix minutes environ.

**EN.** At startup AlbertBot creates `MCP` next to `albertbot.exe` if the installation folder is writable. When asked to develop a connector, AlbertBot and its missions default to a dedicated subfolder there. Normal permissions still apply. Dropping a script there does not enable it. Review its command and arguments in **Settings → MCP servers**, test it and choose its tools before applying. Keep this folder out of public packages.

Old source-specific watches and their alerts are discarded on load and removed at the next save. Configured servers, reminders, custom MCP rules and file watches remain available. Optional rain checks use Open-Meteo with the requested city, about every ten minutes.

## Mains libres / Hands-free · FR & EN

**FR.** Le mains libres fonctionne en français et en anglais. Activé sur un profil neuf, désactivé sur les anciens profils sans ce réglage. **Si la case est déjà cochée, la veille s’activera aussi en anglais après la mise à jour.** Dans **Réglages → Touches → Mot de réveil**, saisissez une courte expression (1 à 3 mots, 32 caractères maximum) ou cliquez sur **Par défaut** pour revenir à « Albert », puis sur **Appliquer**. Le mot choisi reste le même dans les deux langues. Exemples avec le mot par défaut :

1. Dites **« Albert »** seul.
2. Attendez le bip habituel d’appui (si **Sons d’appui** est activé) ou, sinon, le bandeau d’écoute.
3. Dites une seule demande, par exemple « Quelle heure est-il ? ». Elle part directement après 0,5 s de silence en fin de première phrase. Un bip descendant (si **Sons d’appui** est activé) indique que la demande est capturée. Pendant la parole, la fin de la transcription provisoire s’affiche sur le bandeau ; il n’y a pas de délai de correction. Une demande peut durer jusqu’à 60 s de parole en une phrase. Au-delà, le bandeau vous avertit et rien n’est envoyé. Maintenez la touche pour une demande plus longue.
4. Après chaque réponse vocale d’Albert effectivement jouée, même une affirmation, un bip retentit (ou, sons coupés, le bandeau d’écoute s’affiche) : répondez directement, sans redire « Albert ». Une seule fenêtre, mêmes règles : 5 s pour commencer, 0,5 s de silence final, même bip de fin. Échap annule sans suspendre la veille. Un « oui » ou « non » y est permis comme réponse de conversation, jamais pour une confirmation sensible, qui reste à la touche. Pas de réponse directe après une erreur, une interruption, une notification ou une demande d’autorisation.

- Sans parole dans les 5 s après le bip, Albert retourne en veille : redites « Albert ».
- **« Annule »** dit seul comme demande ne lance rien. La **touche de parole**, du réveil jusqu’à la fin de transcription de la demande, annule simplement : pas de lecture des notifications, pas de nouvelle demande.
- **« Merci »**, **« OK »** (ou « okay ») ou **« Stop »** dit seul termine l’échange localement, sans requête au modèle ni tokens : Albert revient en veille, réactivable par « Albert ». Même chose avec la touche maintenue. Une phrase comme « Merci de vérifier mes mails » part à l’agent.
- **Action sans annonce** : pour un résultat évident et vérifié, par exemple une fenêtre qui vient de s’ouvrir, Albert peut éviter le commentaire de réussite. En mains libres, il rouvre alors l’écoute une fois (bip si activé). Une réponse vide, un échec ou une interruption ne suffisent jamais. Les demandes d’accord restent inchangées.
- **Échap** interrompt la demande, la réponse, la dictée, la confirmation ou l’écoute en cours après le réveil, sans suspendre le mode : retour à la veille « Albert » si l’option est active et le micro disponible. Au repos, Échap (même dans une autre application) ne touche pas la veille.
- **« Suspends l’écoute »** ou **« Arrête l’écoute »** suspend volontairement le mode jusqu’à **Appliquer** ou au prochain lancement. Pour un arrêt durable, décochez l’option puis appliquez. En dehors de cette fenêtre, la touche de parole et les confirmations fonctionnent comme avant. « Regarde ça » nécessite la touche et une fenêtre ciblée.
- Au repos, le moteur local transcrit les phrases détectées pour reconnaître « Albert ». Ce n’est **pas une reconnaissance du locuteur** : toute voix ou lecture audio audible peut déclencher une demande avec vos droits habituels, y compris PowerShell et les MCP activés. Utilisez ce mode dans un lieu privé. Les phrases écartées ne sont pas envoyées au modèle ni enregistrées dans l’historique ; la demande finale suit vos réglages habituels.
- Pas d’écoute mains libres pendant la réponse d’Albert (la réponse directe commence après le bip), la dictée ou une confirmation. Un bandeau masqué, une session verrouillée ou une perte du micro interrompent le traitement. Au-delà de 60 s de parole, utilisez la touche.
- **Réglages → Touches → Couper le son du PC pendant que vous parlez** (activé par défaut) est le même réglage que pour la dictée et la touche de parole maintenue (pas l’appui bref des notifications). En veille, rien n’est coupé. En mains libres, la sortie audio du PC est coupée pendant votre demande après « Albert » seul, puis pendant chaque réponse directe, même après une action sans annonce : après le bip d’ouverture, ou dès l’ouverture si les sons d’appui sont désactivés. Le son revient dès la fin de capture, avant le bip de fin ou la réponse, et aussi après le délai de 5 s ou à l’annulation (Échap, touche). Une sortie déjà muette reste muette ; aucune autre sortie n’est modifiée.

**EN.** Hands-free works in English and French. On for new profiles; off for older configurations without this setting. **If already enabled, it now works in English after upgrading.** Under **Settings → Shortcuts → Wake word**, enter a short phrase (1–3 words, up to 32 characters) or click **Default** to restore “Albert”, then **Apply**. The same phrase works in both languages. The examples below use the default. When the green microphone indicator is visible, say “Albert” alone. Wait for the usual talk beep (if press sounds are on) or the listening banner. Then say one request. It runs after 0.5 s of silence at the end of the first sentence, with no correction delay. The overlay shows your latest words as you speak. A descending beep (if press sounds are on) marks the end of capture. You can speak for up to 60 seconds. If you exceed the limit, the overlay warns you and nothing is sent. Hold the talk key for longer requests. No speech within 5 s returns to standby. After each spoken answer actually played, even a statement, wait for the beep (or the listening banner if press sounds are off) and reply directly without “Albert”. One window only, with the same 5 s start, 0.5 s final silence and end beep; silence returns to standby and “Albert” is needed again. Conversational “yes/no” is allowed there, never for a sensitive confirmation, which stays on the key. Albert can skip spoken confirmation of an obvious, verified action such as opening a window. Hands-free listening then reopens once, with the usual cue if enabled. No direct reply after an error, an interruption, a notification or a permission request. “Cancel” alone cancels. “Thank you” (new default list), “OK” (or “okay”) or “Stop” said alone ends the exchange locally, with no model request or tokens: Albert returns to standby, ready for “Albert”. The same works while holding the talk key. A sentence such as “Thank you for checking my email” goes to the agent. Esc stops the current request, answer, dictation, confirmation or post-wake listening without suspending the mode: Albert returns to “Albert” standby if enabled and the microphone is available. At rest, Esc (even in another app) leaves standby untouched. “Pause listening” or “Stop listening” suspends listening on purpose until Apply or restart. The talk key cancels from wake-up until the request transcription ends, without reading notifications or starting a new request. Speech recognition is local but **any audible voice** can trigger a request with normal agent permissions. Discarded phrases do not reach the model or history. Push-to-talk outside this window and confirmations are unchanged. Switch off and apply to disable permanently. **Settings → Shortcuts → Mute PC audio while you speak** (on by default) is the same setting as for dictation and the held talk key (not the short press for notifications). Nothing is muted in standby. In hands-free mode, PC audio output is muted during your request after “Albert” alone, then during each direct reply, even after a silent action: after the opening beep, or at once if press sounds are off. Sound returns as soon as capture ends, before the end beep or the answer, and also after the 5 s timeout or on cancel (Esc, talk key). An output that was already muted stays muted; no other output is changed.

### Volume des autres applications / Other application volume

**FR.** Pendant la voix d’Albert, les sessions actives des autres applications sur sa sortie Windows baissent de **80 %** (50 % → 10 %). Les bips seuls ne changent rien. Le volume précédent revient à la fin ou à l’interruption, sauf si vous l’avez ajusté entre-temps. Ce mécanisme est indépendant de la sourdine pendant la capture.

**EN.** While Albert speaks, active sessions from other apps on the same Windows output are reduced **by 80%** (50% → 10%). Beeps alone do not trigger this. Previous levels return when speech ends or is interrupted, unless adjusted in the meantime. This is separate from muting during microphone capture.

## Écran du HUD et instance unique / HUD display and single instance · 1.0-dev

**FR.** En veille « Albert », le bandeau se réduit à un point vert semi-transparent dans le coin choisi. Dès qu’une mission est en cours ou qu’une notification est non lue, une capsule affiche les deux compteurs, par exemple `1 mission | 3 notifications`. Quand les deux reviennent à zéro, le point réapparaît. Si le bandeau ne s’ouvre pas, AlbertBot réessaie automatiquement, d’abord rapidement puis toutes les 15 secondes. Le point et les états ordinaires s’effacent à l’approche du pointeur sans suspendre l’écoute. Une demande en cours garde une ligne courte et la transcription provisoire. Les confirmations et les destinations à lire avant envoi restent visibles. Une marge de 200 ms termine les sons et les réponses vocales, sans pause imposée entre fragments d’une même synthèse.

**EN.** During wake-word standby, the HUD shrinks to a translucent green dot in the selected corner. A running mission or unread notification expands it into a pill with separate counts, for example `1 mission | 3 notifications`. It shrinks back to a dot when both counts reach zero. If the HUD fails to appear, AlbertBot automatically retries, first rapidly and then every 15 seconds. Moving the pointer close fades ordinary states out without pausing listening. Active speech input keeps a compact prompt and live preview. Confirmation prompts and capture destinations stay visible. A 200 ms audio tail follows sounds and spoken replies without forcing gaps between chunks of the same utterance.

**FR.** Le HUD mémorise l’écran choisi par son identifiant Windows, plus par son rang dans la liste. Après une ancienne version, ouvrez **Réglages → Comportement → Écran du HUD**, choisissez l’écran et cliquez une fois sur **Appliquer** pour confirmer. **Écran principal** suit toujours l’écran principal. Si l’écran enregistré est absent, le HUD s’affiche sur le principal et le choix reste enregistré. Windows fournit l’identifiant : il peut changer avec le port ou le pilote.

Épinglez `albertbot.exe` depuis son dossier définitif. Si AlbertBot tourne déjà dans la zone de notification, un nouveau clic ouvre ou ramène les réglages de l’instance active, sans second assistant dans la même session Windows. AlbertBot ne modifie pas l’épinglage. Windows peut masquer l’icône de notification.

**EN.** The HUD stores the selected display by its Windows ID, no longer by its position in the list. After an older version, open **Settings → Behavior → HUD display**, select the display and click **Apply** once to confirm. **Main display** always follows the primary display. If the saved display is missing, the HUD uses the primary display and keeps the saved choice. Windows provides the ID: it can change with the port or driver.

Pin `albertbot.exe` from its final folder. If AlbertBot is already in the notification area, launching it again opens or restores the running instance’s settings, with no second assistant in the same Windows session. AlbertBot does not change pinning. Windows may hide the notification icon.

## Valeurs initiales / Initial values · 1.0

**FR.** Un profil vierge (premier lancement sans fichier de réglages) active : mains libres (français et anglais), contrôle du PC, conservation de l’historique et des captures, **Tous les dossiers** et **Sans confirmation** (PowerShell compris), phrasé naturel, sons d’appui, sourdine du PC pendant la parole, notifications, missions, bip, bip aussi la nuit et lecture de l’agenda. La pluie reste désactivée. Aucun serveur MCP, appareil ou dossier personnel n’est prédéfini. Une configuration existante garde ses valeurs enregistrées. Un réglage absent d’une ancienne configuration garde son ancienne valeur : mains libres, contrôle du PC, captures, phrasé naturel, agenda et bip de nuit désactivés. Sans réglage de portée, tous les dossiers sont accessibles. Les profils existants ne passent pas automatiquement en mode Sans confirmation. Ces valeurs initiales exposent davantage : toute voix audible en français peut lancer une demande, le modèle reçoit des captures d’écran, les captures sont enregistrées sans chiffrement et les outils de fichiers peuvent modifier ou supprimer hors des dossiers autorisés. Avant la première demande, désactivez ce qui ne vous convient pas, puis cliquez sur **Appliquer**. Les droits propres à chaque outil, serveur MCP et confirmation restent nécessaires.

**EN.** A blank profile (first launch without a settings file) turns on: hands-free mode (English and French), computer use, history and screenshot retention, **All folders** and **No confirmations** (including PowerShell), natural phrasing, press sounds, PC mute while speaking, notifications, missions, beeps, night beeps and calendar reading. Rain stays off. No MCP server, device or personal folder is preset. Existing configurations keep their saved values. A setting missing from an older configuration keeps its former value: hands-free, computer use, screenshots, natural phrasing, calendar and night beeps off. An absent folder scope means all folders. Existing profiles are not automatically switched to No confirmations. These initial values increase exposure: any audible French voice can trigger a request, the model receives screenshots, screenshots are stored unencrypted and file tools can change or delete files outside allowed folders. Before your first request, turn off what you do not want, then click **Apply**. Each tool, MCP server and confirmation still needs its own permission.

## Mémoire et confidentialité / Memory and privacy

**Français.** Dans **Réglages → Journal**, choisissez ce qui reste sur le PC, puis cliquez sur **Appliquer**. Par défaut, **Conserver l’historique** est activé, y compris pour une configuration sans ce réglage. **Conserver les captures** est activé sur un profil vierge, mais reste désactivé pour une configuration sans ce réglage. Une valeur `keep_history = false` déjà enregistrée est respectée. Désactiver ne supprime pas les anciens fichiers. Changer de mode réinitialise la conversation en mémoire. Sans conservation, une mission ne peut être reprise que tant qu’AlbertBot reste ouvert.

- **Diagnostics** : `logs/albertbot-latency.jsonl` est remplacé au lancement. Les `note` ont un `code` fixe. Par tranche de 10 minutes, le premier signal est écrit immédiatement, puis `count` indique les répétitions. Les rejets de transcription ne sont écrits qu’en bloc, sans heure individuelle. La fermeture normale vide les compteurs. Seuls des mesures, indicateurs et codes prédéfinis sont conservés, sans requêtes, dictées, réponses ni arguments d’outils. `logs/model-errors.json` garde les 32 derniers diagnostics du modèle.
- **Conserver l’historique** : `logs/conversation.json` enregistre les échanges et résumés ; `logs/turns/` les 50 derniers tours détaillés ; `logs/subagents/` les missions et résultats jusqu’à effacement. Les 30 missions les plus récentes sont chargées au démarrage si cette option est activée.
- **Conserver les captures** nécessite l’historique. Le dossier d’export facultatif dans **Comportement** est distinct : il n’a pas de limite automatique et doit être nettoyé manuellement.
- **Effacer l’historique** supprime après confirmation les conversations, les tours, les captures archivées, les historiques et alertes de mission. Les rappels demandés et les références d’agenda dans `logs/notifications.json`, les fichiers produits et les exports restent en place. **Effacer les diagnostics** agit séparément. Faites-le hors conversation et mission.

Le texte des rappels demandés est enregistré même sans historique. Un nouveau rappel contenant un secret détecté ou une image encodée est refusé plutôt que modifié en silence.

**Si l’effacement est incomplet**, vérifiez les droits et les fichiers verrouillés. Par précaution, le nettoyage refuse les liens, les jonctions et les autres points d’analyse Windows. Cela peut concerner certains dossiers OneDrive. La rotation des 50 tours peut aussi échouer. Préférez un dossier local non synchronisé. La suppression des copies distantes, des sauvegardes et des exports est à gérer séparément. La compatibilité avec OneDrive n’a pas été vérifiée.

Les fichiers locaux ne sont **pas chiffrés**. Le masquage des secrets évidents est partiel ; les images peuvent contenir des informations privées. Désactiver l’historique ne désactive pas les services choisis. Le modèle reçoit le contexte nécessaire. Un effacement local ne retire pas les données déjà envoyées à un fournisseur.

**English.** Choose what to keep under **Settings → History**, then **Apply**. **Keep history** is on by default, including for configurations without this setting. **Keep screenshots** is on for blank profiles but stays off for configurations without this setting. A saved `keep_history = false` is respected. Turning it off does not delete existing files. Changing modes resets the in-memory conversation. With history off, a mission can resume only while AlbertBot stays open.

- **Diagnostics**: `logs/albertbot-latency.jsonl` starts fresh on launch. Each `note` has a fixed `code`. Per 10-minute window, the first notice is logged immediately, then `count` covers repeats. Transcription rejections are only counted in aggregate without individual timestamps. A normal exit flushes pending counts. It contains measurements, flags and predefined codes, not requests, dictation, answers or tool arguments. `logs/model-errors.json` keeps the last 32 model diagnostics.
- **Keep history** stores exchanges and summaries in `logs/conversation.json`, the last 50 detailed turns in `logs/turns/` and missions in `logs/subagents/` until cleared. With this setting on, the last 30 missions load at startup.
- **Keep screenshots** also requires history. The optional export folder under **Behavior** has no automatic limit. Delete exports manually.
- **Clear history** removes conversations, turns, archived images, mission logs and mission alerts after confirmation. Requested reminders and calendar references in `logs/notifications.json`, output files and exports are kept. **Clear diagnostics** is separate. Use these controls while idle.

Requested reminder text is saved even with history off. A new reminder containing a detected secret or an embedded image is rejected rather than silently changed.

**If deletion is incomplete**, check permissions and locked files. As a precaution, cleanup skips links, junctions and other Windows reparse points. This may affect some OneDrive folders. Rotation of the last 50 turns can also fail. Prefer a local folder that is not synced. Remove remote copies, backups and exports separately. OneDrive compatibility has not been tested.

Local files are **not encrypted**. Secret masking is partial. Screenshots may contain private information. With history off, selected services still receive what they need. Local deletion does not remove data already sent to a provider.

## Compiler

Sur le poste de **construction** Windows x64 : MSVC, CMake, LLVM/libclang et CUDA Toolkit 13. Le SDK n’est pas requis pour utiliser le CPU.

```
cargo build --release --locked --features cuda
```

Pour préparer l’application depuis PowerShell :

```powershell
.\release.ps1       # release/AlbertBot-Auto/albertbot.exe
```

Pour un essai privé sur un **autre profil vierge**, ajoutez `-Trial`. Le script crée un dossier neuf `release/essais/<identifiant>/AlbertBot-Auto` depuis les seules sorties de construction. Il y ajoute `ESSAI.txt` (guide et fiche à remplir) et `SHA256SUMS.txt` (empreintes des fichiers). Gardez `CONTROLE.txt` sur le poste de construction, hors du dossier copié. Avant de lancer le programme, vérifiez la copie avec [le script de contrôle](controle-essai.ps1) placé à côté du dossier et comparez les deux empreintes à ce relevé. Ne transférez pas un dossier déjà lancé : il peut contenir des données personnelles. N’envoyez aucun de ces paquets à des tiers. Voir la [fiche Windows](docs/essai-windows.md).

For **private testing on a fresh profile**, add `-Trial`. Each build gets a new directory under `release/essais` with a bilingual `ESSAI.txt` checklist and `SHA256SUMS.txt` checksums. Leave `CONTROLE.txt` on the build PC, outside the copied folder. Before starting, use the [copy checker](controle-essai.ps1) next to the folder and compare both hashes against that record. Copy only an unused trial folder. Never share a folder containing a used profile or distribute these private builds. See the [Windows checklist](docs/essai-windows.md).

Le script vérifie les imports avec `llvm-readobj.exe` et refuse une dépendance NVIDIA obligatoire au démarrage. Gardez `espeak-ng-data` avec l’exécutable. Le script ne modifie pas `release/AlbertBot` et ne copie ni réglages, ni modèles, ni DLL tierces. DirectML et le runtime Visual C++ x64 restent nécessaires. Accélération facultative : pilote compatible CUDA 13, GPU 0 de capacité de calcul 7.5 ou plus, cuBLAS 13 et ses dépendances dans le dossier de l’application ou sous `CUDA_PATH` (`bin/x64` ou `bin`). La détection ne prouve pas une inférence GPU. Essais privés uniquement : [registre des licences](docs/distribution.md).

<p align="center"><sub>Réglages dans <code>albertbot.toml</code>, décrits dans <code>crates/albertbot/src/config.rs</code> · Journal dans <code>logs/</code></sub></p>
