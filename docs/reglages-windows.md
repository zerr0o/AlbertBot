# AlbertBot · Réglages et bandeau / Settings and overlay

**V3 · Intégration Windows à confirmer / Windows integration pending.**

## Français

### Contrôles de développement hors écran

À la racine, sur Windows x64 avec la chaîne Rust et les dépendances de test déjà en cache :

```powershell
powershell.exe -NoProfile -NonInteractive -File ./tests/gpui/run.ps1
cargo test --release --locked --offline -p albertbot --lib -- hud::tests desktop::overlay::tests confirm::tests
```

[Le banc GPUI](../tests/gpui/main.rs) utilise des fournisseurs fictifs, les vrais champs et des clics simulés. Il compare les glyphes visibles dans chaque champ dès le changement de fournisseur, sans redessin forcé. Il vérifie notamment **basalt → ChatGPT → ChatGPT 2**, les brouillons vides ou modifiés, les statuts et les dispositions larges et compactes. Le [script](../tests/gpui/run.ps1) instrumente une copie temporaire de GPUI 0.2.2 et laisse les sources Cargo intactes. La navigation et le pied de fenêtre sont extraits du formulaire. Les actions d’enregistrement sont neutralisées. Les métriques de police sont synthétiques.

La sonde vérifie aussi la bannière d’erreur, les états de recherche, les messages d’effacement longs et le statut d’une mission interrompue. À 760 × 360, elle quitte le menu avec **F6**, atteint une URL initialement hors écran avec **Tab**, revient au nom avec **Maj+Tab**, puis contrôle les glyphes et le brouillon après saisie. Elle attend la fin du défilement différé du clavier, mais exige une seule trame après un clic de fournisseur. À 1 120 et 760 de large, la liste des modèles doit remplir son cadre et défiler seule à la molette ; la page ne prend le relais qu’au bout de la liste. Ces événements sont simulés par GPUI : ils ne valident pas la saisie Windows réelle.

[Installation](../tests/gpui/install.rs) : à 760 × 360 et 1 120 × 780, le banc fait défiler le vrai catalogue sans télécharger de fichier. Il vérifie les libellés, les boutons, le chargement lent, la progression et les erreurs, dont un texte sans espaces. Les modèles sont d’abord absents, puis certains sont installés, en téléchargement ou en échec. Ajouter `-CudaLabels` à la commande du banc pour tester les textes de la variante CUDA au lieu des textes CPU. Ce paramètre ne charge aucun pilote ni moteur.

[La vue du bandeau](../tests/gpui/hud.rs) est testée aux mêmes échelles. La sonde vérifie le titre, le compteur et la question complète, puis déclenche les rappels de la trame suivante après observation. La visibilité est simulée. Si la première trame est recouverte, la sonde attend le retour de visibilité et vérifie que le bandeau redessine la question complète une seule fois avant de l’acquitter. Si une perte de visibilité ou de place est détectée après présentation, l’accord reste impossible pour cette question.

Les tests Rust contrôlent les styles du bandeau, l’exclusion de capture demandée et les refus si une question est illisible. Ils ne prouvent pas le rendu du compositeur Windows ni la destination des clics entre applications. La suite décrit la recette sur un poste isolé, sans essai intermédiaire demandé au propriétaire.

### Intégration Windows

Sur un **compte standard jetable**, partez du kit privé contrôlé selon [l’essai Windows](essai-windows.md). Notez sa variante et son empreinte. N’utilisez ni profil personnel, ni vraie clé, ni service externe. Les essais de liste et de confirmation demandent un fournisseur simulé local explicitement autorisé. À défaut, marquez ces cases **bloquées**. Ne modifiez jamais les droits d’un dossier personnel pour produire une erreur.

### Affichage

