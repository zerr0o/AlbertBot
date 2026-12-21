//! Page « Voix » : moteur local (Piper, Kokoro, Supertonic) ou service en ligne compatible OpenAI.
use super::pages::{num, number};
use super::ui::{self, Kind};
use super::{field, field_on, go, input, line, lines, set, Page, Settings};
use crate::config::VoiceCfg;
use crate::i18n::{language, tr, Language};
use crate::secrets;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

/// Préréglage : libellé, URL de base, modèle, voix, variable d'environnement,
/// fréquence imposée (`0` : garder la fréquence actuelle).
type Preset = (&'static str, &'static str, &'static str, &'static str, &'static str, u32);

/// Libellé du préréglage OpenAI Realtime Mini (voix générée par IA, en option).
const REALTIME: &str = "OpenAI Realtime Mini";

/// Préréglages. Aucun ne change le moteur actif : ils ne remplissent que les
/// champs du service en ligne.
const PRESETS: [Preset; 4] = [
    ("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini-tts", "alloy", "OPENAI_API_KEY", 0),
    ("Serveur local", "http://127.0.0.1:8880/v1", "kokoro", "ff_siwis", "", 0),
    (REALTIME, "https://api.openai.com/v1", crate::config::REALTIME_MINI, "cedar", "OPENAI_API_KEY", 24000),
    ("OpenRouter", crate::config::OPENROUTER, crate::config::HEYGEN_TURBO, "nadine", "OPENROUTER_API_KEY", 44100),
];

/// Explication affichée quand le modèle Realtime est choisi.
fn realtime_note() -> &'static str {
    tr(
        "Voix générée par IA, pas une voix humaine. OpenAI Realtime ouvre une connexion WebSocket seulement quand Albert parle et n'envoie que le texte à lire à ce moment : ni micro, ni historique de conversation. PCM à 24 000 Hz. Clé de la voix, sinon variable de repli.",
        "AI-generated voice, not a human voice. OpenAI Realtime opens a WebSocket connection only when Albert speaks and sends only the current text to read: no microphone, no conversation history. 24,000 Hz PCM. Uses the saved voice key or the fallback environment variable.",
    )
}

pub struct Voice {
    pub(super) speaker: std::sync::Arc<crate::voice::Voice>,
    url: Entity<InputState>,
    model: Entity<InputState>,
    voice: Entity<InputState>,
    pub(super) key: Entity<InputState>,
    env: Entity<InputState>,
    rate: Entity<InputState>,
    /// Phrase d'essai : reste dans ce champ, jamais dans la configuration.
    sample: Entity<InputState>,
    pronunciations: Entity<InputState>,
    /// Mis en cache : lire le gestionnaire d'identifiants à chaque rendu serait inutile.
    key_stored: bool,
    /// Voix installées du moteur local choisi, relues à l'ouverture de la page.
    voices: Vec<String>,
    /// Voix de chaque moteur local, pour annoncer la voix réellement utilisée.
    installed: Vec<(&'static str, Vec<String>)>,
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.speaker.stop_preview();
    }
}

impl Voice {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            speaker: cx.global::<super::Speaker>().0.clone(),
            url: field(window, cx, "https://api.openai.com/v1", line, |s, v| {
                s.cfg.voice.api_base_url = v.trim().to_string();
                s.voice.key_stored = secrets::stored(s.cfg.voice.voice_secret()).is_some();
            }),
            model: field(window, cx, "gpt-4o-mini-tts", line, |s, v| s.cfg.voice.api_model = v.trim().to_string()),
            voice: field(window, cx, "alloy", line, |s, v| s.cfg.voice.api_voice = v.trim().to_string()),
            key: field_on(window, cx, tr("Coller la clé", "Paste the key"), |s| s.masked(true), |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    store_key(s, false, window, cx);
                }
            }),
            env: field(window, cx, "OPENAI_API_KEY", line, |s, v| s.cfg.voice.api_key_env = v.trim().to_string()),
            rate: field(window, cx, "24000", line, |s, v| num(v, &mut s.cfg.voice.api_sample_rate)),
            sample: field_on(window, cx, tr("Phrase par défaut", "Default sentence"), line, |_, _, _, _, _| {}),
            pronunciations: field(window, cx, "Albert = Albèr; GPU = gé pé u", lines, |s, v| s.cfg.voice.pronunciations = v.to_string()),
            key_stored: false,
            voices: Vec::new(),
            installed: Vec::new(),
        }
    }
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let v = s.cfg.voice.clone();
    let f = &s.voice;
    set(&f.url, v.api_base_url, window, cx);
    set(&f.model, v.api_model, window, cx);
    set(&f.voice, v.api_voice, window, cx);
    set(&f.env, v.api_key_env, window, cx);
    set(&f.rate, v.api_sample_rate.to_string(), window, cx);
    set(&f.pronunciations, v.pronunciations, window, cx);
    reload(s);
}

