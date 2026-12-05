//! Rails time zone names (`ActiveSupport::TimeZone`), stored in `accounts.timezone`.

use std::{collections::HashMap, sync::LazyLock};

use serde::Deserialize;

#[derive(Deserialize)]
struct Zone {
    name: String,
    tzinfo: String,
}

/// `ActiveSupport::TimeZone.all` in Rails' order (dumped from Rails into
/// `rust/data/rails_time_zones.json`).
static ZONES: LazyLock<Vec<Zone>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../data/rails_time_zones.json"))
        .expect("valid rails_time_zones.json")
});

/// `ActiveSupport::TimeZone::MAPPING`: Rails name to IANA identifier.
static MAPPING: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    ZONES
        .iter()
        .map(|z| (z.name.as_str(), z.tzinfo.as_str()))
        .collect()
});

/// `Accounts.normalize_timezone`: maps an IANA identifier (what the browser reports) or a
/// Rails name to the first Rails name for that zone. Valid identifiers without a Rails
/// name are kept as given; unknown values become `"UTC"`.
#[must_use]
pub fn normalize(timezone: &str) -> String {
    let identifier = MAPPING.get(timezone).copied().unwrap_or(timezone);

    if identifier.parse::<chrono_tz::Tz>().is_err() {
        return "UTC".to_owned();
    }

    ZONES
        .iter()
        .find(|z| z.tzinfo == identifier)
        .map_or_else(|| timezone.to_owned(), |z| z.name.clone())
}

/// The IANA zone for a stored `accounts.timezone` value (`Account#tz_info`).
#[must_use]
pub fn tz(timezone: &str) -> Option<chrono_tz::Tz> {
    MAPPING
        .get(timezone)
        .copied()
        .unwrap_or(timezone)
        .parse()
        .ok()
}

/// `ActiveSupport::TimeZone#to_s`: `(GMT+hh:mm) Name`, with the zone's current standard
/// offset (`tzinfo.current_period.base_utc_offset`).
fn label(name: &str, tz: chrono_tz::Tz) -> String {
    use chrono::TimeZone as _;
    use chrono_tz::OffsetComponents as _;
    let now = chrono::Utc::now().naive_utc();
    let offset = tz.offset_from_utc_datetime(&now);
    let seconds = offset.base_utc_offset().num_seconds();
    let sign = if seconds < 0 { '-' } else { '+' };
    let seconds = seconds.abs();
    format!(
        "(GMT{sign}{:02}:{:02}) {name}",
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

/// `TZInfo::Timezone#to_s` (`friendly_identifier`): `America/Argentina/Buenos_Aires` is
/// `America - Buenos Aires, Argentina`.
fn friendly_identifier(identifier: &str) -> String {
    static LOWER_UPPER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new("([^M][a-z])([A-Z])").expect("valid regex"));
    static MC_UPPER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new("([M][a-bd-z])([A-Z])").expect("valid regex"));
    static UPPER_UPPER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new("([A-Z])([A-Z])").expect("valid regex"));
    let parts: Vec<&str> = identifier.split('/').collect();
    if parts.len() < 2 {
        return identifier.to_owned();
    }
    let rest: Vec<String> = parts[1..]
        .iter()
        .map(|part| {
            let mut part = part.replace('_', " ");
            if part.chars().any(|c| c.is_ascii_lowercase()) {
                part = LOWER_UPPER.replace_all(&part, "$1 $2").into_owned();
                part = MC_UPPER.replace_all(&part, "$1 $2").into_owned();
                part = UPPER_UPPER.replace_all(&part, "$1'$2").into_owned();
            }
            part
        })
        .rev()
        .collect();
    format!("{} - {}", parts[0], rest.join(", "))
}

/// The time zone options of the account form: `ActiveSupport::TimeZone.all` as
/// `[to_s, name]`, with `[tzinfo.to_s, timezone]` first when the account's zone is not
/// one of them. `None` for a value `TZInfo` does not know (Rails raises).
#[must_use]
pub fn select_options(timezone: &str) -> Option<Vec<(String, String)>> {
    let identifier = MAPPING.get(timezone).copied().unwrap_or(timezone);
    let tz: chrono_tz::Tz = identifier.parse().ok()?;
    let mut options: Vec<(String, String)> = ZONES
        .iter()
        .filter_map(|z| {
            let zone: chrono_tz::Tz = z.tzinfo.parse().ok()?;
            Some((label(&z.name, zone), z.name.clone()))
        })
        .collect();
    if !ZONES.iter().any(|z| z.tzinfo == tz.name()) {
        options.insert(0, (friendly_identifier(tz.name()), timezone.to_owned()));
    }
    Some(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_rails() {
        assert_eq!(normalize("Europe/Berlin"), "Berlin");
        assert_eq!(normalize("Berlin"), "Berlin");
        assert_eq!(normalize("Etc/UTC"), "UTC");
        assert_eq!(normalize("UTC"), "UTC");
        assert_eq!(normalize("America/New_York"), "Eastern Time (US & Canada)");
        assert_eq!(normalize("America/Boise"), "America/Boise");
        assert_eq!(normalize("Not/AZone"), "UTC");
        assert_eq!(normalize(""), "UTC");
        assert_eq!(tz("Berlin"), Some(chrono_tz::Europe::Berlin));
    }

    #[test]
    fn friendly_identifiers() {
        assert_eq!(
            friendly_identifier("America/Argentina/Buenos_Aires"),
            "America - Buenos Aires, Argentina"
        );
        assert_eq!(friendly_identifier("America/Boise"), "America - Boise");
        assert_eq!(friendly_identifier("UTC"), "UTC");
        let options = select_options("America/Boise").unwrap();
        assert_eq!(
            options[0],
            ("America - Boise".to_owned(), "America/Boise".to_owned())
        );
        let options = select_options("UTC").unwrap();
        assert!(options.contains(&("(GMT+00:00) UTC".to_owned(), "UTC".to_owned())));
        assert!(select_options("Not/AZone").is_none());
    }
}