1. Testez à 1 366 × 768 et à 1 920 × 1 080, à 100 % et 150 % de mise à l’échelle. Relevez les dimensions physiques et la position de la barre des tâches. Si Windows ne propose pas une combinaison, notez-la comme non testée. Après chaque changement, fermez puis rouvrez les réglages, sans repositionner la fenêtre.
2. À l’ouverture, puis en réduisant la fenêtre au minimum, vérifiez le titre, le sélecteur **Français / English**, les 12 pages par défilement et **Appliquer**. Le bandeau d’erreur ne doit ni repousser les boutons hors écran, ni être coupé. Vérifiez aussi l’agrandissement et le retour en fenêtre. Contrôlez séparément la barre des tâches latérale si disponible.
3. Reprenez aussi à **125 %** si possible. À 1 120 × 780 logiques (1 400 × 975 physiques à 125 %), vérifiez la barre du bas avant et après modification sur **Installation**, **Modèle** et **Touches**. « Appliqué » et « Modifications non appliquées » doivent rester horizontaux. Les erreurs longues doivent passer à la ligne sans recouvrir les champs. Dans **Modèle**, l’URL doit occuper la largeur disponible et l’identifiant doit rester lisible à gauche de **Lister les modèles**. Comparez les bords gauche et droit du champ URL à ceux de la colonne. Vérifiez que `http://127.0.0.1:8080/v1` est lisible en entier, avec et sans focus. Comparez les deux entrées ChatGPT et basalt du [contrôle A4](essai-nvidia.md), avec et sans la mention **Fournisseur actif**. Les deux champs doivent garder leur largeur quand l’aide de l’abonnement remplace le bloc **Clé API**. Vérifiez à nouveau après défilement et en fenêtre réduite. Testez Tab, Maj+Tab, Début et Fin dans les deux champs sans envoyer de requête.
4. Vérifiez la lisibilité des textes et des chemins longs, le contraste du focus, l’alignement et les retours à la ligne sur **Installation**, **Modèle**, **Touches**, **Journal** et **Serveurs MCP**. Un nom secondaire peut être abrégé, jamais une cible d’autorisation ou une consigne de reprise. Vérifiez les deux colonnes et leur empilement en largeur réduite. Sans saisir de clé, envoyer de texte ni lancer de test en ligne, vérifiez également les champs à côté des boutons : **Clé API** de basalt, ajout de dossier dans **Outils** et saisie dans **Journal**. Dans **Voix**, les champs **Modèle** et **Voix** doivent partager la ligne et la fréquence doit rester lisible avant « Hz ». Une seule action principale pleine par vue.

Sur le poste isolé, placer une cible factice d’un autre processus derrière le bandeau. Un clic au centre puis sur les bords doit atteindre cette cible **une seule fois**, sans activer AlbertBot. Refaire le contrôle avec une question complète, puis au retour à la hauteur normale. Vérifier la lisibilité et l’exclusion de capture séparément. Si Windows refuse les styles passifs, l’exclusion, le déplacement ou le redimensionnement, le bandeau doit rester masqué et l’accord vocal doit être refusé.

Sur ce même poste isolé, vérifier le changement de bureau virtuel et le retour, sans action réelle à autoriser. Une question masquée ou dont la visibilité ne peut pas être établie doit être refusée. Si une question déjà présentée est invalidée, annuler avec Échap et formuler une nouvelle demande. La surveillance est périodique, pas une preuve de visibilité de chaque pixel à tout instant.

### Clavier et erreurs

- Dès l’ouverture, sans clic, pressez **Tab**, puis **Maj+Tab**. Parcourez les 12 pages, les langues, les champs, les boutons et les interrupteurs dans les deux sens. Le contrôle doit apparaître dans sa zone avant activation. Vérifiez les deux défilements sur une liste simulée de 30 modèles, du premier au dernier résultat puis en sens inverse. Filtrez, puis videz le filtre. La recherche doit repartir en haut.
- Activez une page par **Entrée**. **F6** doit permettre de passer du menu à la page et de revenir. Hors saisie, **Page suivante / Page précédente** font défiler le contenu. Entrez du texte factice dans un champ simple, puis sur plusieurs lignes dans les arguments d’un serveur **désactivé**. Tab et Maj+Tab doivent permettre d’en sortir sans insérer de tabulation ni déclencher de requête réseau.
- Modifiez l’option des bips sans appliquer. Activez l’autre langue avec **Espace**, puis revenez avec **Entrée**. Vérifiez un seul changement par relâchement, les libellés, aides, messages et le brouillon. Avant de fermer les réglages, choisissez la nouvelle langue. À la réouverture, seule la langue doit avoir changé, pas les bips non appliqués. Recommencez en appliquant, puis vérifiez la persistance.
- Ajoutez deux fournisseurs factices au brouillon. Retirez le premier avec Entrée, relâchez puis pressez de nouveau Entrée sans déplacer le focus. Le second doit rester. Recommencez avec un double clic rapide. Dans **Journal**, ouvrez une demande d’effacement. Le focus doit être sur **Annuler** et une seconde pression sur Entrée doit annuler. Aucun double clic sur la première étape ne doit valider la seconde. Aucune donnée réelle ne doit être présente.
- Suivez les [incidents de premier lancement](premier-lancement.md) : fichier de test invalide, enregistrement refusé, fournisseur simulé indisponible, reprise après correction. Vérifiez que le brouillon reste disponible après l’échec d’une écriture, qu’aucun succès n’est affiché et qu’aucune clé ou valeur confidentielle n’est montrée. Le fichier invalide doit rester intact.
- Rejouez [les confirmations](premier-lancement.md) sur opérations simulées. Vérifiez le bandeau entier, pointeur dessus, sur chaque écran concerné. Refusez si une cible est illisible. Toute action sans consentement valide bloque la validation. **Échap** ne doit jamais approuver.