/// Relit les voix installées et l'état de la clé.
pub fn reload(s: &mut Settings) {
    s.voice.installed = crate::tts::ENGINES.map(|e| (e.0, crate::tts::voices(e.0))).to_vec();
    s.voice.voices = s.voice.installed.iter().find(|e| e.0 == s.cfg.voice.provider).map(|e| e.1.clone()).unwrap_or_default();
    s.voice.key_stored = secrets::stored(s.cfg.voice.voice_secret()).is_some();
}

/// Message d'erreur si le dictionnaire de prononciation est invalide.
pub(super) fn dictionary_error(text: &str) -> Option<&'static str> {
    (!crate::speech::pronunciation::validate(text)).then(|| tr(
        "Dictionnaire de prononciation invalide : au plus 64 entrées « mot = prononciation », 64 caractères par côté.",
        "Invalid pronunciation dictionary: at most 64 “word = pronunciation” entries, 64 characters per side.",
    ))
}

/// Dictionnaire local, appliqué par « Appliquer » ; « Tester » l'utilise déjà.
fn pronunciation(s: &Settings) -> Div {
    let error = dictionary_error(&s.cfg.voice.pronunciations);
    ui::section(
        tr("Prononciation", "Pronunciation"),
        Some(tr(
            "Moteurs locaux uniquement. Jusqu'à 64 entrées « mot = prononciation », 64 caractères par côté, une par ligne ou séparées par « ; ». « Tester » l'utilise tout de suite ; Albert l'utilise après « Appliquer ».",
            "Local engines only. Up to 64 “word = pronunciation” entries, 64 characters per side, one per line or separated by “;”. “Test” uses it at once; Albert uses it after “Apply”.",
        )),
    )
    .when_some(error, |d, e| d.child(ui::status(RED, e)))
    .child(ui::input_target(gpui_component::input::Input::new(&s.voice.pronunciations).font_family(FONT_MONO).text_size(px(TEXT_UI))))
}

/// Une phrase par moteur local.
fn about(engine: &str) -> &'static str {
    match engine {
        "piper" => tr("Très rapide et légère, timbre synthétique.", "Very fast and light, synthetic tone."),
        "kokoro" => tr("Plus naturelle ; voix françaises (ff_…) et anglaises (af_…, bf_…).", "More natural; French (ff_…) and English (af_…, bf_…) voices."),
        _ => tr("Naturelle, dix voix, en français comme en anglais.", "Natural, ten voices, in French and English."),
    }
}

/// Voix à garder après un changement de moteur : la courante si elle existe,
/// sinon la première de la langue active, sinon la première.
fn keep(engine: &str, current: &str, voices: &[String], lang: Language) -> Option<String> {
    if voices.iter().any(|v| v == current) { None } else { crate::tts::pick(engine, "", voices, lang).or_else(|| voices.first().cloned()) }
}

/// Remplit URL, modèle, voix, variable et, si imposée, fréquence d'un préréglage.
/// Ne touche ni au moteur actif, ni aux voix locales, ni aux vitesses.
/// Realtime garde une variable personnalisée déjà utilisée pour OpenAI.
fn preset(v: &mut VoiceCfg, (label, url, model, voice, env, rate): Preset) {
    let keep_env = matches!(label, REALTIME | "OpenRouter") && v.api_base_url == url && !v.api_key_env.trim().is_empty();
    v.api_base_url = url.into();
    v.api_model = model.into();
    v.api_voice = voice.into();
    if !keep_env {
        v.api_key_env = env.into();
    }
    if rate != 0 {
        v.api_sample_rate = rate;
    }
}

