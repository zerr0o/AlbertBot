//! Vérification volontaire des versions publiées sur GitHub Releases.
//! Le ZIP officiel est préparé uniquement sur clic, avant fermeture.
mod download;
mod install;
use super::ui::{self, c, Kind};
use super::{tokio, Settings};
use crate::i18n::tr;
use crate::theme::*;
use gpui::{prelude::*, *};
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as Atomic};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/zerr0o/AlbertBot/releases?per_page=20";
const PAGE: &str = "https://github.com/zerr0o/AlbertBot/releases/tag/";
const MAX_BODY: usize = 2 << 20;
/// Notes de version affichées : texte brut, bornées en caractères et en lignes.
const MAX_NOTES: usize = 2000;
const MAX_NOTE_LINES: usize = 30;
/// Délai avant la vérification au démarrage, pour ne pas ralentir le lancement.
const STARTUP_DELAY: Duration = Duration::from_secs(8);
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Message (français, anglais), traduit à l'affichage.
type Failure = (&'static str, &'static str);
const NETWORK: Failure = ("GitHub injoignable. Vérifiez la connexion puis réessayez.", "GitHub unreachable. Check the connection, then try again.");
const REFUSED: Failure = ("GitHub a refusé la demande (limite atteinte ?). Réessayez plus tard.", "GitHub refused the request (rate limit?). Try again later.");
const INVALID: Failure = ("Réponse de GitHub illisible ou trop grande.", "GitHub response unreadable or too large.");
const UNKNOWN: Failure = ("Version installée non reconnue : comparaison impossible.", "Installed version not recognized: cannot compare.");

#[derive(Default, Clone)]
pub enum Check {
    #[default]
    Idle,
    Running,
    Latest,
    Found(Update),
    /// Octets reçus (partagés avec le téléchargement) et taille attendue.
    Installing(Arc<AtomicU64>, u64),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    tag: String,
    beta: bool,
    asset: Option<download::Asset>,
    /// Notes de version en texte brut, sans lien actif (voir `notes`).
    notes: String,
}

impl Update {
    /// Page officielle seulement : l'étiquette ne contient que des chiffres,
    /// des lettres ASCII, des points et des tirets (voir `parse`).
    pub fn url(&self) -> String {
        format!("{PAGE}{}", self.tag)
    }
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: serde_json::Value,
    #[serde(default)]
    body: Option<String>,
}

/// Caractères de contrôle, de direction (bidi) et invisibles : jamais affichés.
fn hidden(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// Une ligne Markdown en texte brut : `[texte](url)` et `![alt](url)` gardent
/// seulement le texte ; titres et puces simplifiés ; caractères cachés retirés.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find('[') {
        let (before, after) = rest.split_at(i);
        let link = after[1..].split_once("](").and_then(|(text, tail)| tail.split_once(')').map(|(_, r)| (text, r)));
        match link {
            Some((text, r)) if !text.contains('[') => {
                out.push_str(before.strip_suffix('!').unwrap_or(before));
                out.push_str(text);
                rest = r;
            }
            _ => {
                out.push_str(before);
                out.push('[');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    let out: String = out.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|&c| !hidden(c)).collect();
    let t = out.trim();
    let t = t.trim_start_matches('#').trim_start();
    match t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        Some(item) => format!("• {}", item.trim_start()),
        None => t.to_string(),
    }
}

/// Corps GitHub (Markdown) réduit à du texte brut borné, lignes vides fusionnées.
fn notes(body: &str) -> String {
    let mut out = String::new();
    let (mut count, mut lines, mut blank, mut cut) = (0, 0, false, false);
    for line in body.lines().map(plain) {
        if line.is_empty() {
            blank = true;
            continue;
        }
        if lines >= MAX_NOTE_LINES { cut = true; break; }
        if !out.is_empty() {
            out.push('\n');
            if blank { out.push('\n'); }
        }
        blank = false;
        lines += 1;
        let room = MAX_NOTES.saturating_sub(count);
        let n = line.chars().count();
        if n > room {
            out.extend(line.chars().take(room));
            cut = true;
            break;
        }
        out.push_str(&line);
        count += n;
    }
    if cut { out.push('…'); }
    out
}

