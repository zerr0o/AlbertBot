# AlbertBot

Assistant vocal de bureau pour Windows, en Rust. Appui sur une touche, parole,
réponse orale. L'agent peut piloter l'écran, gérer des fichiers, exécuter des
commandes PowerShell et appeler des serveurs MCP.

## Structure

| Dossier | Rôle |
|---|---|
| `crates/albertbot` | L'application `albertbot.exe` : assistant, HUD et fenêtre de réglages |
| `crates/albertbot-io` | Capture d'écran DXGI et push-to-talk Raw Input |
| `crates/tts-sidecar` | Voix piper, dans un processus séparé |
| `models/` | Modèles parakeet (transcription) et piper (voix), non versionnés |

`albertbot` est hors du workspace Cargo : piper et parakeet demandent deux
versions incompatibles d'ONNX Runtime. C'est aussi la raison du sidecar.

## Compiler et lancer

```
cargo build --release
cd crates/albertbot
cargo build --release
cargo test --lib
../../target/release/albertbot.exe
```

## Configuration

Une seule application. Les réglages s'ouvrent depuis l'icône de la zone de
notification (clic gauche, ou clic droit puis « Réglages »). « Appliquer »
écrit le fichier et applique les réglages tout de suite, sans redémarrage.

`albertbot.toml` à la racine, ou le fichier désigné par `ALBERTBOT_CONFIG`.
Les champs sont décrits dans `crates/albertbot/src/config.rs`.

- `[providers.<nom>]` : toute API compatible OpenAI (`base_url`, `model`).
  `[brain] provider` choisit le fournisseur actif. Les clés API vont dans le
  gestionnaire d'identifiants Windows, jamais dans ce fichier.
- `[files] allowed_dirs` : dossiers où l'agent agit sans demander. Ailleurs, il
  demande une confirmation vocale (oui ou non). La suppression envoie à la corbeille.
  `ask_outside = false` supprime cette confirmation : l'agent agit partout, avec vos droits.
- `[voice]` : `provider = "piper"` (local, très rapide, voix de `models/piper`
  choisie par `piper_voice`) ou `"api"` (service compatible OpenAI
  `/audio/speech` : `api_base_url`, `api_model`, `api_voice`, `api_sample_rate`).
  Sa clé va dans le gestionnaire d'identifiants, sinon dans `api_key_env`.
- Skills : fiches de savoir-faire dans le dossier `skills` à côté d'AlbertBot
  (`<nom>/SKILL.md` ou `<nom>.md`). Le modèle lit une fiche quand la demande
  s'y rapporte. Ce dossier est toujours autorisé.
- `[mcp.<nom>]` : serveur MCP stdio (`command`, `args`, `env`) ou HTTP (`url`,
  `headers`). `tools` limite les outils exposés.
- `[keys]` : touches ou combinaisons du mode agent (`agent`) et du mode
  dictée (`dictation`), écrites « Ctrl gauche+Maj gauche ». Une combinaison
  appartient à un seul mode ; la page « Touches » des réglages l'enregistre
  quand on l'appuie puis la relâche.
- `[dictation]` : silence de fin de phrase (`silence_ms`) et pause par
  caractère tapé (`type_delay_ms`).
- `[hud]` : coin (`corner`) et écran (`monitor`, 0 = écran principal).
- `[agent]` : pauses du pilotage de l'écran (`action_gap_ms`, `focus_settle_ms`,
  `type_delay_ms`) et nombre maximal d'appels au modèle par demande.
- `[subagents]` : tâches de fond que l'agent principal délègue (développement,
  tâches longues). `provider` (nom d'un `[providers.<nom>]` ; vide = celui de
  l'agent principal), `effort` par défaut, `max_parallel`, `max_tool_iters`.
  Un sous-agent a les fichiers, le shell et les serveurs MCP, pas l'écran.
  L'agent principal utilise `agent_spawn`, `agent_list`, `agent_read`,
  `agent_send` et `agent_stop` ; à la fin d'une tâche, il en annonce le
  résultat à voix haute. La page « Sous-agents » des réglages les suit et les arrête.

## Utilisation

- Touche du mode agent, maintenue : parler à l'agent (par défaut F13 ou
  « Souris précédent »).
- Touche du mode dictée, maintenue : la parole est tapée au clavier, sans
  passer par le modèle (par défaut « Souris suivant »).
- Les touches ne sont pas bloquées : elles arrivent aussi à l'application active.
- Nouvel appui pendant une réponse : coupe et écoute.
- Échap : arrête tout.

## Diagnostic

- `logs/albertbot-latency.jsonl` : un événement par ligne (latences, appels d'outils, messages `note`).
- Envoyer une demande sans micro : champ « Envoyer une demande » de la page Journal.
- `cargo run --release --example type_check` : vérifie la frappe dans le
  Bloc-notes. Ouvre une fenêtre et prend le clavier pendant quelques secondes.

## Limites connues

- L'outil `shell` n'est pas un bac à sable. Le contrôle des chemins d'une
  commande est une heuristique sur son texte.
- Le client MCP couvre les outils seulement : pas d'OAuth ni de ressources.
