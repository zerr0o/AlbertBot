<p align="center">
  <img src="crates/albertbot/assets/albertbot.png" width="96" alt="AlbertBot">
</p>

<h1 align="center">AlbertBot</h1>

<p align="center">
  <b>Parlez. Il agit.</b><br>
  Un assistant vocal de bureau, local et rapide, dans un seul exécutable.
</p>

<p align="center">
  <code>Windows x64</code> · <code>Rust</code> · <code>Transcription locale CPU ou CUDA</code>
</p>

---

## En trois gestes

1. Téléchargez [`albertbot.exe`](https://github.com/zerr0o/AlbertBot/releases/latest) et posez-le dans un dossier.
2. Lancez-le. Il télécharge sa transcription et sa voix.
3. Maintenez une touche, parlez, relâchez.

## Ce qu'il sait faire

| | |
|---|---|
| **Écouter** | Parakeet sur le processeur ou Whisper Medium, Large-v3, Large-v3 Q5 et Large-v3 Turbo Q5 sur GPU NVIDIA (version CUDA) |
| **Répondre** | Trois voix locales : Piper, Kokoro, Supertonic 3 |
| **Agir** | Fichiers, PowerShell, pilotage de l'écran, serveurs MCP |
| **Déléguer** | Des sous-agents développent en arrière-plan et rendent compte |
| **Dicter** | Votre voix tapée au clavier, sans passer par un modèle |
| **Apprendre** | Des skills : de simples fiches Markdown dans un dossier |

## Votre modèle, votre choix

Toute API compatible OpenAI, locale ou distante : llama.cpp, Ollama, OpenRouter, OpenAI.
Ou votre abonnement ChatGPT, par la connexion de Codex.

## Les touches

| | |
|---|---|
| Touche agent, maintenue | Parler à l'assistant |
| Appui bref au repos | Écouter les notifications non lues |
| Touche dictée, maintenue | Dicter du texte |
| Nouvel appui | Couper et reprendre la parole |
| `Échap` | Tout arrêter |

Touches et combinaisons se règlent depuis l'icône de la zone de notification, comme tout le reste.

## Transcription et réactivité

Dans **Réglages → Transcription**, téléchargez le moteur choisi puis cliquez sur **Appliquer**. Le mode automatique privilégie Whisper Large-v3 (3,1 Go), puis Large-v3 Q5 (1,08 Go), Large-v3 Turbo Q5 (574 Mo), Medium (1,53 Go), Parakeet INT8 et Parakeet. La dictée et les commandes vocales partagent le même moteur ; un seul est chargé en mémoire.

Les bruits très brefs et les génériques isolés de sous-titres sont filtrés sans second décodage Whisper. Une mention intégrée à une phrase reste dictée.

Dans **Réglages → Voix**, **Tester** fait lire la même phrase à chaque voix locale sans changer la sélection ni enregistrer les réglages. **Arrêter**, la touche Échap ou le choix d’un autre essai interrompt la lecture.

Ajustez la vitesse de 0,80× à 1,25× par pas de 0,05×. Chaque moteur conserve son réglage : 1,05× pour Supertonic par défaut, 1,00× pour les autres. Le service en ligne doit accepter le paramètre `speed` pour les vitesses personnalisées. Activez **Phrasé naturel** pour synthétiser les phrases ensemble plutôt que de les couper aux premières virgules. Le début de la réponse peut alors arriver un peu plus tard.

Dans **Modèle**, `none` demande au fournisseur de désactiver le raisonnement s’il le permet ; « Non envoyé » conserve le choix du fournisseur.

## Notifications à la demande

Dans **Réglages → Notifications**, activez la boîte et les sources souhaitées, puis **Appliquer**. Elle est désactivée par défaut. Les missions ne déclenchent plus de réponse spontanée ; une opération de fond exigeant un accord reste bloquée sans rien autoriser. Les fins de mission sont regroupées sur cinq secondes. Le compteur de l’overlay indique les éléments non lus, même si Windows n’affiche pas la notification. Le bip est joué sur la sortie audio d’AlbertBot, indépendamment de la bulle Windows. Utilisez **Tester le bip**, et **Bip aussi la nuit** pour le garder de 22 h à 8 h. Les bips automatiques respectent le mode Ne pas déranger ; pendant une conversation, ils attendent au maximum 20 secondes. Verrouillage et suspension (une heure) masquent les alertes.

Appuyez brièvement sur la touche agent (moins de 250 ms), ou dites « Lis mes notifications ». Albert lit jusqu’à trois éléments à la fois, d’abord les rendez-vous et rappels, puis les blocages et échecs. Le reste attend la prochaine lecture. Une interruption de cette lecture conserve le lot. Quand l’agent consulte une notification, elle est aussitôt marquée comme vue, même s’il ne la lit pas à voix haute. Les autres restent en attente. Sans alerte, un appui bref au repos ne lance ni transcription ni réponse.

Les bilans de mission précisent le résultat, le blocage éventuel, qui peut intervenir et la prochaine étape. Si un bilan complexe nécessite une reformulation, le modèle principal peut la préparer en arrière-plan, sans outil ; la lecture n’attend jamais ce calcul. Le texte court d’origine reste disponible. Les rapports détaillés restent dans `logs/subagents` ; la file conserve seulement les références de mission, pas leurs bilans.

Après l’écoute, demandez « Que dit la deuxième ? », « Qu’est-ce qui a déjà été fait ? » ou « Vas-y, termine toi-même ». Pendant quinze minutes, Albert peut retrouver l’exécution entendue, même si la mission a été relancée. S’il y a plusieurs cibles possibles, précisez laquelle. Une notification ne lance aucune action et ne remplace jamais une autorisation.

« Rappelle-moi dans deux minutes » lance un minuteur AlbertBot sans événement d’agenda ni requête au modèle. Les rappels locaux sont enregistrés avec leur échéance et leur libellé et restent disponibles 24 h après échéance. Ils sont indépendants des sources Missions et Agenda, mais nécessitent les notifications activées. Désactiver les notifications supprime les rappels locaux en attente. AlbertBot doit tourner pour les diffuser. Pour inscrire un rendez-vous, demandez explicitement un événement dans l’agenda.

L’agenda nécessite le serveur MCP proposant `agenda_lire`. Tant qu’AlbertBot tourne, il consulte les prochaines 24 h toutes les cinq minutes, puis vérifie les rendez-vous dix minutes avant leur début. Après une création ou modification via le serveur d’agenda, AlbertBot relit aussitôt la liste. Un rendez-vous ajouté tardivement est signalé à sa découverte, sans rappel après son début. Aucun titre n’est annoncé. Sans identifiant fourni par le serveur, deux rendez-vous simultanés sont distingués par leur rang dans le créneau. Ce suivi ne réveille pas Windows et ne lance aucune action suggérée par un événement.

## Mémoire et confidentialité

- **Conversation** (`logs/conversation.json`) : les échanges textuels terminés sont enregistrés après chaque réponse et repris au démarrage. Vers 48 000 tokens estimés, le modèle configuré résume les anciens échanges en arrière-plan, sans outil. Les originaux ne sont retirés qu’après réception d’un résumé non vide. Les échanges récents restent mot pour mot.
- **Journal détaillé** (`logs/turns/`) : les 50 derniers tours conservent aussi les appels, résultats et captures. L’outil `journal_read` permet de rechercher un tour ou une image précise, sans les réinjecter dans chaque requête. La lecture des captures nécessite que le pilotage soit activé. Les très gros champs et le nombre d’images sont bornés. Ces fichiers locaux ne sont **pas chiffrés** : le masquage de secrets textuels est partiel et les captures peuvent contenir des données privées. Les éléments consultés par le modèle lui sont transmis.
- **Diagnostics** (`logs/model-errors.json`) : les 32 derniers échecs et tentatives de reprise du modèle vocal survivent au redémarrage, sans les textes, clés ni réponses HTTP. Le journal de latence détaillé reste limité à la session.

## Compiler

Sous Windows avec MSVC, CMake et LLVM/libclang :

```
cargo build --release                 # CPU
cargo build --release --features cuda # NVIDIA, avec le SDK CUDA
```

La version CUDA requiert les DLL CUDA/cuBLAS correspondantes dans le PATH. `release.ps1` compile cette version et ne copie que l’exécutable dans `release/AlbertBot` (ni modèles ni configuration).

<p align="center"><sub>Réglages dans <code>albertbot.toml</code>, décrits dans <code>crates/albertbot/src/config.rs</code> · Journal dans <code>logs/</code></sub></p>