/// SemVer 2.0 sans métadonnées de build : `[v]X.Y.Z[-pré.version]`.
#[derive(Debug, PartialEq)]
struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

fn number(s: &str) -> Option<u64> {
    let ok = !s.is_empty() && s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if ok { s.parse().ok() } else { None }
}

fn parse(text: &str) -> Option<Version> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let mut parts = core.split('.').map(number);
    let core = [parts.next()??, parts.next()??, parts.next()??];
    if parts.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(pre) => pre.split('.').map(|id| {
            let alnum = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            let digits = id.bytes().all(|b| b.is_ascii_digit());
            (alnum && (!digits || number(id).is_some())).then(|| id.to_string())
        }).collect::<Option<_>>()?,
    };
    Some(Version { core, pre })
}

/// Priorité SemVer : une version stable passe avant ses préversions,
/// identifiants numériques comparés en nombres et avant les alphanumériques.
fn compare(a: &Version, b: &Version) -> Ordering {
    a.core.cmp(&b.core).then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.pre.iter().zip(&b.pre)
            .map(|(x, y)| match (number(x), number(y)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                _ => x.cmp(y),
            })
            .find(|o| o.is_ne())
            .unwrap_or_else(|| a.pre.len().cmp(&b.pre.len())),
    })
}

/// Version publiée la plus récente, strictement plus récente que `current`.
/// Brouillons ignorés. Une version stable ne propose jamais de préversion.
fn pick(current: &str, releases: &[Release]) -> Result<Option<Update>, Failure> {
    let now = parse(current).ok_or(UNKNOWN)?;
    let on_beta = !now.pre.is_empty();
    Ok(releases.iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = parse(&r.tag_name)?;
            let beta = r.prerelease || !v.pre.is_empty();
            (on_beta || !beta).then_some((v, beta, r))
        })
        .filter(|(v, ..)| compare(v, &now).is_gt())
        .max_by(|a, b| compare(&a.0, &b.0))
        .map(|(_, beta, r)| Update {
            tag: r.tag_name.clone(),
            beta,
            asset: download::asset(&serde_json::json!({"tag_name":r.tag_name,"assets":r.assets}), &r.tag_name),
            notes: notes(r.body.as_deref().unwrap_or_default()),
        }))
}

/// État affiché à partir du résultat d'une vérification.
fn outcome(result: Result<Option<Update>, Failure>) -> Check {
    match result {
        Ok(Some(update)) => Check::Found(update),
        Ok(None) => Check::Latest,
        Err(e) => Check::Failed(e),
    }
}

/// Dernier résultat de la vérification au démarrage, repris par la fenêtre
/// de réglages (ouverte avant ou après) tant qu'elle n'a rien vérifié elle-même.
static PUBLISHED: Mutex<Option<Check>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);