/// Realtime impose 24 000 Hz : garder le champ visible tant que ce n'est pas le cas,
/// sinon une fréquence saisie avant ce modèle reste bloquée et la voix ne démarre pas.
fn rate_visible(v: &VoiceCfg) -> bool {
    !v.is_realtime() || v.api_sample_rate != 24_000
}

/// Enregistre la clé saisie, ou l'efface. La valeur n'est jamais réaffichée.
fn store_key(s: &mut Settings, clear: bool, window: &mut Window, cx: &mut Context<Settings>) {
    let key = if clear { String::new() } else { s.voice.key.read(cx).value().trim().to_string() };
    if !clear && key.is_empty() {
        return;
    }
    let slot = s.cfg.voice.voice_secret();
    s.note = super::store_secret(slot, &key);
    s.voice.key_stored = secrets::stored(slot).is_some();
    set(&s.voice.key, "", window, cx);
}

fn delivery(v: &VoiceCfg, cx: &mut Context<Settings>) -> Div {
    let speed = v.speed_for(&v.provider);
    let about = if v.provider == "api" {
        tr(
            "À 1,00×, Albert omet la vitesse. Si le service HTTP refuse les paramètres, Albert réessaie une fois à vitesse standard.",
            "At 1.00×, Albert omits the speed. If the HTTP service rejects the parameters, Albert retries once at normal speed.",
        )
    } else {
        tr(
            "Débit mémorisé pour ce moteur, de 0,80× à 1,25×. Un clic change la vitesse de 0,05×.",
            "Rate saved for this engine, from 0.80× to 1.25×. Each click changes the speed by 0.05×.",
        )
    };
    let button = |id: &'static str, text: &'static str, step: i16| {
        ui::button(id, text, Kind::Secondary).on_click(cx.listener(move |this, _, _, cx| {
            this.cfg.voice.adjust_speed(step);
            cx.notify();
        }))
    };
    let controls = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(button("speed-down", "−", -5))
        .child(ui::mono({
            let x = format!("{speed:.2}×");
            tr(&x.replace('.', ","), &x).to_string()
        }))
        .child(button("speed-up", "+", 5))
        .child(ui::button("speed-reset", tr("Par défaut", "Default"), Kind::Secondary).on_click(cx.listener(|this, _, _, cx| {
            let v = &mut this.cfg.voice;
            v.speed_percent.remove(&v.provider);
            cx.notify();
        })));
    div()
        .when(!(v.provider == "api" && v.heygen_turbo()), |d| d.child(ui::setting_row(tr("Vitesse de parole", "Speech speed"), about, controls)))
        .child(ui::setting_row(
            tr("Phrasé naturel", "Natural phrasing"),
            tr(
                "Garde les phrases ensemble pour préserver l’intonation. Le premier mot peut arriver un peu plus tard.",
                "Keeps sentences together to preserve intonation. The first word can come a little later.",
            ),
            ui::toggle("natural-phrasing", v.natural_phrasing, false, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.voice.natural_phrasing = *checked;
                    cx.notify();
                },
            )),
        ))
        .children(announcements(v, cx))
}

