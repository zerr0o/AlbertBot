//! Page « Installation » : guide de démarrage et téléchargement des modèles.
use super::ui::{self, c, Kind};
use super::model::{self as brain, Proof};
use super::{go, Page, Settings};
use crate::config::Config;
use crate::i18n::tr;
use crate::models::{self, State};
use crate::theme::*;
use gpui::{prelude::*, *};

/// Taille lisible : Mo en dessous d'un Go, Go avec une décimale au-delà.
pub fn size(bytes: u64) -> String {
    if bytes < 1_000_000_000 {
        crate::tr_fmt!("{} Mo", "{} MB", (bytes + 500_000) / 1_000_000)
    } else {
        let gb = format!("{:.1}", bytes as f64 / 1e9);
        crate::tr_fmt!("{} Go", "{} GB", tr(&gb.replace('.', ","), &gb))
    }
}

pub fn percent(done: u64, total: u64) -> u64 {
    if total == 0 { 0 } else { (done * 100 / total).min(100) }
}

/// État des quatre étapes : transcription, voix, modèle de langage, touches.
/// Valider le choix, sans prétendre avoir testé une réponse du fournisseur.
pub fn steps(cfg: &Config, transcription: bool, voice: bool, model: Proof) -> [bool; 4] {
    // Le raccourci par défaut suppose un bouton latéral. Ne pas le valider
    // d'office sur une souris standard. Échap est réservé à l'arrêt.
    let keyboard = cfg.keys.agent.iter().filter_map(|s| crate::keys::parse_chord(s))
        .any(|chord| chord.iter().all(|t| matches!(t, crate::keys::Trigger::Key(vk) if *vk != 0x1B)));
    [transcription, voice, matches!(model, Proof::Unverified | Proof::Listed), keyboard]
}

/// La présence des fichiers ne prouve ni le fonctionnement du moteur ni l'écoute.
fn voice_note(online: bool, name: Option<&str>, accent: bool) -> (u32, String) {
    if online {
        return (AMBER, tr("Service en ligne · non vérifié", "Online service · not verified").into());
    }
    match name {
        None => (AMBER, tr("Aucune voix locale complète", "No complete local voice").into()),
        Some(name) if accent => (AMBER, crate::tr_fmt!("{name} · autre langue", "{name} · different language")),
        Some(name) => (MUTED, crate::tr_fmt!("{name} · à écouter", "{name} · listen to check")),
    }
}

const KOKORO_FIRST: [&str; 2] = ["parakeet-int8", "kokoro"];

