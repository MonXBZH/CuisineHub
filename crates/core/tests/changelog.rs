//! Garde le vrai `CHANGELOG.md` honnête : ce fichier lit le journal embarqué et refuse les fautes
//! d'écriture d'une entrée, pour qu'elles cassent la CI au lieu d'arriver sur l'écran de la cuisine.

use std::collections::HashSet;

use cuisine_core::news::{CHANGELOG, releases};

/// Les seuls titres de rubrique reconnus.
const TITRES: [&str; 3] = ["Ajouté", "Modifié", "Corrigé"];

/// Lit `x.y.z` (chiffres uniquement, trois parties) en nombres, pour comparer numériquement.
fn numero(version: &str) -> Option<(u64, u64, u64)> {
    let mut parties = version.split('.');
    let mut suivante = || {
        let p = parties.next()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<u64>().ok()
    };
    let numero = (suivante()?, suivante()?, suivante()?);
    parties.next().is_none().then_some(numero)
}

/// Vrai pour une date `AAAA-MM-JJ` plausible.
fn date_iso(date: &str) -> bool {
    let mut parties = date.split('-');
    let (Some(a), Some(m), Some(j), None) = (
        parties.next(),
        parties.next(),
        parties.next(),
        parties.next(),
    ) else {
        return false;
    };
    let chiffres = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    chiffres(a, 4)
        && chiffres(m, 2)
        && chiffres(j, 2)
        && matches!(m.parse::<u8>(), Ok(1..=12))
        && matches!(j.parse::<u8>(), Ok(1..=31))
}

#[test]
fn le_journal_n_est_pas_vide() {
    assert!(
        !releases(CHANGELOG).is_empty(),
        "le CHANGELOG.md ne contient aucune version"
    );
}

#[test]
fn aucune_version_n_apparait_deux_fois() {
    let mut vues = HashSet::new();
    for r in releases(CHANGELOG) {
        assert!(
            vues.insert(r.version),
            "la version {} apparaît deux fois dans le journal",
            r.version
        );
    }
}

#[test]
fn les_versions_sont_en_ordre_decroissant() {
    let numeros: Vec<_> = releases(CHANGELOG)
        .iter()
        .map(|r| {
            numero(r.version).unwrap_or_else(|| {
                panic!("la version « {} » n'est pas de la forme x.y.z", r.version)
            })
        })
        .collect();
    for (paire, versions) in numeros.windows(2).zip(releases(CHANGELOG).windows(2)) {
        assert!(
            paire.first() > paire.get(1),
            "la version {} devrait être placée avant {} (la plus récente en premier)",
            versions.get(1).map_or("?", |r| r.version),
            versions.first().map_or("?", |r| r.version),
        );
    }
}

#[test]
fn chaque_version_a_un_numero_xyz_sans_v() {
    for r in releases(CHANGELOG) {
        assert!(
            numero(r.version).is_some(),
            "la version « {} » n'est pas de la forme x.y.z (chiffres uniquement, sans « v »)",
            r.version
        );
    }
}

#[test]
fn chaque_version_a_une_date_iso() {
    for r in releases(CHANGELOG) {
        assert!(
            date_iso(r.date),
            "la version {} a une date « {} » qui n'est pas au format AAAA-MM-JJ",
            r.version,
            r.date
        );
    }
}

#[test]
fn chaque_version_dit_quelque_chose() {
    for r in releases(CHANGELOG) {
        assert!(
            r.sections.iter().any(|s| !s.lines.is_empty()),
            "la version {} n'a aucune rubrique contenant au moins une ligne",
            r.version
        );
    }
}

#[test]
fn les_titres_de_rubrique_sont_connus() {
    for r in releases(CHANGELOG) {
        for s in &r.sections {
            assert!(
                TITRES.contains(&s.title),
                "la version {} a une rubrique « {} » inconnue (attendu : Ajouté, Modifié ou Corrigé)",
                r.version,
                s.title
            );
        }
    }
}

#[test]
fn aucune_ligne_n_est_vide() {
    for r in releases(CHANGELOG) {
        for s in &r.sections {
            for l in &s.lines {
                assert!(
                    !l.trim().is_empty(),
                    "la version {} a une ligne vide dans la rubrique « {} »",
                    r.version,
                    s.title
                );
            }
        }
    }
}

#[test]
fn chaque_ligne_finit_par_un_point() {
    for r in releases(CHANGELOG) {
        for l in r.sections.iter().flat_map(|s| &s.lines) {
            assert!(
                l.ends_with('.'),
                "version {} : la ligne ne finit pas par un point : « {} »",
                r.version,
                l
            );
        }
    }
}
