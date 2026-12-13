//! Commandes vocales des surveillances de fichiers. Analyse locale seulement :
//! aucune lecture de fichier ici, `crate::inbox::watch::apply` exécute.
use super::projects::{after, request};
use super::tr;
use crate::inbox::watch::Command;

fn separator(c: char) -> bool { c.is_whitespace() || ",.;:!?…".contains(c) }

fn options(fr: &'static str, en: &'static str) -> impl Iterator<Item = &'static str> {
    tr(fr, en).split('|')
}

/// `after` retire aussi la ponctuation de tête : la restaurer si elle suit un espace (« .env »).
fn raw<'a>(whole: &'a str, rest: &'a str) -> &'a str {
    let prior = &whole[..whole.len() - rest.len()];
    let run_start = prior.trim_end_matches(separator).len();
    let run = &prior[run_start..];
    if !run.contains(char::is_whitespace) { return rest; }
    &whole[run_start + run.trim_end_matches(|c: char| !c.is_whitespace()).len()..]
}

fn after_raw<'a>(s: &'a str, phrase: &str) -> Option<&'a str> {
    after(s, phrase).map(|rest| raw(s, rest))
}

/// Retire une formule finale mot par mot, sans toucher au reste.
fn before_end<'a>(s: &'a str, phrase: &str) -> Option<&'a str> {
    let mut rest = s.trim_end_matches(separator);
    for word in phrase.split_whitespace().rev() {
        let (head, last) = rest.rsplit_once(char::is_whitespace).unwrap_or(("", rest));
        if last.to_lowercase() != word { return None; }
        rest = head.trim_end();
    }
    Some(rest)
}

fn id(tail: &str) -> Option<u64> {
    let tail = options("numéro|numero|n°|no", "number|no").find_map(|w| after(tail, w)).unwrap_or(tail);
    let token = tail.trim().trim_start_matches('#');
    match token.to_lowercase().as_str() {
        "un" | "une" | "one" => Some(1),
        t if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => t.parse().ok(),
        _ => None,
    }
}

fn list(s: &str) -> Option<Command> {
    options("liste mes surveillances|liste les surveillances|montre mes surveillances|affiche mes surveillances|quelles sont mes surveillances|mes surveillances",
            "list my watches|list watches|list the watches|show my watches|what are my watches|my watches")
        .any(|p| after(s, p) == Some("")).then_some(Command::List)
}

fn manage(s: &str) -> Option<Command> {
    let verbs = [
        (Command::Pause as fn(u64) -> Command, options("suspends|suspend|mets en pause|met en pause|pause", "pause|suspend")),
        (Command::Resume as fn(u64) -> Command, options("reprends|reprend|réactive|reactive|relance", "resume|unpause")),
        (Command::Remove as fn(u64) -> Command, options("supprime|efface|retire|enlève|enleve", "delete|remove|cancel")),
    ];
    for (make, words) in verbs {
        for verb in words {
            for noun in options("la surveillance|ma surveillance|surveillance", "the watch|my watch|watch") {
                if let Some(tail) = after(s, &format!("{verb} {noun}")) {
                    return Some(id(tail).map_or(Command::Help, make));
                }
            }
        }
    }
    None
}

/// « rapport point pdf » dicté devient « rapport.pdf ». Un nom déjà pointé reste intact.
fn spoken(name: &str) -> String {
    if !name.contains('.') {
        if let Some((head, ext)) = name.rsplit_once(' ') {
            if let Some((base, word)) = head.trim_end().rsplit_once(' ') {
                let base = base.trim_end();
                if word.to_lowercase() == tr("point", "dot") && !base.is_empty()
                    && (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return format!("{base}.{ext}");
                }
            }
        }
    }
    name.into()
}

fn simple(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && name.len() <= 255
        && !name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
}

fn add(tail: &str) -> Option<Command> {
    let keyed = options("le fichier|un fichier|fichier", "the file|a file|file").find_map(|w| after_raw(tail, w));
    let rest = keyed.unwrap_or(tail);
    for (change, verbs) in [
        (false, options("arrive|arrivera|apparaît|apparait|apparaîtra|est là|sera là|est créé|est cree|existe|est disponible",
                        "arrives|arrive|appears|shows up|is created|exists|is available|lands")),
        (true, options("change|changera|est modifié|est modifie|sera modifié|est mis à jour",
                       "changes|change|is modified|is changed|is updated|gets modified|gets updated|is edited")),
    ] {
        for verb in verbs {
            let Some(name) = before_end(rest, verb) else { continue };
            let file = spoken(name.trim_matches(|c: char| c.is_whitespace() || "«»“”\"‘’'".contains(c)));
            // Sans « fichier », exiger une extension pour ignorer « quand le colis arrive ».
            return (simple(&file) && (keyed.is_some() || file.contains('.')))
                .then_some(Command::Add { file, change });
        }
    }
    None
}

