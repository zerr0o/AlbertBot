//! Skills : fiches de savoir-faire en Markdown, dans le dossier `skills` à côté
//! d'AlbertBot. Une fiche = `skills/<nom>/SKILL.md` ou `skills/<nom>.md`. Le
//! prompt ne porte que le nom et la description ; le modèle lit la fiche avec
//! `file_read` quand la demande s'y rapporte.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

/// Description d'une fiche : champ `description:` de l'en-tête `---`, sinon la
/// première ligne de texte qui n'est pas un titre.
fn description(text: &str) -> String {
    let mut lines = text.lines();
    if lines.next().map(str::trim) == Some("---") {
        while let Some(line) = lines.next() {
            if line.trim() == "---" { break; }
            if let Some(d) = line.trim().strip_prefix("description:") {
                if matches!(d.trim(), ">" | "|" | ">-" | "|-") {
                    return lines.take_while(|s| s.starts_with(' ')).map(str::trim).collect::<Vec<_>>().join(" ")
                        .chars().take(400).collect();
                }
                return d.trim().trim_matches('"').to_string();
            }
        }
    }
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("---") && !l.contains(": "))
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// Skills du dossier, triés par nom.
pub fn list(dir: &Path) -> Vec<Skill> {
    let mut skills: Vec<Skill> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let p = entry.path();
            let (name, path) = if p.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                let manifest = p.join("SKILL.md");
                let path = if manifest.is_file() { manifest } else { p.join(format!("{name}.md")) };
                (name, path)
            } else {
                (p.file_stem()?.to_string_lossy().to_string(), p.extension().is_some_and(|e| e == "md").then_some(p)?)
            };
            let text = std::fs::read_to_string(&path).ok()?;
            Some(Skill { name, description: description(&text), path })
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// Paragraphe du prompt système ; vide s'il n'y a aucun skill.
pub fn prompt(skills: &[Skill], dir: &Path) -> String {
    if skills.is_empty() {
        return format!("\nSkills : aucun. Dossier des skills : {} (une fiche = <nom>/SKILL.md).", dir.display());
    }
    // Une méthode exige un nouveau projet explicite. Ni copie périmée dans le
    // prompt système, ni activation implicite comme un skill ordinaire.
    let lines: Vec<String> = skills.iter().filter(|s| !s.name.to_lowercase().starts_with("method-"))
        .map(|s| format!("- {} : {} [{}]", s.name, s.description, s.path.display())).collect();
    format!(
        "\nSkills (dossier {}) : fiches de savoir-faire. Quand une demande correspond à un skill, lis d'abord sa fiche avec file_read, puis suis-la.\n{}",
        dir.display(),
        lines.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_comes_from_front_matter_or_first_text_line() {
        assert_eq!(description("---\nname: x\ndescription: \"Trie les photos\"\n---\n# Titre\ncorps"), "Trie les photos");
        assert_eq!(description("# Titre\n\nRange le bureau.\nSuite."), "Range le bureau.");
        assert_eq!(description(""), "");
    }

    #[test]
    fn lists_folders_and_single_files() {
        let dir = std::env::temp_dir().join(format!("albertbot-skills-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        std::fs::write(dir.join("photos/SKILL.md"), "---\ndescription: Trie les photos\n---\n").unwrap();
        std::fs::write(dir.join("bureau.md"), "# Bureau\nRange le bureau.").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignoré").unwrap();
        std::fs::create_dir_all(dir.join("vide")).unwrap();
        std::fs::create_dir_all(dir.join("ponytail")).unwrap();
        std::fs::write(dir.join("ponytail/ponytail.md"), "---\ndescription: >\n  Le plus simple\n  possible.\n---").unwrap();
        let found = list(&dir);
        assert_eq!(found[2].description, "Le plus simple possible.");
        assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["bureau", "photos", "ponytail"]);
        assert_eq!(found[1].description, "Trie les photos");
        assert!(prompt(&found, &dir).contains("- photos : Trie les photos"));
        std::fs::remove_dir_all(dir).ok();
    }
}
