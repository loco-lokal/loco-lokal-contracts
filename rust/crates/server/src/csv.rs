//! CSV output as `CSVSafe` (csv-safe 3.3) and Ruby's `CSV` (3.3) write it.

/// `CSVSafe#prefix_if_necessary`: fields starting with a formula character get a `'`
/// prefix. `CSVSafe` leaves `nil` and `Numeric` fields alone; callers skip those.
#[must_use]
pub fn safe(field: &str) -> String {
    if field.starts_with(['-', '=', '+', '@', '%', '|', '\r', '\t']) {
        format!("'{field}")
    } else {
        field.to_owned()
    }
}

/// `CSV#quote` (`quote_empty: true`): empty fields and fields with a separator, quote or
/// line break are quoted.
#[must_use]
pub fn quote(field: &str) -> String {
    if field.is_empty() || field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_formula_characters() {
        for field in ["-1", "=A1", "+1", "@x", "%y", "|z", "\rx", "\tx"] {
            assert_eq!(safe(field), format!("'{field}"));
        }
        assert_eq!(safe("a=1"), "a=1");
    }

    #[test]
    fn quotes_like_ruby_csv() {
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a,b"), "\"a,b\"");
        assert_eq!(quote("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(quote("'\rx"), "\"'\rx\"");
        assert_eq!(quote("plain text"), "plain text");
    }
}