fn notify(s: &str) -> Option<Command> {
    // Formules sûres : toute demande non gérée devient Help. Formules ambiguës
    // (« dis-moi quand… », « préviens-moi si… ») : seulement une demande complète.
    let leads = options("préviens-moi|previens-moi|préviens moi|previens moi|avertis-moi|avertis moi|notifie-moi|notifie moi|signale-moi|signale moi",
                        "notify me|alert me|let me know|warn me");
    let open: Vec<_> = leads.collect();
    for lead in open.iter().copied().chain(options("dis-moi|dis moi", "tell me")) {
        for conj in options("quand|lorsque|dès que|des que|si", "when|once|as soon as|if") {
            let Some(tail) = after_raw(s, &format!("{lead} {conj}")) else { continue };
            let safe = open.contains(&lead) && conj != tr("si", "if");
            return add(tail).or(safe.then_some(Command::Help));
        }
    }
    None
}

pub(super) fn command(text: &str) -> Option<Command> {
    let s = request(text);
    list(s).or_else(|| manage(s)).or_else(|| notify(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, TEST_CONFIG};
    use crate::i18n::Language;
    use std::sync::Arc;

    fn with<T>(language: Language, f: impl FnOnce() -> T) -> T {
        TEST_CONFIG.sync_scope(Arc::new(Config { language, ..Default::default() }), f)
    }

    fn added(file: &str, change: bool) -> Option<Command> { Some(Command::Add { file: file.into(), change }) }

    #[test]
    fn french_commands() {
        with(Language::Fr, || {
            assert_eq!(command("Préviens-moi quand le fichier rapport.pdf arrive"), added("rapport.pdf", false));
            assert_eq!(command("Albert, préviens-moi quand le fichier rapport.pdf change."), added("rapport.pdf", true));
            assert_eq!(command("Préviens moi quand le fichier rapport point pdf arrive"), added("rapport.pdf", false));
            assert_eq!(command("Préviens-moi quand le fichier Plan Été 2.docx est modifié"), added("Plan Été 2.docx", true));
            assert_eq!(command("Préviens-moi quand le fichier .env change"), added(".env", true));
            assert_eq!(command("Préviens-moi quand rapport.pdf arrive"), added("rapport.pdf", false));
            assert_eq!(command("Suspends la surveillance 1"), Some(Command::Pause(1)));
            assert_eq!(command("Reprends la surveillance un"), Some(Command::Resume(1)));
            assert_eq!(command("Supprime la surveillance numéro 12"), Some(Command::Remove(12)));
            assert_eq!(command("Liste mes surveillances"), Some(Command::List));
            assert_eq!(command("Supprime la surveillance du rapport"), Some(Command::Help));
            assert_eq!(command("Préviens-moi quand le colis arrive"), Some(Command::Help));
            assert_eq!(command("Préviens-moi quand le fichier ../secret.txt arrive"), Some(Command::Help));
            assert_eq!(command("Préviens-moi quand le fichier rapport.pdf est imprimé"), Some(Command::Help));
            assert_eq!(command("Préviens-moi dans 5 minutes"), None);
            assert_eq!(command("Quand arrive le prochain train ?"), None);
            assert_eq!(command("Dis-moi quand est né Napoléon"), None);
            assert_eq!(command("Préviens-moi si tu trouves une erreur"), None);
            assert_eq!(command("Liste mes fichiers"), None);
        });
    }

    #[test]
    fn english_commands() {
        with(Language::En, || {
            assert_eq!(command("Notify me when the file report.pdf arrives"), added("report.pdf", false));
            assert_eq!(command("Hey Albert, notify me when the file report.pdf changes."), added("report.pdf", true));
            assert_eq!(command("Notify me when the file report dot pdf arrives"), added("report.pdf", false));
            assert_eq!(command("Let me know when the file Q3 Notes.txt is modified"), added("Q3 Notes.txt", true));
            assert_eq!(command("Pause watch 1"), Some(Command::Pause(1)));
            assert_eq!(command("Resume watch one"), Some(Command::Resume(1)));
            assert_eq!(command("Delete watch 3"), Some(Command::Remove(3)));
            assert_eq!(command("List my watches"), Some(Command::List));
            assert_eq!(command("Pause watch"), Some(Command::Help));
            assert_eq!(command("Notify me when the parcel arrives"), Some(Command::Help));
            assert_eq!(command("Notify me in 5 minutes"), None);
            assert_eq!(command("Tell me when Napoleon was born"), None);
            assert_eq!(command("When does the train arrive?"), None);
        });
    }

    #[test]
    fn spoken_dot_keeps_real_names() {
        with(Language::Fr, || {
            assert_eq!(spoken("rapport point pdf"), "rapport.pdf");
            assert_eq!(spoken("v1.point final"), "v1.point final");
            assert_eq!(spoken("point de vue"), "point de vue");
        });
    }
}
