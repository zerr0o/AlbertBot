//! Page « Voix » : moteur local (Piper, Kokoro, Supertonic) ou service en ligne compatible OpenAI.
use super::pages::{num, number};
use super::ui::{self, Kind};
use super::{field, field_on, go, input, line, set, Page, Settings};
use crate::config::VoiceCfg;
use crate::secrets;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{switch::Switch, Sizable as _};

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
    key: Entity<InputState>,
    env: Entity<InputState>,
    rate: Entity<InputState>,
    /// Mis en cache : lire le gestionnaire d'identifiants à chaque rendu serait inutile.
    key_stored: bool,
    /// Voix installées du moteur local choisi, relues à l'ouverture de la page.
    voices: Vec<String>,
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
            key: field_on(window, cx, "Coller la clé", |s| s.masked(true), |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    store_key(s, false, window, cx);
                }
            }),
            env: field(window, cx, "OPENAI_API_KEY", line, |s, v| s.cfg.voice.api_key_env = v.trim().to_string()),
            rate: field(window, cx, "24000", line, |s, v| num(v, &mut s.cfg.voice.api_sample_rate)),
            key_stored: false,
            voices: Vec::new(),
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
    reload(s);
}

/// Relit les voix installées et l'état de la clé.
pub fn reload(s: &mut Settings) {
    s.voice.voices = crate::tts::voices(&s.cfg.voice.provider);
    s.voice.key_stored = secrets::stored(SECRET).is_some();
}

/// Une phrase par moteur local.
fn about(engine: &str) -> &'static str {
    match engine {
        "piper" => "Très rapide et légère, timbre synthétique.",
        "kokoro" => "Plus naturelle, une voix française.",
        _ => "Naturelle, dix voix.",
    }
}

/// Voix à garder après un changement de moteur : la courante si elle existe, sinon la première.
fn keep(current: &str, voices: &[String]) -> Option<String> {
    if voices.iter().any(|v| v == current) { None } else { voices.first().cloned() }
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
        "À 1,00×, aucun paramètre n'est envoyé. Les autres vitesses nécessitent un service compatible avec speed."
    } else {
        "Débit mémorisé pour ce moteur, de 0,80× à 1,25×. Un clic change la vitesse de 0,05×."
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
        .child(ui::mono(format!("{speed:.2}×").replace('.', ",")))
        .child(button("speed-up", "+", 5))
        .child(ui::button("speed-reset", "Par défaut", Kind::Secondary).on_click(cx.listener(|this, _, _, cx| {
            let v = &mut this.cfg.voice;
            v.speed_percent.remove(&v.provider);
            cx.notify();
        })));
    div()
        .child(ui::setting_row("Vitesse de parole", about, controls))
        .child(ui::setting_row(
            "Phrasé naturel",
            "Garde les phrases ensemble pour préserver l’intonation. Le premier mot peut arriver un peu plus tard.",
            Switch::new("natural-phrasing").small().checked(v.natural_phrasing).on_click(cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.voice.natural_phrasing = *checked;
                    cx.notify();
                },
            )),
        ))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let current = s.cfg.voice.provider.as_str();
    let options = crate::tts::ENGINES.iter().copied().chain([("api", "Service en ligne")]);
    let engine = ui::segmented(options.map(|(value, text)| {
        ui::segment(SharedString::from(format!("engine-{value}")), text, current == value).on_click(cx.listener(move |this, _, _, cx| {
            this.voice.speaker.stop_preview();
            this.cfg.voice.provider = value.to_string();
            reload(this);
            if let Some(v) = keep(&this.cfg.voice.voice, &this.voice.voices) {
                this.cfg.voice.voice = v;
            }
            cx.notify();
        }))
    }));
    div()
        .child(ui::page_title("Voix", "Moteur · débit · phrasé · voix"))
        .child(ui::section("Moteur", None).child(engine.w_full().flex_wrap()))
        .child(delivery(&s.cfg.voice, cx))
        .child(if current == "api" { render_api(s, cx) } else { render_local(s, cx) })
}

fn render_local(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let voices = &s.voice.voices;
    let status = s.voice.speaker.preview_status();
    ui::section("Voix", Some(about(&s.cfg.voice.provider)))
        .when_some(status.as_ref().err(), |d, err| d.child(ui::status(RED, err.clone())))
        .child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .when(voices.is_empty(), |d| {
                d.child(
                    div().flex().items_center().gap(px(12.)).child(ui::status(AMBER, "Aucune voix installée")).child(
                        ui::button("v-install", "Aller à l'installation", Kind::Secondary).on_click(cx.listener(|this, _, _, cx| {
                            go(this, Page::Install);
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cfg.voice.voice = pick.clone();
                        cx.notify();
                    }));
                let button = ui::button(
                    SharedString::from(format!("test-{name}")),
                    if active { "Arrêter" } else { "Tester" },
                    if active { Kind::Primary } else { Kind::Secondary },
                )
                .w(px(90.)).h(px(28.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if active {
                        this.voice.speaker.stop_preview();
                    } else {
                        this.voice.speaker.preview(&this.cfg.voice, &test);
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
        ui::button(SharedString::from(format!("vp-{}", p.0)), p.0, Kind::Secondary)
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
        "Service en ligne",
        Some("Tout service compatible avec l'API OpenAI /audio/speech (réponse PCM 16 bits mono). Voix plus naturelles, avec un délai réseau à chaque phrase."),
    )
    .gap(px(18.))
    .child(ui::block("Préréglages").child(presets))
    .child(ui::block("URL de base").child(input(&f.url, true)))
    .child(
        div()
            .flex()
            .gap(px(12.))
            .child(ui::block("Modèle").flex_1().child(input(&f.model, true)))
            .child(ui::block("Voix").flex_1().child(input(&f.voice, true))),
    )
    .child(super::key_block(cx, &f.key, f.key_stored, "vk", store_key))
    .child(
        ui::block("Variable d'environnement de repli")
            .child(input(&f.env, true))
            .child(ui::help("Lue seulement si aucune clé n'est enregistrée. Vide : sans clé.")),
    )
    .child(
        ui::block("Fréquence d'échantillonnage")
            .child(number(&f.rate, "Hz"))
            .child(ui::help("Fréquence du son renvoyé par le service. OpenAI : 24000.")),
    )
}

#[cfg(test)]
mod tests {
    use super::{keep, preset, PRESETS};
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
    fn engine_change_keeps_an_installed_voice() {
        let voices = vec!["a".to_string(), "b".to_string()];
        assert_eq!(keep("b", &voices), None);
        assert_eq!(keep("x", &voices).as_deref(), Some("a"));
        assert_eq!(keep("x", &[]), None);
    }
}
