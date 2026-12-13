# AlbertBot · Diagnostic avant la V1.0

**Référence :** v0.4.1, commit `2dacf5a`, Windows x64, Rust et Cargo 1.98.0. Revue du 13 décembre 2026.

**Décision : conserver la base Rust et GPUI. Ne pas élargir la diffusion en l’état.** La première démonstration à réussir est simple : sur un PC sans outils de développement ni NVIDIA, une personne installe AlbertBot, choisit son modèle, obtient une réponse en français et peut l’interrompre. Un échec doit lui indiquer comment reprendre.

Le plan 01 de la Roadmap couvre ce diagnostic. Le plan 02 porte les corrections et les essais réels. Les repères ci-dessous renvoient à ces tâches. Les chemins Rust sont relatifs à `crates/albertbot/src/`.

## Résultats vérifiés

| Vérification | Résultat et portée |
|---|---|
| Bibliothèque, profil CPU | 174 réussis, 0 échec, 12 ignorés sur 186 |
| Bibliothèque, profil CUDA (revue indépendante) | 174 réussis, 0 échec, 12 ignorés sur 186. Même suite, pas 348 scénarios différents. |
| Clippy, toutes cibles et fonctionnalités | Code de sortie 0. 32 emplacements distincts par règle, fichier et ligne, dont 19 `collapsible_if`. Avertissement de compatibilité future de `proc-macro-error2` 2.0.1. |
| Revue indépendante R0, Claude Opus 5.5 | Architecture : **6,5/10**. Modules bien séparés ; portée des accords trop large et parcours central peu testé. Aucune correction effectuée. |
| Charte Studio 4.3.2 | Les 19 couleurs sombres nommées dans `theme.rs` correspondent exactement aux variables CSS de référence. Rendu non observé. |

**Validation globale bloquée, pas de note globale.** Grille : clarté 15 %, visuel 20 %, fonctionnement 25 %, architecture 25 %, robustesse 15 %. Seule l’architecture est notée. Sans essai interactif, sortie audio mesurée et Windows vierge, les quatre autres axes restent non évalués. Seuil de sortie : 8/10 sur chaque axe et au total, preuves disponibles, aucun défaut critique ou majeur ouvert.

Les tests ignorés concernent notamment des modèles locaux, services réels, captures et historiques. Aucun accès au bureau, à la configuration privée ou aux conversations n’était nécessaire à cette revue. Un test compilé avec CUDA ne valide pas l’inférence sur GPU.

## Avant toute nouvelle diffusion

### F1 · L’exécutable doit pouvoir démarrer sans NVIDIA

`release.ps1` compile avec `--features cuda`, puis copie seulement `albertbot.exe`. Le binaire local de `target/release` importe directement `cublas64_13.dll`. Si la DLL manque, la sélection d’un moteur CPU dans les réglages intervient trop tard. Le binaire de test CPU n’a pas cet import ; les deux binaires de test importent DirectML et les bibliothèques d’exécution VC++ 140. Leur présence sur le poste cible reste à vérifier. L’exécutable publié n’a pas été retéléchargé.

**Contrôle :** produire des paquets distincts, verrouillés, CPU par défaut. Inspecter leurs imports, vérifier les ressources de voix et tester le paquet réellement distribué. Ne pas embarquer de DLL tierce sans vérifier ses droits.

### D1 · Décider des conditions de redistribution

Constat technique, pas un avis juridique. Aucun fichier de licence du projet à la racine ni licence déclarée pour AlbertBot dans Cargo. Les métadonnées des dépendances Rust seules ne décrivent pas tout le logiciel livré.

