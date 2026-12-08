# Spike basalt — discipline de cache & latence cerveau (Phase 0, item 4)

**Date** : 08/12/2026. **Modèle** : `qwen4-35b-a3b` via `http://127.0.0.1:8080/v1` (stream SSE).
**Préfixe de test** : ~1 700 tokens = system prompt FR AlbertBot (~450 mots) + 12 schémas d'outils (computer use + utilitaires) + question utilisateur. Température 0.

**Note de contention** : basalt est partagé (session orchestratrice + sous-agents spike-gpui/spike-tts qui l'utilisent comme cerveau). Les TTFT absolus sont gonflés ; les comparaisons chaud/froid restent valides. Le critique (revue Fable 5.2) avait mesuré sur machine plus calme : TTFT froid 0,8-1,16 s pour ~6 000 tokens, chaud 80-170 ms.

## Résultats

### 1. `reasoning_effort` (paramètre top-level du payload)
- `"none"` → 0 token de raisonnement, contenu direct. **Validé.**
- Défaut / `"low"` → ~29 tokens de raisonnement sur ce préfixe ; avec max_tokens=60, le contenu n'est jamais atteint (le raisonnement épuise le budget).
- Changer d'effort crée **une autre entrée de cache** (mesuré : `low` froid 609 ms vs `none` chaud ~100 ms).
→ **Un seul effort (`none`) sur le chemin vocal** ; si `low` sert aux étapes computer use, amorcer les deux entrées.

### 2. Cache de préfixe : chaud vs froid
- Préfixe identique répété : les **5 premières requêtes ratent** le cache (cached_tokens=0, TTFT 2,5-3,8 s) puis **hits systématiques** (cached=1696-1700, **TTFT 81-114 ms**).
- Cause : éviction par les clients concurrents (les sous-agents spikes interrogent basalt en parallèle) — corroboré par la mesure du critique (dégradation après ~3 min / ~150 requêtes).

### 3. Amorçage (priming `max_tokens: 1` puis vraie requête)
- Sous contention : **inefficace** (la sonde elle-même rate le cache, puis la vraie requête rate aussi : 4,0 s).
- Mesure critique (machine calme) : 794 ms puis **143 ms** — l'amorçage fonctionne quand l'entrée de cache survit entre la sonde et la requête.
→ Amorcer à la keydown PTT, mais **toujours vérifier `cached_tokens`** et re-amorcer en cas de miss.

### 4. Session pinning (en-têtes découverts dans serve/handler.py)
- `x-session-id: <id>` (+ variantes : x-opencode-session-id, x-session-affinity…) et `x-session-conversations: 1` pour épingler la session sur un slot.
- Test : 8 requêtes avec pin → les 3 premières hit (68-106 ms), puis éviction sous charge (TTFT 4,5-11 s, mise en file derrière les générations des autres clients).
→ **Le pin aide mais n'est pas une immunité.** AlbertBot doit l'envoyer systématiquement (`x-session-id: albertbot`).

### 5. Images (vision computer use)
- PNG synthétique 1280×720 : **+880 tokens** (2581 vs 1700). Froid : 5,0 s (contendu) ; répétition immédiate : cache raté sous contention (7,5 s).
- Mesure critique (calme) : 1280×720 ≈ 930 tokens, 0,75-0,9 s froid puis ~200 ms chaud ; natif 2560×1440 ≈ 3 650 tokens, 1,9 s froid.
→ **Toujours ≤ 1280 px** ; garder 1-2 images dans l'historique ; élaguer par lots à une frontière de tour (une modification en milieu d'historique invalide le cache à partir de ce point).

## Recommandations intégrées au plan (déjà dans PLAN.md v2.1)
1. En-têtes systématiques : `x-session-id: albertbot` + `x-session-conversations: 1`.
2. Amorçage du préfixe à la keydown PTT ; vraie requête à la keyup ;surveiller `cached_tokens` ; re-amorçage sur miss.
3. Préfixe stable à l'octet : tools triés/figés, aucun contexte dynamique dans le system prompt (il va dans le dernier message utilisateur).
4. Effort unique `none` sur le chemin vocal.
5. Métriques JSONL : cached_tokens + TTFT par tour ; alerter sur miss répété.
6. Si contention chronique : instance/pool KV dédié à AlbertBot (options basalt `kv-pool`, `max-running`, `min-free-vram-mib`) ou serveur basalt séparé.
7. HUD : signaler « cerveau occupé » quand TTFT dépasse ~1,5 s (file d'attente sous contention).

## Verdict spike
**GO** — la discipline de cache est validée et mesurable. Le cerveau chaud (80-170 ms TTFT) tient largement la cible p50 < 1,0 s de bout en bout ; le cas froid (~1 s) reste sous le plafond de 2 s. Le risque réel est la **cohabitation avec d'autres clients basalt** (éviction + file d'attente) : à surveiller en production, mitigations ci-dessus.