#[derive(Clone, Copy)]
enum Action { Open(Page), Download(&'static str), Test, Stop }

fn step(cx: &mut Context<Settings>, n: usize, title: &'static str, done: bool, note: Option<(u32, String)>, action: (&'static str, Action)) -> Div {
    let (label, action) = action;
    let dot = match &note {
        Some((color, _)) => *color,
        _ if done => GREEN,
        _ => FAINT,
    };
    div()
        .min_h(px(ROW_H))
        .py(px(4.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().w(px(14.)).text_size(px(TEXT_META)).text_color(c(FAINT)).child(n.to_string()))
        .child(ui::dot(dot))
        .child(div().text_color(c(if done { MUTED } else { TEXT })).child(title))
        .child(div().flex_1().min_w(px(0.)).text_size(px(TEXT_META)).line_height(px(16.)).when_some(note, |d, (color, word)| d.text_color(c(color)).child(word)))
        // Les téléchargements faits n'ont plus de bouton ; les pages restent accessibles.
        .when(!done || !matches!(action, Action::Download(_)), |d| {
            d.child(ui::button(("step", n), label, Kind::Secondary).h(px(28.)).px(px(10.)).text_size(px(TEXT_META)).on_click(
                cx.listener(move |this, e: &ClickEvent, window, cx| {
                    if e.click_count() != 1 { return; }
                    match action {
                        Action::Open(p) => go(this, p, window),
                        Action::Download(id) => models::download(id),
                        Action::Stop => this.voice.speaker.stop_preview(),
                        Action::Test => {
                            let mut cfg = this.cfg.voice.clone();
                            if let Some((engine, name, _)) = crate::tts::local_choice(&cfg, this.cfg.language) {
                                cfg.provider = engine.into();
                                this.voice.speaker.preview(&cfg, &name);
                            }
                        }
                    }
                    cx.notify();
                }),
            ))
        })
}

/// Mention d'un lot : la transcription conseillée tant qu'aucune n'est installée,
/// ou si seule l'ancienne version complète de Parakeet est là. Whisper installé
/// suffit : rien n'est alors réclamé.
fn badge(p: &models::Pack, installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    if !p.required || installed(p.id) {
        return None;
    }
    let any = models::PACKS.iter().any(|q| q.transcription && installed(q.id));
    if !any {
        Some(tr("Indispensable", "Required"))
    } else if installed("parakeet") && !models::auto_order(crate::cuda::available()).iter().any(|id| id.starts_with("whisper-") && installed(id)) {
        Some(tr("Recommandé · 1,7 Go de mémoire en moins", "Recommended · 1.7 GB less memory"))
    } else {
        None
    }
}

fn pack_row(cx: &mut Context<Settings>, p: &'static models::Pack) -> Div {
    let state = models::state(p.id);
    let id = SharedString::from(format!("pk-{}", p.id));
    let download = |label: &'static str| {
        ui::button(id.clone(), label, Kind::Secondary).on_click(cx.listener(move |_, _, _, cx| {
            models::download(p.id);
            cx.notify();
        }))
    };
    let side = match &state {
        State::Missing => div().child(download(tr("Télécharger", "Download"))),
        State::Installed => div().flex().items_center().gap(px(8.))
            .child(ui::status(GREEN, tr("Installé", "Installed")))
            .child(download(tr("Vérifier et réparer", "Verify and repair"))),
        State::Downloading(..) => div().child(ui::status(BLUE, tr("Téléchargement", "Downloading"))),
        State::Failed(_) => div().child(download(tr("Réessayer", "Retry"))),
    };
    let detail = match state {
        State::Downloading(done, total) => {
            let pc = percent(done, total);
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .h(px(3.))
                            .rounded_full()
                            .bg(c(LINE))
                            .child(div().h_full().w(relative(pc as f32 / 100.)).rounded_full().bg(c(ACCENT))),
                    )
                    .child(ui::help(crate::tr_fmt!("{pc} % · {} sur {}", "{pc}% · {} of {}", size(done), size(total)))),
            )
        }
        State::Failed(e) => Some(div().text_size(px(TEXT_META)).text_color(c(RED)).child(e)),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .py(px(14.))
        .border_t_1()
        .border_color(c(LINE))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(24.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.)).flex_wrap()
                                .child(ui::label(tr(p.name, p.name_en)))
                                .when(p.transcription, |d| d.child(ui::mono(models::hardware(p.id)).text_color(c(MUTED))))
                                .child(ui::mono(size(p.size())).text_color(c(FAINT)))
                                .when_some(badge(p, models::installed), |d, word| {
                                    d.child(div().text_size(px(TEXT_META)).text_color(c(AMBER)).child(word))
                                }),
                        )
                        .child(ui::help(tr(p.about, p.about_en))),
                )
                .child(div().flex_none().child(side)),
        )
        .children(detail)
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let online = s.cfg.voice.provider == "api";
    let local = crate::tts::local_choice(&s.cfg.voice, s.cfg.language);
    let preview = s.voice.speaker.preview_status();
    let accent = local.as_ref().is_some_and(|(_, _, warning)| warning.is_some());
    let note = voice_note(online, local.as_ref().map(|(_, name, _)| name.as_str()), accent);
    let speak = if online {
        (tr("Ouvrir Voix", "Open Voice"), Action::Open(Page::Voice))
    } else if matches!(&preview, Ok(Some(_))) {
        (tr("Arrêter", "Stop"), Action::Stop)
    } else if local.is_some() {
        (tr("Tester", "Test"), Action::Test)
    } else {
        (tr("Télécharger Kokoro", "Download Kokoro"), Action::Download(KOKORO_FIRST[1]))
    };
    let proof = brain::proof(s);
    let (color, word) = brain::proof_text(proof);
    let voice_files = local.is_some() && !accent && preview.is_ok();
    let selected = models::transcription_pack(&s.cfg.audio.transcription).ok();
    let load = selected.and_then(|p| crate::stt::status(p.id));
    let done = steps(&s.cfg, selected.is_some() && load != Some(crate::stt::Load::Failed), voice_files, proof);
    let engine = selected.map(|p| super::transcription::description(p, load));
    let choose = if selected.is_some() || models::transcription_installed() {
        (tr("Choisir", "Choose"), Action::Open(Page::Transcription))
    } else {
        (tr("Télécharger", "Download"), Action::Download(KOKORO_FIRST[0]))
    };
    let shortcut_note = if done[3] {
        (MUTED, tr("Clavier configuré · à essayer", "Keyboard set · try it"))
    } else if s.cfg.keys.agent.iter().any(|s| crate::keys::parse_chord(s)
        .is_some_and(|c| c.iter().any(|t| matches!(t, crate::keys::Trigger::Button(_))))) {
        (AMBER, tr("Bouton de souris requis", "Mouse button required"))
    } else {
        (AMBER, tr("Choisissez un raccourci", "Choose a shortcut"))
    };
    let check = if proof == Proof::Missing || done[2] { tr("Ouvrir Modèle", "Open Model") } else { tr("Vérifier dans Modèle", "Check in Model") };
    let missing = !models::transcription_installed() || (!online && !models::installed("kokoro"));
    div()
        .child(ui::page_title("Installation", if crate::cuda::available() {
            tr("CUDA détecté · Parakeet sur CPU. Whisper demande le GPU NVIDIA, sans garantie d’accélération.",
               "CUDA detected · Parakeet runs on CPU. Whisper requests an NVIDIA GPU. Acceleration is not guaranteed.")
        } else {
            tr("CPU · Parakeet INT8 conseillé. Sans CUDA compatible, Whisper utilise le processeur et peut être lent.",
               "CPU · Parakeet INT8 recommended. Without compatible CUDA, Whisper runs on the CPU and may be slow.")
        }))
        .child(
            ui::section(tr("Bien démarrer", "Get started"), None)
                .gap(px(2.))
                .child(step(cx, 1, "Transcription", done[0], engine, choose))
                .child(step(cx, 2, tr("Voix", "Voice"), done[1], Some(note), speak))
                .when_some(preview.err().filter(|_| !online || s.voice.speaker.faults.failed()), |d, error| d.child(ui::status(RED, error)))
                .child(step(cx, 3, tr("Modèle de langage", "Language model"), done[2], Some((color, word.into())), (check, Action::Open(Page::Model))))
                .child(step(cx, 4, tr("Touche de parole", "Talk key"), done[3], Some((shortcut_note.0, shortcut_note.1.into())), (tr("Ouvrir Touches", "Open Shortcuts"), Action::Open(Page::Keys)))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .py(px(18.))
                .border_t_1()
                .border_color(c(LINE))
                .child(div().flex_1().child(ui::label(tr("Modèles", "Models"))))
                .when(missing, |d| {
                    d.child(ui::button("all", if online { tr("Installer la transcription", "Install transcription") } else { tr("Tout installer : transcription et Kokoro", "Install all: transcription and Kokoro") }, Kind::Primary).on_click(cx.listener(
                        move |_, _, _, cx| {
                            if !models::transcription_installed() {
                                models::download(KOKORO_FIRST[0]);
                            }
                            if !online && !models::installed("kokoro") { models::download(KOKORO_FIRST[1]); }
                            cx.notify();
                        },
                    )))
                }),
        )
        .children(models::PACKS.iter().map(|p| pack_row(cx, p)))
        .child(div().pt(px(18.)).border_t_1().border_color(c(LINE)).child(ui::help(tr(
            "Les modèles sont téléchargés depuis Hugging Face et rangés dans le dossier models, à côté d'AlbertBot. Un téléchargement interrompu reprend où il s'était arrêté. Le moteur de transcription se choisit page Transcription. Un modèle listé par le fournisseur n'est qu'une première vérification : la première réponse d'AlbertBot est le vrai test.",
            "Models are downloaded from Hugging Face and stored in the models folder, next to AlbertBot. An interrupted download resumes where it stopped. Choose the transcription engine on the Transcription page. A model listed by the provider is only a first check: AlbertBot's first answer is the real test.",
        ))))
}