fn published() -> Option<Check> {
    PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Range le résultat et renvoie l'étiquette à signaler si une version plus récente existe.
fn publish(result: Result<Option<Update>, Failure>) -> Option<String> {
    let check = outcome(result);
    let tag = match &check { Check::Found(u) => Some(u.tag.clone()), _ => None };
    *PUBLISHED.lock().unwrap_or_else(|e| e.into_inner()) = Some(check);
    tag
}

/// Vérification au démarrage, une seule fois par processus, sans téléchargement
/// de l'archive. Appelée seulement si l'option est activée.
pub(super) fn startup() {
    if STARTED.swap(true, Atomic::SeqCst) { return; }
    tokio().spawn(async {
        tokio::time::sleep(STARTUP_DELAY).await;
        let result = fetch().await.and_then(|list| pick(CURRENT, &list));
        if let Some(tag) = publish(result) {
            crate::inbox::update_available(&tag);
        }
    });
}

/// Si la fenêtre n'a pas encore vérifié, elle reprend le résultat du démarrage.
fn adopt(s: &mut Settings) {
    if matches!(s.updates, Check::Idle) {
        if let Some(check) = published() { s.updates = check; }
    }
}

/// Fraction (0 à 1) et texte d'avancement, en Mo.
fn progress(done: u64, total: u64) -> (f32, String) {
    let done = done.min(total);
    let ratio = if total == 0 { 0. } else { done as f32 / total as f32 };
    let mb = |n: u64| n as f64 / 1_048_576.;
    (ratio, format!("{:.1} / {:.1} Mo · {} %", mb(done), mb(total), (ratio * 100.).floor() as u32))
}

fn progress_bar(ratio: f32) -> Div {
    div().w_full().h(px(6.)).rounded(px(3.)).bg(c(LINE)).overflow_hidden()
        .child(div().h_full().w(relative(ratio.clamp(0., 1.))).rounded(px(3.)).bg(c(ACCENT)))
}

fn decode(body: &[u8]) -> Result<Vec<Release>, Failure> {
    if body.len() > MAX_BODY { return Err(INVALID); }
    serde_json::from_slice(body).map_err(|_| INVALID)
}

/// Une seule requête anonyme vers l'API GitHub, sans redirection ni cookie.
async fn fetch() -> Result<Vec<Release>, Failure> {
    let http = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("AlbertBot/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| NETWORK)?;
    let mut resp = http.get(API)
        .header("Accept", "application/vnd.github+json")
        .send().await.map_err(|_| NETWORK)?;
    match resp.status().as_u16() {
        200 => {}
        403 | 429 => return Err(REFUSED),
        _ => return Err(INVALID),
    }
    if resp.content_length().is_some_and(|n| n > MAX_BODY as u64) {
        return Err(INVALID);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| NETWORK)? {
        if body.len() + chunk.len() > MAX_BODY { return Err(INVALID); }
        body.extend_from_slice(&chunk);
    }
    decode(&body)
}

fn check(s: &mut Settings, cx: &mut Context<Settings>) {
    if matches!(s.updates, Check::Running | Check::Installing(..)) { return; }
    s.updates = Check::Running;
    let job = tokio().spawn(fetch());
    cx.spawn(async move |this, cx| {
        let result = job.await.unwrap_or(Err(NETWORK)).and_then(|list| pick(CURRENT, &list));
        let _ = this.update(cx, |s, cx| {
            s.updates = outcome(result);
            cx.notify();
        });
    })
    .detach();
}

fn can_restart(s: &Settings) -> Result<(), Failure> {
    if s.dirty() {
        return Err(("Appliquez vos réglages avant l’installation.", "Apply your settings before installing."));
    }
    if crate::subagents::running() != 0 {
        return Err(("Attendez la fin des missions avant l’installation.", "Wait for missions to finish before installing."));
    }
    Ok(())
}

fn install(s: &mut Settings, cx: &mut Context<Settings>) {
    adopt(s);
    let Check::Found(update) = &s.updates else { return };
    let Some(asset) = update.asset.clone() else { return };
    if let Err(e) = can_restart(s) {
        s.updates = Check::Failed(e);
        cx.notify();
        return;
    }
    let done = Arc::new(AtomicU64::new(0));
    s.updates = Check::Installing(done.clone(), asset.size());
    cx.notify();
    let job = tokio().spawn(install::prepare(asset, done));
    cx.spawn(async move |this, cx| {
        let result = job.await.unwrap_or(Err(install::FAILED));
        let _ = this.update(cx, |s, cx| {
            match result.and_then(|ready| { can_restart(s)?; ready.commit() }) {
                Ok(()) => cx.quit(),
                Err(e) => { s.updates = Check::Failed(e); cx.notify(); }
            }
        });
    }).detach();
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let startup = published();
    let state = match (&s.updates, &startup) {
        (Check::Idle, Some(check)) => check,
        _ => &s.updates,
    };
    let running = matches!(state, Check::Running);
    let (color, word) = match state {
        Check::Idle => (FAINT, tr("Non vérifié", "Not checked").to_string()),
        Check::Running => (BLUE, tr("Vérification…", "Checking…").to_string()),
        Check::Installing(done, total) if done.load(Atomic::Relaxed) < *total => (BLUE, tr("Téléchargement avant redémarrage…", "Downloading before restart…").to_string()),
        Check::Installing(..) => (BLUE, tr("Vérification et préparation avant redémarrage…", "Verifying and preparing before restart…").to_string()),
        Check::Latest => (GREEN, tr("Aucune version plus récente", "No newer version").to_string()),
        Check::Found(u) if u.beta => (AMBER, crate::tr_fmt!("Préversion disponible : {}", "Pre-release available: {}", u.tag)),
        Check::Found(u) => (AMBER, crate::tr_fmt!("Version disponible : {}", "Version available: {}", u.tag)),
        Check::Failed((fr, en)) => (RED, tr(fr, en).to_string()),
    };
    let found = match state { Check::Found(u) => Some(u.url()), _ => None };
    let release_notes = match state { Check::Found(u) if !u.notes.is_empty() => Some(u.notes.clone()), _ => None };
    let download = match state { Check::Installing(done, total) => Some(progress(done.load(Atomic::Relaxed), *total)), _ => None };
    let available = matches!(state, Check::Found(u) if u.asset.is_some());
    let panel = ui::section(
        tr("Vérification", "Check for updates"),
        Some(tr(
            "La vérification ne télécharge pas l’archive. Fermez vos tâches avant de choisir Installer et redémarrer.",
            "Checking does not download the archive. Finish your work before choosing Install and restart.",
        )),
    )
    .child(
        div().flex().items_center().gap(px(8.)).flex_wrap()
            .child(div().flex_1().min_w(px(0.)).child(ui::mono(crate::tr_fmt!("Version installée : {CURRENT}", "Installed version: {CURRENT}")).text_color(c(MUTED))))
            .child(ui::button("update-check", if running { tr("Vérification…", "Checking…") } else { tr("Vérifier les mises à jour", "Check for updates") }, Kind::Secondary)
                .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                    if e.click_count() != 1 { return; }
                    check(this, cx);
                    cx.notify();
                })))
            .when_some(found.clone(), |d, url| {
                d.child(ui::button("update-open", tr("Ouvrir la page de la version", "Open the release page"), Kind::Secondary)
                    .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                        if e.click_count() == 1 { cx.open_url(&url); }
                    })))
            }),
    )
    .child(ui::status(color, word))
    .when_some(download, |d, (ratio, text)| d.child(
        div().flex().flex_col().gap(px(4.))
            .child(progress_bar(ratio))
            .child(ui::mono(text).text_color(c(MUTED))),
    ))
    .when_some(release_notes, |d, text| d.child(
        div().flex().flex_col().gap(px(2.))
            .child(ui::label(tr("Notes de version", "Release notes")))
            .children(text.lines().map(|line| div().min_h(px(8.)).text_color(c(MUTED)).child(line.to_string()))),
    ))
    .when(available, |d| d.child(ui::button("update-install", tr("Installer et redémarrer", "Install and restart"), Kind::Primary)
        .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
            if e.click_count() == 1 { install(s, cx); }
        }))))
    .when_some(found, |d, url| {
        d.child(ui::mono(url).text_color(c(MUTED)))
            .child(ui::help(tr(
                "Installation manuelle : quittez AlbertBot, téléchargez l'archive depuis cette page officielle, puis remplacez albertbot.exe et espeak-ng-data dans le dossier actuel. Gardez albertbot.toml et les dossiers models, skills, logs et travail : ils forment votre profil. Les clés API restent dans le gestionnaire d'identifiants Windows.",
                "Manual install: quit AlbertBot, download the archive from this official page, then replace albertbot.exe and espeak-ng-data in the current folder. Keep albertbot.toml and the models, skills, logs and travail folders: they are your profile. API keys stay in Windows Credential Manager.",
            )))
    });
    let auto = ui::section(tr("Au démarrage", "At startup"), None).child(ui::setting_row(
        tr("Démarrer avec Windows", "Start with Windows"),
        if s.startup.unavailable() {
            tr("Démarrage inaccessible ou déjà configuré pour une autre installation.",
               "Startup unavailable or already configured for another installation.")
        } else {
            tr("Lance AlbertBot à l’ouverture de votre session Windows. Cliquez sur Appliquer pour confirmer.",
               "Launch AlbertBot when you sign in to Windows. Click Apply to confirm.")
        },
        ui::toggle("windows-startup", s.startup.enabled, s.startup.unavailable(), cx.listener(|this, checked: &bool, _, cx| {
            this.startup.enabled = *checked;
            cx.notify();
        })),
    )).child(ui::setting_row(
        tr("Vérifier au démarrage", "Check at startup"),
        tr(
            "Interroge GitHub une fois après le lancement, sans rien télécharger. Signale une version plus récente. Prend effet après « Appliquer », au prochain démarrage.",
            "Queries GitHub once after launch, without downloading anything. Reports a newer version. Takes effect after \"Apply\", at next startup.",
        ),
        ui::toggle("update-startup", s.cfg.check_updates, false, cx.listener(|this, checked: &bool, _, cx| {
            this.cfg.check_updates = *checked;
            cx.notify();
        })),
    ));
    div()
        .child(ui::page_title(tr("Mises à jour", "Updates"), "GitHub Releases · zerr0o/AlbertBot"))
        .child(panel)
        .child(auto)
}