## English

### Off-screen development checks

Use the two commands in the French section from the repository root on Windows x64 with Rust and the test dependencies already cached. The [GPUI harness](../tests/gpui/main.rs) uses fake providers, real editors and simulated clicks. It checks visible glyphs immediately after **basalt → ChatGPT → ChatGPT 2**, empty and edited drafts, status labels and both wide and narrow layouts, without forcing a redraw. The [runner](../tests/gpui/run.ps1) instruments a temporary copy of GPUI 0.2.2, not the Cargo registry. Navigation and footer come from the form itself. Save actions are disabled. Font metrics are synthetic.

The harness also checks the error banner, model lookup states, long deletion messages and the status of an interrupted mission. At 760 × 360 it leaves the menu with **F6**, reaches an initially off-screen URL with **Tab**, goes back to the name with **Shift+Tab**, then checks the glyphs and draft after typing. It allows deferred keyboard scrolling to finish but requires a single frame after a provider click. At widths of 1120 and 760, the model list must fill its frame and scroll on its own with the wheel; the page takes over only at the end of the list. GPUI simulates these events; this does not verify native Windows text input.

[Installation](../tests/gpui/install.rs): at 760 × 360 and 1120 × 780, the harness scrolls through the real catalog without downloading files. It checks labels, buttons, slow loading, progress and errors, including unbroken text. The first run uses missing packs; the second includes installed, downloading and failed packs. Add `-CudaLabels` to the harness command to test CUDA wording instead of CPU wording. This switch loads no drivers or speech engines.

[The overlay view](../tests/gpui/hud.rs) is tested at the same scales. The harness checks the heading, counter and entire prompt before invoking next-frame callbacks. Visibility is simulated. If the first frame is covered, the test waits for visibility to return and checks that the overlay redraws the full prompt once before acknowledging it. If the prompt loses visibility or no longer fits after presentation, approval stays disabled for that question.

The Rust tests check overlay styles, requested capture exclusion and rejection of unreadable prompts. They cannot establish actual Windows composition or cross-application click delivery. The remaining checks are for an isolated Windows test system, not an intermediate owner trial.

### Windows integration

Use a **disposable standard account** and the private kit checked in the [Windows trial](essai-windows.md). Record the variant and hash. Do not use a personal profile, a real key or an external service. Model list and confirmation checks require an explicitly authorized local mock provider. Mark them **blocked** if none is available. Never change permissions on a personal folder to induce a failure.

### Display

