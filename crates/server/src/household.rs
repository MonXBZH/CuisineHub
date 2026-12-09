//! Fuseau horaire du foyer : donne la date du jour transmise au cœur (péremptions).

use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::NaiveDate;

/// Fuseau du foyer (`CUISINEHUB_TZ`).
pub const TZ_VAR: &str = "CUISINEHUB_TZ";

/// Fuseau utilisé quand la variable est absente ou vide.
const DEFAULT_TZ: &str = "Europe/Paris";

/// Foyer : son fuseau horaire, pris dans la base de fuseaux embarquée dans le binaire.
#[derive(Debug, Clone)]
pub struct Household {
    tz: jiff::tz::TimeZone,
}

impl Household {
    /// Fuseau lu dans la valeur de `CUISINEHUB_TZ` (absente ou vide : `Europe/Paris`).
    ///
    /// # Errors
    /// Si le nom ne désigne aucun fuseau connu ; le message nomme la variable.
    pub fn from_env_value(value: Option<&str>) -> Result<Self> {
        let name = value
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(DEFAULT_TZ);
        let tz = jiff::tz::TimeZone::get(name).with_context(|| {
            format!("{TZ_VAR} invalide : fuseau « {name} » inconnu (ex. Europe/Paris)")
        })?;
        Ok(Self { tz })
    }

    /// Date du jour au foyer à l'instant `now`.
    ///
    /// # Panics
    /// Seulement pour une horloge hors de ±9999 ans, impossible pour une horloge système réelle.
    #[must_use]
    pub fn today(&self, now: SystemTime) -> NaiveDate {
        let instant =
            jiff::Timestamp::try_from(now).expect("horloge système entre les années -9999 et 9999");
        let date = instant.to_zoned_datetime(self.tz.clone()).date();
        NaiveDate::from_ymd_opt(
            i32::from(date.year()),
            u32::from(date.month().unsigned_abs()),
            u32::from(date.day().unsigned_abs()),
        )
        .expect("toute date de jiff (±9999 ans) existe dans chrono")
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn at(date: &str, hms: (u32, u32, u32)) -> SystemTime {
        let secs = NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .expect("date")
            .and_hms_opt(hms.0, hms.1, hms.2)
            .expect("heure")
            .and_utc()
            .timestamp();
        UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).expect("après 1970"))
    }

    fn day(date: &str) -> NaiveDate {
        NaiveDate::parse_from_str(date, "%Y-%m-%d").expect("date")
    }

    #[test]
    fn new_year_comes_earlier_in_paris_than_in_utc() {
        let paris = Household::from_env_value(None).expect("défaut");
        assert_eq!(
            paris.today(at("2026-12-31", (23, 30, 0))),
            day("2027-01-01")
        );
        assert_eq!(
            paris.today(at("2026-12-31", (22, 59, 59))),
            day("2026-12-31")
        );
    }

    #[test]
    fn blank_value_is_the_default_and_other_zones_are_honoured() {
        let blank = Household::from_env_value(Some("  ")).expect("vide");
        assert_eq!(
            blank.today(at("2026-06-30", (22, 30, 0))),
            day("2026-07-01")
        );
        let utc = Household::from_env_value(Some(" UTC ")).expect("UTC");
        assert_eq!(utc.today(at("2026-12-31", (23, 30, 0))), day("2026-12-31"));
        let reunion = Household::from_env_value(Some("Indian/Reunion")).expect("Réunion");
        assert_eq!(
            reunion.today(at("2026-12-31", (20, 0, 0))),
            day("2027-01-01")
        );
    }

    #[test]
    fn unknown_zone_names_the_variable() {
        let err = Household::from_env_value(Some("Mars/Olympus")).expect_err("inconnu");
        let shown = format!("{err:#}");
        assert!(
            shown.contains(TZ_VAR) && shown.contains("Mars/Olympus"),
            "{shown}"
        );
    }
}