#[cfg(test)]
mod tests {
    use super::{compare, decode, notes, parse, pick, progress, publish, published, Check, Ordering, Release, CURRENT, INVALID, MAX_BODY, MAX_NOTES, MAX_NOTE_LINES, NETWORK, UNKNOWN};

    fn rel(tag: &str, draft: bool, prerelease: bool) -> Release {
        Release { tag_name: tag.into(), draft, prerelease, assets: serde_json::Value::Null, body: None }
    }

    fn tag(current: &str, list: &[Release]) -> Option<String> {
        pick(current, list).unwrap().map(|u| u.tag)
    }

    #[test]
    fn semver_order_follows_the_specification() {
        let chain = ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0", "1.0.1", "1.10.0", "v2.0.0"];
        for w in chain.windows(2) {
            assert_eq!(compare(&parse(w[0]).unwrap(), &parse(w[1]).unwrap()), Ordering::Less, "{} < {}", w[0], w[1]);
        }
        assert_eq!(compare(&parse("v1.0.0-beta.2").unwrap(), &parse("1.0.0-beta.2").unwrap()), Ordering::Equal);
    }

    #[test]
    fn unsafe_or_invalid_tags_are_rejected() {
        for t in ["", "1", "1.0", "1.0.0.0", "01.0.0", "1.0.0-", "1.0.0-beta..1", "1.0.0-beta.01", "1.0.0+build", "1.0.0-b/../x", "1.0.0-é", "latest", " 1.0.0", "1.0.0?x=1", "99999999999999999999.0.0"] {
            assert_eq!(parse(t), None, "{t:?}");
        }
        assert!(parse(CURRENT).is_some(), "version de Cargo : {CURRENT}");
    }