1. Test 1,366 × 768 and 1,920 × 1,080 at 100% and 150% scaling. Record physical dimensions and taskbar position. Mark unsupported Windows combinations as untested. After each change, close and reopen settings without moving the window.
2. At opening size and at minimum size, check the title, **Français / English**, all 12 pages by scrolling, and **Apply**. The error banner must not be clipped or push the buttons off screen. Maximize and restore. Check a side taskbar separately if available.
3. Also try **125%** if available. At 1,120 × 780 logical pixels (1,400 × 975 physical at 125%), check the footer before and after a change on **Installation**, **Model** and **Shortcuts**. “Applied” and “Unapplied changes” must stay horizontal. Long errors must wrap without overlapping fields. Under **Model**, the URL field must fill the available width and the model ID must remain readable next to **List models**. Compare both edges of the URL field to the column edges. Check that `http://127.0.0.1:8080/v1` is fully visible with and without focus. Compare both ChatGPT entries with basalt in the [A4 check](essai-nvidia.md), with and without the **Active provider** label. Both fields should retain their widths when subscription help replaces the **API key** section. Check again after scrolling and at reduced window size. Test Tab, Shift+Tab, Home and End in both fields without sending a request.
4. Check text and long paths, focus contrast, alignment and wrapping in **Installation**, **Model**, **Shortcuts**, **History** and **MCP servers**. A secondary name may be shortened, never an approval target or a recovery instruction. Check the two columns and their stacked layout at narrow widths. Without entering a key, sending text or starting an online test, also check the fields next to the buttons: basalt **API key**, folder entry in **Tools** and text entry in **History**. Under **Voice**, the **Model** and **Voice** fields should share a row, with the sample rate readable before “Hz”. Only one solid primary action per view.

On the isolated system, position a dummy target from another process behind the overlay. Each click at the center or edges must reach that target **exactly once**, without activating AlbertBot. Repeat with a full approval prompt and after returning to normal height. Check legibility and capture exclusion separately. If Windows rejects the passive styles, capture exclusion, repositioning or resizing, the overlay must stay hidden and voice approval must be denied.

On the same isolated system, check a virtual desktop switch and return, without approving a real action. A hidden prompt or one whose visibility cannot be established must not permit approval. If an already presented prompt is invalidated, cancel with Esc and make a new request. Periodic checks cannot prove every pixel was visible at all times.

### Keyboard and errors

- Without clicking, press **Tab** and **Shift+Tab**. Reach all 12 pages, both languages, inputs, buttons and switches in both directions. Each focused control must be visible before activation. In a mock list of 30 models, check both scroll areas from first to last result and back. Filter and clear the search. Results should restart at the top.
- Open a page with **Enter**. Use **F6** to switch between the menu and the page. Outside text inputs, use **Page Down / Page Up** to read the page. Enter dummy text in a single-line input and several lines of arguments for a **disabled** server. Tab and Shift+Tab must leave the field without inserting tabs or starting a network request.
- Change the cues option without applying it. Switch languages with **Space**, then switch back with **Enter**. Check one change per key release, labels, hints, messages and the draft. Choose the new language before closing settings. Reopen them. Only the language should persist, not unapplied cues. Repeat with Apply and check persistence.
- Add two dummy providers to the draft. Remove the first with Enter, release it and press Enter again without moving focus. The second provider must remain. Repeat with a quick double click. In **History**, request deletion. **Cancel** must have focus and a second Enter must cancel. A double click on the first step must never confirm the second. There must be no real data.
- Follow the [first-run failure checks](premier-lancement.md): invalid test file, denied save, unavailable mock provider and recovery. A failed write must preserve the draft and show no success message, key or confidential value. An invalid file must remain intact.
- Repeat the [confirmation checks](premier-lancement.md) with simulated operations. Check the whole overlay, with the pointer over it, on each relevant display. Reject unreadable targets. Any action without valid consent blocks approval. **Esc** must never approve.

## Fiche de preuve / Evidence record

Une ligne par essai et par langue. Gardez les échecs initiaux et les reprises séparés. Aucune donnée privée, capture brute, clé, chemin de profil ou journal. / One row per test and language. Keep initial failures and retries separate. No private data, raw screenshots, keys, profile paths or logs.

```text
Kit, SHA-256, Windows, CPU/CUDA :
Écran / Display, %, barre / taskbar, taille / window size :
FR ou / or EN, étape / step, touches / keys :
Attendu / Expected, observé / actual :
Résultat / Result : à faire / pending | bloqué / blocked | échec / fail | réussi / pass
Reprise / Retry, vérification indépendante / independent review :
```

Si des captures sont autorisées, comparez localement les vues Installation, confirmation et erreur à 100 % et 150 % après avoir masqué tout identifiant. Ne conservez que le constat. / If screenshots are authorized, compare Installation, confirmation and error views locally at 100% and 150% after masking all identifiers. Keep only the findings.

Une relecture du code et les tests des dimensions ne remplacent pas une observation Windows. Après correction, une autre personne doit vérifier les parcours sur le kit identifié. / Code review and geometry tests do not replace Windows observation. After changes, another reviewer must check the flows on the identified kit.