- **Embarqué :** `tts/kokoro.rs:64` et `tts/piper.rs:74` appellent `espeak-rs`. La crate `espeak-rs-sys` 0.2.0 déclare MIT, mais son arbre contient le code C [eSpeak NG](https://github.com/espeak-ng/espeak-ng) sous GPL-3.0 ou ultérieure (`src/libespeak-ng/speech.c`). La sortie de compilation contient `cargo:rustc-link-lib=static=espeak-ng`. Vérifier les obligations de licence, notices et sources correspondantes, y compris pour les versions déjà diffusées. Si incompatibles avec la licence voulue, évaluer un autre composant. Ne pas déduire le régime du logiciel du seul nom de la crate.
- **Ressources locales :** `espeak-rs` recherche aussi `espeak-ng-data`. Le script de livraison ne copie pas ce répertoire. Vérifier la phonétisation française sur poste neuf ; son échec n’est pas établi.
- **Téléchargé après installation :** inventorier séparément chaque variante dans `models.rs::PACKS`. Exemples : [Parakeet](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx) (CC BY 4.0), [Kokoro](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX) (Apache 2.0), [Supertonic 3](https://huggingface.co/Supertone/supertonic-3) (OpenRAIL-M), [voix Piper](https://huggingface.co/rhasspy/piper-voices) (fiches distinctes). Séparer conditions des modèles, jeux de données et sorties audio. Vérifier les conversions, attributions et restrictions sur les révisions retenues.
- **À compléter :** inventaire des binaires natifs et notices, dont ONNX Runtime, DirectML, VC++ et CUDA selon le paquet. Distinguer les conditions d’accès aux services distants des droits de distribution des binaires.

### F3 et D2 · Récupérer un premier démarrage incomplet

`main.rs` crée le journal puis lance `audio::start()` avant la zone de notification et le HUD. `config.rs::root` privilégie normalement le dossier de l’exécutable. Sans droit d’écriture, périphérique d’entrée ou de sortie, ou avec un format par défaut autre que F32 (`audio.rs:61–85`), le chemin d’erreur peut quitter avant tout diagnostic graphique. Risque établi par lecture, non reproduit sur machine vierge.

`settings/install.rs::steps` vérifie le nom du modèle, pas la disponibilité du fournisseur. Les lots de `models.rs` ciblent des révisions `main` ; certains fichiers n’ont pas d’empreinte. Une taille attendue ne suffit pas à vérifier leur contenu.

**Contrôle :** rendre les erreurs visibles et récupérables, distinguer « configuré » de « testé », préserver le mode portable. Rejouer sans micro, en lecture seule, avec fournisseur absent puis disponible, transfert interrompu et fichier altéré. Vérifier les empreintes des fichiers sur des révisions fixes.

### F2, F5 et D3 · Rendre l’autorisation compréhensible et limitée

`tools/mod.rs::Ctx::confirm` mémorise un oui pour la tâche. C’est volontaire et testé, mais cet accord ne distingue pas l’action ou la cible. Les tâches de fond refusent une demande nécessitant confirmation : conserver cette garantie. Les appels MCP et écran ne passent pas par la même confirmation que les fichiers. La plaque « dossiers autorisés » ne doit pas laisser croire qu’elle couvre tous les outils.

**Contrôle :** annoncer action et cible, permettre un lot explicite, redemander si l’effet change. Un accord de lecture ne permet pas de supprimer. Vérifier qu’une réponse tardive à une question expirée ne peut pas valider la suivante (`confirm.rs`, risque à confirmer). Tester aussi refus, verrouillage et Échap.

`secrets.rs` utilise le gestionnaire d’identifiants Windows ou l’environnement. Cela ne rend pas anonymes les traces : `orchestrator.rs` journalise du texte, `agent.rs` des arguments d’outils, `journal.rs` garde jusqu’à 50 tours détaillés avec captures et `subagents.rs` écrit des historiques séparés. Le plafond de 50 ne vaut pas pour toutes les données.

**Contrôle :** séparer métriques et traces détaillées. Utiliser une phrase factice pour vérifier conservation, effacement et destination locale ou distante. En mode minimal, les métriques ne doivent révéler ni texte brut, ni arguments privés, ni images.

## Architecture et dette technique

`main` démarre l’audio et les services. `orchestrator` traite touche, dictée, interruption et transcription. `agent` alterne modèle et outils, puis `voice` alimente la file audio. `subagents` conserve les missions ; `mission_report` et `inbox` exposent leurs résultats. Conserver cette séparation, la reprise limitée du modèle, les garde-fous contre les répétitions et le suivi persistant des missions.

**F4 · Test manquant :** la suite ne démontre pas un tour complet `Agent::turn` avec outil et interruption. Le test de l’orchestrateur porte sur l’intention de lire des notifications. Ajouter un fournisseur simulé local et des fichiers temporaires : tour réussi, refus, interruption pendant un outil, reprise sans deuxième effet. Éviter une refonte avant ces tests.

**Ponytail :** aucune dépendance directe manifestement superflue parmi les 20 dépendances normales. Pistes, non réalisées : réutiliser les constantes Win32 de `windows` dans `rawinput.rs`, vérifier si le relais de messages de `orchestrator.rs:593` peut disparaître, échanger les canaux couleur sur place dans `desktop/capture.rs:98–106` pour éviter une allocation. Mesurer avant et après. Ne pas supprimer de garde de taille ni généraliser un état global pour quelques lignes.

## Essais réels encore nécessaires

1. **V1 · Installation.** Windows x64 propre, compte standard sans SDK, CUDA ni configuration personnelle, puis poste NVIDIA. Documenter les versions et prérequis, installer transcription et voix, connecter un modèle de test, poser une question, interrompre, reprendre une mission puis redémarrer. Rejouer les cas d’erreur F3. Tester ensuite la mise à niveau et le retour arrière sur un profil factice.
2. **V2 · Réactivité.** Fixer matériel, modèles, versions, fournisseur, réseau et paramètres. Séparer 5 démarrages à froid et 50 tours à chaud sans outil (10 phrases françaises répétées 5 fois). Mesurer du relâchement à la première parole hors bip, avec capture de sortie synchronisée. Publier médiane et 95e centile, erreurs et tours sans son. `tts_first_audio` observe la file via `Voice::playing`, pas le premier son effectivement joué. Cible à chaud : p95 < 2 s sur le profil de référence. Mesurer séparément le délai de coupure lors d’une interruption.
3. **V2 · Ressources.** Noter RAM privée, mémoire GPU dédiée, CPU au repos et pics pendant les tours. Mesurer avant lancement puis après chargement et à la fin de la série. Isoler le coût du modèle de langage. Objectif historique du profil léger : environ 1 Go de VRAM additionnelle maximum, pas une mesure de cette version.
4. **V3 · GPUI.** Garder les constantes natives et les composants partagés de `theme.rs` et `settings/ui.rs`. Police Segoe UI Variable Text, corps 12/13 px, lignes 38 px, contrôles 32 px et rayon 7 px sont cohérents avec Studio. La navigation fixe à 232 px (`settings/mod.rs:306`) diffère de la référence adaptative 245/272/286 px. Vérifier l’usage avant de modifier. Comparer les captures d’installation, de confirmation et d’erreur à 100 % et 150 %, écran compact puis large. Vérifier clavier, focus, contraste et absence de texte tronqué. Aucune intégration CSS ou web requise.

## Reproduire les contrôles exécutés

Depuis le dépôt avec le cache Cargo, MSVC, les outils natifs et, pour les variantes concernées, le SDK CUDA :

```powershell
cargo test --release --locked --offline -p albertbot --lib
cargo test --release --locked --offline --features cuda -p albertbot --lib
cargo clippy --release --locked --offline --all-targets --all-features --message-format=json
cargo metadata --offline --locked --format-version 1 --features cuda --filter-platform x86_64-pc-windows-msvc
```

Pour inspecter les imports, utiliser `llvm-readobj --coff-imports` sur l’exécutable local et les deux chemins de tests indiqués par Cargo. Enregistrer séparément les résultats des exécutables de production avant diffusion. Ne pas activer globalement les tests ignorés : certains utilisent le bureau, des fichiers locaux ou un fournisseur réel.