    #[test]
    fn beta_sees_newer_beta_and_stable_but_never_older() {
        let list = [rel("v1.0.0-beta.1", false, true), rel("v1.0.0-beta.3", false, true), rel("v0.9.0", false, false)];
        assert_eq!(tag("1.0.0-beta.2", &list).as_deref(), Some("v1.0.0-beta.3"));
        let list = [rel("v1.0.0-beta.3", false, true), rel("v1.0.0", false, false)];
        assert_eq!(tag("1.0.0-beta.2", &list).as_deref(), Some("v1.0.0"));
        assert_eq!(tag("1.0.0-beta.2", &[rel("v1.0.0-beta.2", false, true), rel("v1.0.0-beta.1", false, true)]), None);
    }

    #[test]
    fn stable_never_switches_to_beta_and_drafts_are_ignored() {
        let list = [rel("v1.1.0-beta.1", false, true), rel("v1.2.0", false, true), rel("v1.3.0", true, false), rel("v1.0.1", false, false)];
        assert_eq!(tag("1.0.0", &list).as_deref(), Some("v1.0.1"));
        assert_eq!(tag("1.0.1", &list), None);
        assert_eq!(tag("1.0.0-beta.2", &[rel("v1.3.0", true, false)]), None);
    }

    #[test]
    fn found_release_links_only_to_the_official_page() {
        let u = pick("1.0.0-beta.2", &[rel("v1.0.0", false, false), rel("../../evil", false, false)]).unwrap().unwrap();
        assert_eq!(u.url(), "https://github.com/zerr0o/AlbertBot/releases/tag/v1.0.0");
        assert!(!u.beta);
        assert_eq!(pick("dev", &[]), Err(UNKNOWN));
    }