/// Annonces vocales : trois interrupteurs indépendants, pris en compte par Appliquer.
fn announcements(v: &VoiceCfg, cx: &mut Context<Settings>) -> [Div; 3] {
    fn row(id: &'static str, (title, about): (&'static str, &'static str), on: bool,
        apply: fn(&mut VoiceCfg, bool), cx: &mut Context<Settings>) -> Div {
        ui::setting_row(title, about, ui::toggle(id, on, false, cx.listener(move |this, checked: &bool, _, cx| {
            apply(&mut this.cfg.voice, *checked);
            cx.notify();
        })))
    }
    [
        row("thinking-phrases", (tr("Annoncer la réflexion", "Announce thinking"), tr(
            "Désactivé par défaut. Albert dit une phrase courte, comme « Je regarde ça. », quand il commence à réfléchir. La réflexion ne l’attend pas.",
            "Off by default. Albert says a short phrase, such as “Let me check.”, when he starts thinking. Thinking does not wait for it.",
        )), v.thinking_phrases, |v, on| v.thinking_phrases = on, cx),
        row("model-progress", (tr("Lire les points d’avancement", "Speak progress updates"), tr(
            "Désactivé par défaut. Pendant les outils, Albert lit les courts messages publics du modèle, s’il en écrit. Jamais la réflexion cachée. Une voix en ligne reçoit ces phrases. La mission ne les attend pas.",
            "Off by default. During tool use, Albert reads the model’s short public messages, if it writes any. Never hidden reasoning. An online voice receives these phrases. The task does not wait for them.",
        )), v.model_progress, |v, on| v.model_progress = on, cx),
        row("tool-progress", (tr("Annoncer l’activité des outils", "Announce tool activity"), tr(
            "Désactivé par défaut. Quand Albert utilise vraiment un outil, le HUD et la voix en donnent une description générique, comme « Je consulte les fichiers. », sans ses arguments. Repli si le modèle ne commente pas. Fonctionne aussi seul. La mission ne l’attend pas.",
            "Off by default. When Albert actually uses a tool, the HUD and the voice give a generic description of it, such as “I’m checking the files.”, without its arguments. Fallback if the model does not comment. Also works on its own. The task does not wait for it.",
        )), v.tool_progress, |v, on| v.tool_progress = on, cx),
    ]
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let current = s.cfg.voice.provider.as_str();
    let options = crate::tts::ENGINES.iter().copied().chain([("api", tr("Service en ligne", "Online service"))]);
    let engine = ui::segmented(options.map(|(value, text)| {
        ui::segment(SharedString::from(format!("engine-{value}")), text, current == value).on_click(cx.listener(move |this, _, _, cx| {
            this.voice.speaker.stop_preview();
            this.cfg.voice.provider = value.to_string();
            reload(this);
            if let Some(v) = keep(value, &this.cfg.voice.voice, &this.voice.voices, language()) {
                this.cfg.voice.voice = v;
            }
            cx.notify();
        }))
    }));
    div()
        .child(ui::page_title(tr("Voix", "Voice"), tr("Moteur · débit · phrasé · voix", "Engine · rate · phrasing · voice")))
        .child(ui::section(tr("Moteur", "Engine"), None).child(engine.w_full().flex_wrap()))
        .child(delivery(&s.cfg.voice, cx))
        .child(pronunciation(s))
        .child(if current == "api" { render_api(s, cx) } else { render_local(s, cx) })
}

