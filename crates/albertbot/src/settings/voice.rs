//! Page « Voix » : moteur local (Piper, Kokoro, Supertonic) ou service en ligne compatible OpenAI.
use super::pages::{num, number};
use super::ui::{self, Kind};
use super::{field, field_on, go, input, line, set, Page, Settings};
use crate::config::VoiceCfg;
use crate::i18n::{language, tr, Language};
use crate::secrets;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

/// Entrée du gestionnaire d'identifiants qui porte la clé du service de voix.
const SECRET: &str = "voice";

/// Préréglages : libellé, URL de base, modèle, voix, variable d'environnement.
const PRESETS: [(&str, &str, &str, &str, &str); 2] = [
    ("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini-tts", "alloy", "OPENAI_API_KEY"),
    ("Serveur local", "http://127.0.0.1:8880/v1", "kokoro", "ff_siwis", ""),
];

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
            url: field(window, cx, "https://api.openai.com/v1", line, |s, v| s.cfg.voice.api_base_url = v.trim().to_string()),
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
    s.voice.key_stored = secrets::stored(SECRET).is_some();
}

fn lines(s: InputState) -> InputState {
    s.auto_grow(2, 8)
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

/// Remplit URL, modèle, voix et variable d'un préréglage.
fn preset(v: &mut VoiceCfg, (_, url, model, voice, env): (&str, &str, &str, &str, &str)) {
    v.api_base_url = url.into();
    v.api_model = model.into();
    v.api_voice = voice.into();
    v.api_key_env = env.into();
}

/// Enregistre la clé saisie, ou l'efface. La valeur n'est jamais réaffichée.
fn store_key(s: &mut Settings, clear: bool, window: &mut Window, cx: &mut Context<Settings>) {
    let key = if clear { String::new() } else { s.voice.key.read(cx).value().trim().to_string() };
    if !clear && key.is_empty() {
        return;
    }
    s.note = super::store_secret(SECRET, &key);
    s.voice.key_stored = secrets::stored(SECRET).is_some();
    set(&s.voice.key, "", window, cx);
}

fn delivery(v: &VoiceCfg, cx: &mut Context<Settings>) -> Div {
    let speed = v.speed_for(&v.provider);
    let about = if v.provider == "api" {
        tr(
            "À 1,00×, aucun paramètre n'est envoyé. Les autres vitesses nécessitent un service compatible avec speed.",
            "At 1.00×, no parameter is sent. Other speeds need a service that supports speed.",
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
        .child(ui::setting_row(tr("Vitesse de parole", "Speech speed"), about, controls))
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
        .child(thinking(v.thinking_phrases, cx))
}

/// Annonce de réflexion : interrupteur seul, pris en compte par Appliquer.
fn thinking(on: bool, cx: &mut Context<Settings>) -> Div {
    ui::setting_row(
        tr("Annoncer la réflexion", "Announce thinking"),
        tr(
            "Désactivé par défaut. Albert dit une phrase courte, comme « Je regarde ça. », quand il commence à réfléchir. La réflexion ne l’attend pas.",
            "Off by default. Albert says a short phrase, such as “Let me check.”, when he starts thinking. Thinking does not wait for it.",
        ),
        ui::toggle("thinking-phrases", on, false, cx.listener(|this, checked: &bool, _, cx| {
            this.cfg.voice.thinking_phrases = *checked;
            cx.notify();
        })),
    )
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
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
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
                cx.notify();
            }))
    }));
    ui::section(
        tr("Service en ligne", "Online service"),
        Some(tr(
            "Tout service compatible avec l'API OpenAI /audio/speech (réponse PCM 16 bits mono). Le service reçoit les phrases à lire, notes de projet comprises, sans confirmation.",
            "Any service compatible with the OpenAI /audio/speech API (16-bit mono PCM response). The service receives text to read, including project notes, without further approval.",
        )),
    )
    .gap(px(18.))
    .child(ui::block(tr("Préréglages", "Presets")).child(presets))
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
    .child(
        ui::block(tr("Fréquence d'échantillonnage", "Sample rate"))
            .child(number(&f.rate, "Hz"))
            .child(ui::help(tr("Fréquence du son renvoyé par le service. OpenAI : 24000.", "Sample rate of the audio returned by the service. OpenAI: 24000."))),
    )
}

#[cfg(test)]
mod tests {
    use super::{dictionary_error, keep, language_note, preset, PRESETS};
    use crate::i18n::Language;
    use crate::config::VoiceCfg;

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
