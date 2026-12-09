//! Journal des versions : le `CHANGELOG.md` du dépôt, lu tel quel.
//!
//! Le fichier est la seule source : il est embarqué à la compilation, et l'écran l'affiche. Aucun
//! numéro de version n'est tenu à jour ailleurs (le `Cargo.toml` n'en a pas, la version qui tourne
//! vient du tag git).

/// Le journal des versions du dépôt, embarqué à la compilation.
pub const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// Une version du journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release<'a> {
    /// Le numéro, sans « v » : « 0.3.0 ».
    pub version: &'a str,
    /// La date au format ISO, vide si le titre n'en donne pas.
    pub date: &'a str,
    /// Les rubriques, dans l'ordre du fichier.
    pub sections: Vec<Section<'a>>,
}

/// Une rubrique d'une version : « Ajouté », « Modifié », « Corrigé ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section<'a> {
    /// Le titre de la rubrique.
    pub title: &'a str,
    /// Une ligne par puce.
    pub lines: Vec<&'a str>,
}

/// Lit le journal, de la version la plus récente à la plus ancienne.
///
/// Seuls trois motifs comptent : `## <version> — <date>` ouvre une version, `### <titre>` une
/// rubrique, `- <texte>` ajoute une ligne. Tout le reste (titre du fichier, paragraphes
/// d'explication) est ignoré, y compris une puce écrite avant la première version.
#[must_use]
pub fn releases(markdown: &str) -> Vec<Release<'_>> {
    let mut out: Vec<Release<'_>> = Vec::new();
    for line in markdown.lines().map(str::trim_end) {
        if let Some(head) = line.strip_prefix("## ") {
            let (version, date) = head.split_once('—').unwrap_or((head, ""));
            out.push(Release {
                version: version.trim(),
                date: date.trim(),
                sections: Vec::new(),
            });
        } else if let Some(title) = line.strip_prefix("### ") {
            if let Some(release) = out.last_mut() {
                release.sections.push(Section {
                    title: title.trim(),
                    lines: Vec::new(),
                });
            }
        } else if let Some(text) = line.strip_prefix("- ")
            && let Some(section) = out.last_mut().and_then(|r| r.sections.last_mut())
        {
            section.lines.push(text.trim());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Release, Section, releases};

    const SAMPLE: &str = "\
# Journal des versions

Un paragraphe, et une puce hors version qui ne doit rien produire :
- perdue

## 1.2.0 — 2026-12-09

### Ajouté
- une chose
- une autre

### Corrigé
- un bug

## 1.1.0 — 2026-12-01

### Ajouté
- le début
";

    #[test]
    fn reads_versions_sections_and_lines() {
        let got = releases(SAMPLE);
        assert_eq!(
            got,
            vec![
                Release {
                    version: "1.2.0",
                    date: "2026-12-09",
                    sections: vec![
                        Section {
                            title: "Ajouté",
                            lines: vec!["une chose", "une autre"]
                        },
                        Section {
                            title: "Corrigé",
                            lines: vec!["un bug"]
                        },
                    ],
                },
                Release {
                    version: "1.1.0",
                    date: "2026-12-01",
                    sections: vec![Section {
                        title: "Ajouté",
                        lines: vec!["le début"]
                    }],
                },
            ]
        );
    }

    #[test]
    fn a_title_without_a_date_still_opens_a_version() {
        let got = releases("## 0.1.0\n### Ajouté\n- tout\n");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].version, "0.1.0");
        assert_eq!(got[0].date, "");
    }

    #[test]
    fn nothing_outside_the_three_patterns_counts() {
        let got = releases("# Titre\n\ndu texte\n#### trop profond\n* autre puce\n");
        assert_eq!(got, []);
    }

    #[test]
    fn a_section_may_be_left_empty() {
        let got = releases("## 0.1.0 — 2026-01-01\n### Corrigé\n");
        assert_eq!(
            got[0].sections,
            vec![Section {
                title: "Corrigé",
                lines: vec![]
            }]
        );
    }
}