/// Voix réellement utilisée dans la langue active, si elle diffère du choix
/// enregistré ; `true` : lecture avec accent.
fn language_note(engine: &str, chosen: &str, installed: &[(&'static str, Vec<String>)], lang: Language) -> Option<(bool, String)> {
    let (used_engine, used, warning) = crate::tts::choose(engine, chosen, installed, lang)?;
    let saved = installed.iter().any(|(e, voices)| *e == engine && voices.iter().any(|v| v == chosen));
    let (from, to) = (crate::tts::engine_name(engine), crate::tts::engine_name(used_engine));
    match warning {
        Some(warning) => Some((true, warning)),
        None if used_engine != engine => Some((false, match lang {
            Language::Fr => format!("Aucune voix {from} française installée : Albert parle avec {to} {used}."),
            Language::En => format!("No English {from} voice installed: Albert speaks with {to} {used}."),
        })),
        None if used != chosen && saved => Some((false, match lang {
            Language::Fr => format!("Français actif : Albert parle avec {used}. {chosen} reste choisie pour l'autre langue."),
            Language::En => format!("English active: Albert speaks with {used}. {chosen} stays selected for the other language."),
        })),
        None => None,
    }
}

fn render_local(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let voices = &s.voice.voices;
    let status = s.voice.speaker.preview_status();
    let (engine, lang) = (s.cfg.voice.provider.as_str(), language());
    let note = language_note(engine, &s.cfg.voice.voice, &s.voice.installed, lang);
    let foreign = |name: &str| !crate::tts::speaks(engine, name, lang);
    ui::section(tr("Voix", "Voice"), Some(about(&s.cfg.voice.provider)))
        .when_some(status.as_ref().err(), |d, err| d.child(ui::status(RED, err.clone())))
        .when_some(note, |d, (missing, text)| d.child(if missing { ui::status(AMBER, text) } else { ui::help(text) }))
        .when(voices.iter().any(|v| foreign(v)), |d| {
            d.child(ui::help(tr(
                "Tester une voix marquée « autre langue » permet de comparer les accents ; en conversation, Albert peut utiliser une autre voix.",
                "Testing a voice marked “other language” lets you compare accents; in conversation, Albert may use another voice.",
            )))
        })
        .when(!voices.is_empty(), |d| {
            d.child(
                ui::block(tr("Phrase d'essai", "Test sentence"))
                    .child(input(&s.voice.sample, false))
                    .child(ui::help(tr(
                        "Facultative. Jamais enregistrée ni envoyée ; vide : phrase par défaut.",
                        "Optional. Never saved or sent; empty: default sentence.",
                    ))),
            )
        })
        .child(
        ui::choices()
            .when(voices.is_empty(), |d| {
                d.child(
                    div().flex().items_center().gap(px(12.)).child(ui::status(AMBER, tr("Aucune voix installée", "No voice installed"))).child(
                        ui::button("v-install", tr("Aller à l'installation", "Go to Installation"), Kind::Secondary).on_click(cx.listener(|this, _, window, cx| {
                            go(this, Page::Install, window);
                            cx.notify();
                        })),
                    ),
                )
            })
            .children(voices.iter().map(|name| {
                let pick = name.clone();
                let test = name.clone();
                let active = matches!(&status, Ok(Some((engine, voice))) if engine == &s.cfg.voice.provider && voice == name);
                // Deux cibles sœurs : tester une voix ne la sélectionne jamais.
                let row = ui::list_row(SharedString::from(format!("v-{name}")), *name == s.cfg.voice.voice)
                    .flex_1().min_w(px(0.))
                    .child(ui::mono(name.clone()).truncate())
                    .when(foreign(name), |d| d.child(ui::help(tr("autre langue", "other language")).flex_none()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cfg.voice.voice = pick.clone();
                        cx.notify();
                    }));
                let button = ui::button(
                    SharedString::from(format!("test-{name}")),
                    if active { tr("Arrêter", "Stop") } else { tr("Tester", "Test") },
                    Kind::Secondary,
                )
                .w(px(90.)).h(px(28.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if active {
                        this.voice.speaker.stop_preview();
                    } else {
                        let sample = this.voice.sample.read(cx).value();
                        this.voice.speaker.preview_text(&this.cfg.voice, &test, sample.trim());
                    }
                    cx.notify();
                }));
                div().flex().items_center().gap(px(12.)).child(row).child(button)
            })),
    )
}