#[cfg(test)]
mod tests {
    use super::{badge, percent, size, steps, voice_note};
    use crate::settings::model::Proof;
    use crate::config::{Config, Provider};
    use crate::models::pack;

    #[test]
    fn transcription_badge_follows_what_is_installed() {
        let int8 = pack("parakeet-int8").unwrap();
        assert_eq!(badge(int8, |_: &str| false), Some("Indispensable"));
        assert!(badge(int8, |id: &str| id == "parakeet").is_some_and(|w| w.starts_with("Recommandé")));
        assert_eq!(badge(int8, |id: &str| id == "whisper-large-v3"), None);
        assert_eq!(badge(int8, |id| matches!(id, "whisper-medium" | "parakeet")), None);
        assert_eq!(badge(int8, |_: &str| true), None);
        assert_eq!(badge(pack("whisper-large-v3").unwrap(), |_: &str| false), None);
        // Une variante Q5 installée suffit aussi.
        assert_eq!(badge(int8, |id| matches!(id, "whisper-large-v3-turbo-q5" | "parakeet")), None);
        assert_eq!(badge(int8, |id: &str| id == "whisper-large-v3-q5"), None);
        assert_eq!(badge(pack("whisper-large-v3-q5").unwrap(), |_: &str| false), None);
    }

