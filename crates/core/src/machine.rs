//! Réglages du robot et règles de sécurité.
//!
//! Règles reprises de Toque (`core/machine/Safety.kt`), mesurées sur le Monsieur Cuisine
//! **Connect**. Celles du **Smart** restent à relever sur le robot : en attendant, un réglage
//! hors règles demande confirmation au lieu d'être bloqué.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Températures proposées par la machine, en °C (0 = sans chauffe).
pub const TEMPERATURES: [u16; 20] = [
    0, 37, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100, 105, 110, 115, 120, 125, 130,
];

const MIN_SPEED: u8 = 1;
const MAX_SPEED: u8 = 10;
/// Vitesse maximale en chauffe et en sens inverse.
const MAX_GENTLE_SPEED: u8 = 3;
/// Au-delà de cette vitesse, la durée est limitée à [`HIGH_SPEED_MAX_SECONDS`].
const HIGH_SPEED_THRESHOLD: u8 = 6;
const HIGH_SPEED_MAX_SECONDS: u32 = 15 * 60;
const MAX_SECONDS: u32 = 99 * 60;
const KNEAD_MAX_SECONDS: u32 = 2 * 60;
const ROAST_MAX_SECONDS: u32 = 14 * 60;

/// Programme du robot pris en charge par Toque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    /// Réglage libre : durée, vitesse, température, sens.
    Manuel,
    /// Pétrissage.
    Petrir,
    /// Cuisson vapeur.
    Vapeur,
    /// Rissolage.
    Rissoler,
    /// Impulsion pleine vitesse.
    Turbo,
}

impl Program {
    /// Nom du programme tel que l'échangent le hub et Toque.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manuel => "manuel",
            Self::Petrir => "petrir",
            Self::Vapeur => "vapeur",
            Self::Rissoler => "rissoler",
            Self::Turbo => "turbo",
        }
    }
}

impl Program {
    /// Nom du programme tel qu'il s'affiche sur une fiche.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Manuel => "Manuel",
            Self::Petrir => "Pétrir",
            Self::Vapeur => "Vapeur",
            Self::Rissoler => "Rissoler",
            Self::Turbo => "Turbo",
        }
    }
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Programme inconnu de Toque : l'étape se fait à la main.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Programme « {0} » inconnu de Toque : à faire à la main")]
pub struct UnknownProgram(pub String);

impl FromStr for Program {
    type Err = UnknownProgram;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "manuel" => Ok(Self::Manuel),
            "petrir" => Ok(Self::Petrir),
            "vapeur" => Ok(Self::Vapeur),
            "rissoler" => Ok(Self::Rissoler),
            "turbo" => Ok(Self::Turbo),
            other => Err(UnknownProgram(other.to_owned())),
        }
    }
}

/// Réglage du robot pour une étape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineSetting {
    /// Programme.
    pub program: Program,
    /// Durée en secondes.
    pub seconds: u32,
    /// Vitesse (1 à 10 en manuel).
    pub speed: u8,
    /// Température en °C (0 = sans chauffe).
    pub temperature: u16,
    /// Rotation en sens inverse.
    pub reverse: bool,
}

impl MachineSetting {
    /// Réglage en une ligne, tel qu'il s'affiche sur une fiche (« Manuel — 2 min 30,
    /// vitesse 4, 90 °C, sens inverse »). Les parties qui ne disent rien sont omises.
    #[must_use]
    pub fn label(&self) -> String {
        let mut parts = vec![self.program.label().to_owned()];
        if self.seconds > 0 {
            parts.push(duration(self.seconds));
        }
        if self.speed > 0 {
            parts.push(format!("vitesse {}", self.speed));
        }
        if self.temperature > 0 {
            parts.push(format!("{} °C", self.temperature));
        }
        if self.reverse {
            parts.push("sens inverse".to_owned());
        }
        match parts.split_first() {
            Some((program, [])) => program.clone(),
            Some((program, rest)) => format!("{program} — {}", rest.join(", ")),
            None => String::new(),
        }
    }
}

/// Durée en français : « 45 s », « 2 min », « 2 min 30 ».
fn duration(seconds: u32) -> String {
    let (minutes, rest) = (seconds / 60, seconds % 60);
    match (minutes, rest) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s}"),
    }
}

/// Réglage hors des règles de sécurité connues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MachineIssue {
    /// Durée nulle.
    #[error("Durée nulle")]
    ZeroDuration,
    /// Vitesse hors de 1 à 10.
    #[error("Vitesse hors plage (1 à 10)")]
    SpeedOutOfRange,
    /// Température que la machine ne propose pas.
    #[error("Température {0} °C absente de la machine")]
    UnsupportedTemperature(u16),
    /// Vitesse trop élevée en chauffe.
    #[error("En chauffe, vitesse 3 maximum")]
    HeatedSpeedTooHigh,
    /// Vitesse trop élevée en sens inverse.
    #[error("En sens inverse, vitesse 3 maximum")]
    ReverseSpeedTooHigh,
    /// Haute vitesse trop longue.
    #[error("Au-delà de la vitesse 6 : 15 min maximum")]
    HighSpeedTooLong,
    /// Durée au-delà de 99 min.
    #[error("Durée maximale : 99 min")]
    TooLong,
    /// Pétrissage trop long.
    #[error("Pétrir : 2 min maximum")]
    KneadTooLong,
    /// Rissolage trop long.
    #[error("Rissoler : 14 min maximum")]
    RoastTooLong,
}

