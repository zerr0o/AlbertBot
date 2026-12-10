<p align="center">
  <img src="crates/albertbot/assets/albertbot.png" width="96" alt="AlbertBot">
</p>

<h1 align="center">AlbertBot</h1>

<p align="center">
  <b>Parlez. Il agit.</b><br>
  Un assistant vocal de bureau, local et rapide, dans un seul exécutable.
</p>

<p align="center">
  <code>Windows x64</code> · <code>Rust</code> · <code>46 Mo</code> · <code>aucune installation</code>
</p>

---

## En trois gestes

1. Téléchargez [`albertbot.exe`](https://github.com/zerr0o/AlbertBot/releases/latest) et posez-le dans un dossier.
2. Lancez-le. Il télécharge sa transcription et sa voix.
3. Maintenez une touche, parlez, relâchez.

## Ce qu'il sait faire

| | |
|---|---|
| **Écouter** | Transcription locale sur le processeur, en 200 ms environ |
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
| Touche dictée, maintenue | Dicter du texte |
| Nouvel appui | Couper et reprendre la parole |
| `Échap` | Tout arrêter |

Touches et combinaisons se règlent depuis l'icône de la zone de notification, comme tout le reste.

## Compiler

```
cargo build --release
```

<p align="center"><sub>Réglages dans <code>albertbot.toml</code>, décrits dans <code>crates/albertbot/src/config.rs</code> · Journal dans <code>logs/</code></sub></p>