    #[test]
    fn q5_variants_are_listed_for_installation() {
        let ids: Vec<&str> = crate::models::PACKS.iter().filter(|p| p.transcription).map(|p| p.id).collect();
        assert!(ids.contains(&"whisper-large-v3-q5") && ids.contains(&"whisper-large-v3-turbo-q5"));
        assert_eq!(size(pack("whisper-large-v3-q5").unwrap().size()), "1,1 Go");
        assert_eq!(size(pack("whisper-large-v3-turbo-q5").unwrap().size()), "574 Mo");
    }

    #[test]
    fn readable_size() {
        assert_eq!(size(63_221_984), "63 Mo");
        assert_eq!(size(999_400_000), "999 Mo");
        assert_eq!(size(2_552_487_649), "2,6 Go");
    }

    #[test]
    fn percent_is_bounded() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(300, 200), 100);
    }

    #[test]
    fn a_mouse_shortcut_does_not_prove_a_keyboard_is_configured() {
        let mut cfg = Config::default();
        let keyboard = |cfg: &Config| steps(cfg, true, true, Proof::Listed)[3];
        assert!(!keyboard(&cfg)); // La souris peut ne pas avoir de bouton latéral.
        for chord in ["Souris suivant+Ctrl gauche", "inconnue", "Ctrl gauche+inconnue", "Touche 27"] {
            cfg.keys.agent.push(chord.into());
            assert!(!keyboard(&cfg));
        }
        cfg.keys.agent.push("Ctrl droit+F8".into());
        assert!(keyboard(&cfg));
    }

    #[test]
    fn configured_provider_does_not_require_a_catalog_query() {
        use crate::i18n::Language;
        for language in [Language::Fr, Language::En] {
            let mut cfg = Config { language, ..Default::default() };
            cfg.brain.provider = "local".into();
            cfg.providers.insert("local".into(), Provider {
                base_url: "http://127.0.0.1:8080/v1".into(), model: "local-test".into(), ..Default::default()
            });
            crate::config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                assert!(steps(&cfg, true, true, Proof::Unverified)[2]);
                let (color, note) = super::brain::proof_text(Proof::Unverified);
                assert_eq!(color, crate::theme::MUTED);
                assert!(note.contains(if language == Language::Fr { "Configuré" } else { "Configured" }));
                for state in [Proof::Missing, Proof::Failed, Proof::Absent] {
                    assert!(!steps(&cfg, true, true, state)[2]);
                }
            });
        }
    }

    #[test]
    fn four_steps() {
        let mut cfg = Config::default();
        cfg.brain.provider = "p".into();
        cfg.keys.agent.clear();
        assert_eq!(steps(&cfg, false, false, Proof::Missing), [false; 4]);
        cfg.providers.insert("p".into(), Provider { model: "gpt".into(), ..Provider::default() });
        // Une erreur connue reste visible, contrairement à un contrôle non demandé.
        for p in [Proof::InvalidUrl, Proof::Absent, Proof::Failed] {
            assert!(!steps(&cfg, true, false, p)[2]);
        }
        cfg.keys.agent = vec!["F13".into()];
        assert_eq!(steps(&cfg, true, true, Proof::Listed), [true; 4]);
        assert_eq!(cfg.providers["p"].model, "gpt");
    }

    #[test]
    fn voice_note_distinguishes_local_missing_and_untested_service() {
        let local = voice_note(false, Some("af_heart"), false);
        assert!(local.1.contains("af_heart"));
        let missing = voice_note(false, None, false);
        let online = voice_note(true, None, false);
        assert_ne!(missing.1, online.1);
        for note in [online, missing, voice_note(false, Some("ff_siwis"), true)] {
            assert_eq!(note.0, crate::theme::AMBER);
            assert_ne!(note.0, local.0);
        }
    }
}