    #[test]
    fn matching_zip_enables_install_after_decoding() {
        let payload = serde_json::json!([{"tag_name":"v1.0.0-beta.6", "draft":false, "prerelease":true,
            "assets":[{"name":"AlbertBot-v1.0.0-beta.6-Windows-x64.zip", "size":123,
                "state":"uploaded", "digest":format!("sha256:{}", "ab".repeat(32))}]}]);
        let list = decode(payload.to_string().as_bytes()).unwrap();
        assert!(pick("1.0.0-beta.5", &list).unwrap().unwrap().asset.is_some());
    }

    #[test]
    fn github_payload_is_decoded_with_a_size_limit() {
        let body = br#"[{"tag_name":"v1.0.0-beta.3","draft":false,"prerelease":true,"html_url":"https://example.com","assets":[{"browser_download_url":"https://example.com/x.exe"}]}]"#;
        let list = decode(body).unwrap();
        assert_eq!(tag("1.0.0-beta.2", &list).as_deref(), Some("v1.0.0-beta.3"));
        assert_eq!(decode(b"{}").err(), Some(INVALID));
        assert_eq!(decode(&vec![b' '; MAX_BODY + 1]).err(), Some(INVALID));
    }

    #[test]
    fn release_notes_are_bounded_plain_text_without_links() {
        let body = "## Nouveautés\r\n\r\n- Voir [la doc](https://evil.example/x) et ![logo](https://x/y.png)\r\n* puce\u{202E}inversée\u{200B}\r\n\r\n\r\n\u{1b}[31mrouge [crochet] (parenthèse)";
        assert_eq!(notes(body), "Nouveautés\n\n• Voir la doc et logo\n• puceinversée\n\n[31mrouge [crochet] (parenthèse)");
        assert!(!notes(body).contains("https://"));
        assert_eq!(notes(""), "");
        assert_eq!(notes("\n \n\t\n"), "");
        let long = "é".repeat(MAX_NOTES + 50);
        let cut = notes(&long);
        assert_eq!(cut.chars().count(), MAX_NOTES + 1);
        assert!(cut.ends_with('…'));
        let many = (0..100).map(|i| format!("ligne {i}")).collect::<Vec<_>>().join("\n");
        let cut = notes(&many);
        assert_eq!(cut.lines().count(), MAX_NOTE_LINES);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn found_release_carries_its_notes_from_the_github_body() {
        let payload = br#"[{"tag_name":"v9.0.0","draft":false,"prerelease":false,"body":"- [Correctif](https://x)"},
                           {"tag_name":"v8.0.0","draft":false,"prerelease":false,"body":null}]"#;
        let u = pick("1.0.0", &decode(payload).unwrap()).unwrap().unwrap();
        assert_eq!(u.notes, "• Correctif");
        let u = pick("1.0.0", &decode(br#"[{"tag_name":"v8.0.0","draft":false,"prerelease":false}]"#).unwrap()).unwrap().unwrap();
        assert_eq!(u.notes, "");
    }

    #[test]
    fn startup_result_is_published_and_reports_only_newer_versions() {
        // Seul test qui touche l'état partagé : simulation hors ligne.
        assert_eq!(publish(Err(NETWORK)), None);
        assert!(matches!(published(), Some(Check::Failed(e)) if e == NETWORK));
        assert_eq!(publish(Ok(None)), None);
        assert!(matches!(published(), Some(Check::Latest)));
        let found = pick("1.0.0", &[rel("v1.2.0", false, false)]).unwrap();
        assert_eq!(publish(Ok(found)).as_deref(), Some("v1.2.0"));
        assert!(matches!(published(), Some(Check::Found(u)) if u.tag == "v1.2.0"));
    }

    #[test]
    fn download_progress_is_clamped_and_readable() {
        assert_eq!(progress(0, 0), (0., "0.0 / 0.0 Mo · 0 %".to_string()));
        let (r, t) = progress(1_048_576, 4 * 1_048_576);
        assert_eq!(r, 0.25);
        assert_eq!(t, "1.0 / 4.0 Mo · 25 %");
        assert_eq!(progress(10, 5).0, 1.);
        assert_eq!(progress(4_194_303, 4_194_304).1, "4.0 / 4.0 Mo · 99 %");
    }
}