/// Problèmes d'un réglage ; liste vide = exécutable par le robot.
#[must_use]
pub fn check_machine(m: &MachineSetting) -> Vec<MachineIssue> {
    let mut issues = Vec::new();
    match m.program {
        Program::Turbo => return issues,
        Program::Manuel => {
            if m.seconds == 0 {
                issues.push(MachineIssue::ZeroDuration);
            }
            issues.extend(manual_issues(m));
        }
        Program::Petrir | Program::Vapeur | Program::Rissoler => {
            if m.seconds == 0 {
                issues.push(MachineIssue::ZeroDuration);
            }
        }
    }
    if m.seconds > MAX_SECONDS {
        issues.push(MachineIssue::TooLong);
    }
    match m.program {
        Program::Petrir if m.seconds > KNEAD_MAX_SECONDS => issues.push(MachineIssue::KneadTooLong),
        Program::Rissoler if m.seconds > ROAST_MAX_SECONDS => {
            issues.push(MachineIssue::RoastTooLong);
        }
        Program::Manuel
        | Program::Petrir
        | Program::Vapeur
        | Program::Rissoler
        | Program::Turbo => {}
    }
    issues
}

/// Règles propres au programme manuel.
fn manual_issues(m: &MachineSetting) -> Vec<MachineIssue> {
    let mut issues = Vec::new();
    if !(MIN_SPEED..=MAX_SPEED).contains(&m.speed) {
        issues.push(MachineIssue::SpeedOutOfRange);
    }
    if !TEMPERATURES.contains(&m.temperature) {
        issues.push(MachineIssue::UnsupportedTemperature(m.temperature));
    }
    // shortcut: comme Toque (Connect), toute température non nulle compte comme chauffe, 37 °C
    // compris. À revoir avec les limites relevées sur le Smart.
    if m.temperature > 0 && m.speed > MAX_GENTLE_SPEED {
        issues.push(MachineIssue::HeatedSpeedTooHigh);
    }
    if m.reverse && m.speed > MAX_GENTLE_SPEED {
        issues.push(MachineIssue::ReverseSpeedTooHigh);
    }
    if m.speed > HIGH_SPEED_THRESHOLD && m.seconds > HIGH_SPEED_MAX_SECONDS {
        issues.push(MachineIssue::HighSpeedTooLong);
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(program: Program, seconds: u32, speed: u8, temperature: u16) -> MachineSetting {
        MachineSetting {
            program,
            seconds,
            speed,
            temperature,
            reverse: false,
        }
    }

    #[test]
    fn turbo_is_always_accepted() {
        assert_eq!(
            check_machine(&setting(Program::Turbo, 0, 10, 0)),
            [] as [MachineIssue; 0]
        );
    }

    #[test]
    fn manual_reports_every_broken_rule() {
        let m = MachineSetting {
            reverse: true,
            ..setting(Program::Manuel, 100 * 60, 11, 42)
        };
        assert_eq!(
            check_machine(&m),
            [
                MachineIssue::SpeedOutOfRange,
                MachineIssue::UnsupportedTemperature(42),
                MachineIssue::HeatedSpeedTooHigh,
                MachineIssue::ReverseSpeedTooHigh,
                MachineIssue::HighSpeedTooLong,
                MachineIssue::TooLong,
            ]
        );
    }

    #[test]
    fn program_specific_limits() {
        assert_eq!(
            check_machine(&setting(Program::Petrir, 121, 4, 0)),
            [MachineIssue::KneadTooLong]
        );
        assert_eq!(
            check_machine(&setting(Program::Rissoler, 841, 1, 130)),
            [MachineIssue::RoastTooLong]
        );
        assert_eq!(
            check_machine(&setting(Program::Vapeur, 0, 0, 120)),
            [MachineIssue::ZeroDuration]
        );
    }

    #[test]
    fn a_setting_reads_as_one_line() {
        assert_eq!(
            MachineSetting {
                reverse: true,
                ..setting(Program::Manuel, 150, 4, 90)
            }
            .label(),
            "Manuel — 2 min 30, vitesse 4, 90 °C, sens inverse"
        );
        assert_eq!(
            setting(Program::Petrir, 120, 4, 0).label(),
            "Pétrir — 2 min, vitesse 4"
        );
        assert_eq!(
            setting(Program::Vapeur, 45, 0, 120).label(),
            "Vapeur — 45 s, 120 °C"
        );
        // Turbo : une impulsion, rien à dire de plus que son nom.
        assert_eq!(setting(Program::Turbo, 0, 0, 0).label(), "Turbo");
    }

    #[test]
    fn program_names_round_trip() {
        for p in [
            Program::Manuel,
            Program::Petrir,
            Program::Vapeur,
            Program::Rissoler,
            Program::Turbo,
        ] {
            assert_eq!(p.as_str().parse::<Program>(), Ok(p));
        }
    }
}