fn render_api(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let f = &s.voice;
    let presets = div().flex().flex_wrap().gap(px(6.)).children(PRESETS.iter().map(|&p| {
        ui::button(SharedString::from(format!("vp-{}", p.0)), if p.0 == "Serveur local" { tr(p.0, "Local server") } else { p.0 }, Kind::Secondary)
            .h(px(28.))
            .px(px(10.))
            .text_size(px(TEXT_META))
            .on_click(cx.listener(move |this, _, window, cx| {
                preset(&mut this.cfg.voice, p);
                let (v, f) = (this.cfg.voice.clone(), &this.voice);
                set(&f.url, v.api_base_url, window, cx);
                set(&f.model, v.api_model, window, cx);
                set(&f.voice, v.api_voice, window, cx);
                set(&f.env, v.api_key_env, window, cx);
                set(&f.rate, v.api_sample_rate.to_string(), window, cx);
                cx.notify();
            }))
    }));
    ui::section(
        tr("Service en ligne", "Online service"),
        Some(tr(
            "Service compatible OpenAI /audio/speech ou OpenAI Realtime Mini. Le service reçoit les phrases à lire, notes de projet comprises, sans confirmation.",
            "OpenAI-compatible /audio/speech service or OpenAI Realtime Mini. The service receives text to read, including project notes, without further approval.",
        )),
    )
    .gap(px(18.))
    .child(ui::block(tr("Préréglages", "Presets")).child(presets))
    .when(s.cfg.voice.heygen_turbo(), |d| d.child(ui::help(tr(
        "HeyGen Voice Turbo · PCM mono 44 100 Hz, vitesse fixe. Enregistre une clé OpenRouter pour la voix ou définis OPENROUTER_API_KEY.",
        "HeyGen Voice Turbo · 44,100 Hz mono PCM, fixed speed. Save an OpenRouter voice key or set OPENROUTER_API_KEY.",
    ))))
    .when(s.cfg.voice.is_realtime(), |d| d.child(ui::status(AMBER, realtime_note())))
    .child(ui::base_url(input(&f.url, true)))
    .child(
        div()
            .flex()
            .gap(px(12.))
            .child(ui::block(tr("Modèle", "Model")).flex_1().child(input(&f.model, true)))
            .child(ui::block(tr("Voix", "Voice")).flex_1().child(input(&f.voice, true))),
    )
    .child(super::key_block(cx, &f.key, f.key_stored, "vk", store_key))
    .child(
        ui::block(tr("Variable d'environnement de repli", "Fallback environment variable"))
            .child(input(&f.env, true))
            .child(ui::help(tr("Lue seulement si aucune clé n'est enregistrée. Vide : sans clé.", "Read only if no key is saved. Empty: no key."))),
    )
    .when(rate_visible(&s.cfg.voice), |d| d.child(
        ui::block(tr("Fréquence d'échantillonnage", "Sample rate"))
            .child(number(&f.rate, "Hz"))
            .child(ui::help(tr("Fréquence du son renvoyé par le service. OpenAI : 24000.", "Sample rate of the audio returned by the service. OpenAI: 24000."))),
    ))
}

#[cfg(test)]
mod tests {
    use super::{dictionary_error, keep, language_note, preset, rate_visible, PRESETS, REALTIME};
    use crate::i18n::Language;
    use crate::config::{Config, VoiceCfg, REALTIME_MINI};

    #[test]
    fn realtime_preset_is_optional_and_keeps_other_settings() {
        // Configuration synthétique : aucune clé réelle, aucun fichier personnel.
        let text = "[voice]\nprovider = \"kokoro\"\nvoice = \"ff_siwis\"\napi_sample_rate = 22050\n\n[voice.speed_percent]\nkokoro = 110\n";
        let mut cfg = Config::parse(text).unwrap();
        let before = cfg.voice.clone();
        let realtime = PRESETS.into_iter().find(|p| p.0 == REALTIME).unwrap();
        preset(&mut cfg.voice, realtime);
        let v = &cfg.voice;
        assert!(v.is_realtime());
        assert_eq!(
            (v.api_base_url.as_str(), v.api_model.as_str(), v.api_voice.as_str(), v.api_key_env.as_str(), v.api_sample_rate),
            ("https://api.openai.com/v1", REALTIME_MINI, "cedar", "OPENAI_API_KEY", 24000)
        );
        // Jamais activé d'office : moteur, voix locale et vitesses inchangés.
        assert_eq!((v.provider.as_str(), v.voice.as_str()), ("kokoro", "ff_siwis"));
        assert_eq!(v.speed_percent, before.speed_percent);

        // Véritable sauvegarde dans un dossier jetable, hors du profil actif.
        let dir = std::env::temp_dir().join(format!("ab-voice-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("albertbot.toml");
        let mut selected = cfg.clone();
        selected.voice.provider = "api".into();
        selected.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().unwrap().voice, selected.voice);
        std::fs::remove_dir_all(&dir).unwrap();
        let saved = toml::to_string_pretty(&cfg).unwrap();
        let voice = toml::to_string(&cfg.voice).unwrap();
        let keys: Vec<&str> = voice.lines().filter_map(|l| l.split_once('=')).map(|(k, _)| k.trim()).collect();
        assert!(keys.iter().all(|k| !matches!(*k, "api_key" | "key" | "secret" | "token")), "{voice}");
        assert!(!voice.contains("sk-") && !voice.contains("Bearer"), "{voice}");
        let back = Config::parse(&saved).unwrap();
        assert_eq!(back.voice, cfg.voice);
        assert!(back.voice.is_realtime());

        // Retour au préréglage OpenAI classique.
        let mut v = back.voice.clone();
        preset(&mut v, PRESETS[0]);
        assert!(!v.is_realtime());
        assert_eq!((v.api_model.as_str(), v.api_voice.as_str(), v.provider.as_str()), ("gpt-4o-mini-tts", "alloy", "kokoro"));

        // Les défauts ne changent pas.
        let d = VoiceCfg::default();
        assert!(!d.is_realtime());
        assert_eq!((d.provider.as_str(), d.api_model.as_str(), d.api_voice.as_str()), ("piper", "gpt-4o-mini-tts", "alloy"));
    }

    #[test]
    fn realtime_detection_and_custom_openai_env() {
        for (model, realtime) in [(REALTIME_MINI, true), ("gpt-realtime-mini", true), ("gpt-4o-mini-tts", false), ("kokoro", false)] {
            let v = VoiceCfg { api_model: model.into(), ..VoiceCfg::default() };
            assert_eq!(v.is_realtime(), realtime, "{model}");
        }
        let realtime = PRESETS.into_iter().find(|p| p.0 == REALTIME).unwrap();
        let mut v = VoiceCfg { api_key_env: "MY_OPENAI_KEY".into(), ..VoiceCfg::default() };
        preset(&mut v, realtime);
        assert_eq!(v.api_key_env, "MY_OPENAI_KEY");
        let mut v = VoiceCfg { api_base_url: "http://127.0.0.1:8880/v1".into(), api_key_env: "LOCAL_KEY".into(), ..VoiceCfg::default() };
        preset(&mut v, realtime);
        assert_eq!(v.api_key_env, "OPENAI_API_KEY");
        assert!(!super::realtime_note().is_empty());
    }

    #[test]
    fn typed_realtime_model_keeps_a_wrong_rate_editable() {
        let mut v = VoiceCfg { api_sample_rate: 22050, ..VoiceCfg::default() };
        assert!(rate_visible(&v));
        v.api_model = "gpt-realtime-mini".into();
        assert!(rate_visible(&v), "22050 Hz blocks Realtime: the field must stay visible");
        v.api_sample_rate = 24000;
        assert!(!rate_visible(&v));
    }

    #[test]
    fn switching_api_voice_keeps_other_fields_after_save() {
        // Brouillon synthétique, sans clé ; même transformation que le champ « Voix ».
        let text = "[voice]\nprovider = \"api\"\nvoice = \"ff_siwis\"\napi_base_url = \"http://127.0.0.1:8880/v1\"\napi_model = \"kokoro\"\napi_voice = \"ff_siwis\"\napi_key_env = \"\"\napi_sample_rate = 22050\npronunciations = \"GPU = gé pé u\"\n\n[voice.speed_percent]\napi = 110\n";
        let start = Config::parse(text).unwrap();
        let mut cfg = start.clone();
        for typed in [" af_heart ", "ff_siwis"] {
            cfg.voice.api_voice = typed.trim().to_string();
            let back = Config::parse(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
            assert_eq!(back.voice, cfg.voice);
            assert_eq!(VoiceCfg { api_voice: start.voice.api_voice.clone(), ..back.voice }, start.voice);
        }
        // Retour à la voix d'origine : Appliquer n'a rien à changer.
        assert_eq!(cfg.voice, start.voice);
    }

    #[test]
    fn openrouter_voice_preset_is_independent_and_round_trips() {
        let mut cfg = Config::default();
        let v = &mut cfg.voice;
        v.speed_percent.insert("api".into(), 115);
        let before = v.clone();
        preset(v, PRESETS.into_iter().find(|p| p.0 == "OpenRouter").unwrap());
        assert_eq!(v.provider, before.provider);
        assert_eq!(v.voice, before.voice);
        assert_eq!(v.speed_percent, before.speed_percent);
        assert_eq!(v.api_model, "heygen/heygen-voice-1-turbo:free");
        assert_eq!(v.api_voice, "nadine");
        assert_eq!(v.api_sample_rate, 44100);
        assert_eq!(v.api_key_env, "OPENROUTER_API_KEY");
        assert!(v.heygen_turbo());
        assert_eq!(v.voice_secret(), "voice-openrouter");
        assert_eq!(Config::parse(&toml::to_string_pretty(&cfg).unwrap()).unwrap().voice, cfg.voice);
        preset(&mut cfg.voice, PRESETS[1]);
        assert!(!cfg.voice.heygen_turbo());
        assert_eq!(cfg.voice.voice_secret(), "voice");
    }

    #[test]
    fn presets_fill_url_model_voice_and_env() {
        let mut v = VoiceCfg { api_sample_rate: 22050, ..VoiceCfg::default() };
        preset(&mut v, PRESETS[1]);
        assert_eq!(
            (v.api_base_url.as_str(), v.api_model.as_str(), v.api_voice.as_str(), v.api_key_env.as_str()),
            ("http://127.0.0.1:8880/v1", "kokoro", "ff_siwis", "")
        );
        assert_eq!(v.api_sample_rate, 22050);
        preset(&mut v, PRESETS[0]);
        assert_eq!(v.api_key_env, "OPENAI_API_KEY");
    }

    #[test]
    fn pronunciation_dictionary_is_checked_before_apply() {
        assert_eq!(dictionary_error(""), None);
        assert_eq!(dictionary_error("Albert = Albèr; GPU = gé pé u\nSQL = esse cu elle"), None);
        assert!(dictionary_error("sans signe égal").is_some());
        assert!(dictionary_error(&format!("{} = x", "a".repeat(65))).is_some());
        assert!(dictionary_error(&(0..65).map(|i| format!("m{i} = p")).collect::<Vec<_>>().join(";")).is_some());
    }

    #[test]
    fn engine_change_keeps_an_installed_voice() {
        let voices = vec!["a".to_string(), "b".to_string()];
        assert_eq!(keep("supertonic", "b", &voices, Language::Fr), None);
        assert_eq!(keep("supertonic", "x", &voices, Language::En).as_deref(), Some("a"));
        assert_eq!(keep("supertonic", "x", &[], Language::Fr), None);
        let kokoro = vec!["af_heart".to_string(), "ff_siwis".to_string()];
        assert_eq!(keep("kokoro", "F4", &kokoro, Language::Fr).as_deref(), Some("ff_siwis"));
        assert_eq!(keep("kokoro", "F4", &kokoro, Language::En).as_deref(), Some("af_heart"));
    }

    #[test]
    fn the_page_explains_the_voice_used_in_each_language() {
        let both = vec!["af_heart".to_string(), "ff_siwis".to_string()];
        let kokoro = [("kokoro", both.clone())];
        assert_eq!(language_note("kokoro", "ff_siwis", &kokoro, Language::Fr), None);
        for (lang, chosen, start) in
            [(Language::Fr, "af_heart", "Français actif : Albert parle avec ff_siwis."), (Language::En, "ff_siwis", "English active: Albert speaks with af_heart.")]
        {
            let (missing, text) = language_note("kokoro", chosen, &kokoro, lang).unwrap();
            assert!(!missing && text.starts_with(start), "{text}");
        }
        let (missing, text) = language_note("kokoro", "ff_siwis", &[("kokoro", both[1..].to_vec())], Language::En).unwrap();
        assert!(missing && text.contains("af_heart"));
        let mixed = [("piper", vec!["fr_FR-siwis-medium".to_string()]), ("kokoro", both[1..].to_vec())];
        let (missing, text) = language_note("kokoro", "ff_siwis", &mixed, Language::En).unwrap();
        assert!(missing, "{text}");
        let (missing, text) = language_note("piper", "fr_FR-siwis-medium", &[mixed[0].clone(), ("kokoro", both.clone())], Language::En).unwrap();
        assert!(!missing && text.contains("Kokoro af_heart"), "{text}");
        assert_eq!(language_note("piper", "x", &[("piper", Vec::new())], Language::Fr), None);
    }
}
