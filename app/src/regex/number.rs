//! Number → regex fragments.
//!
//! "Find me a waystone with at least 80% item rarity" has to become something the
//! game's search box understands, where only `[a-b]`, `.` and `|` are available and
//! the match is against a rendered number. These helpers build those fragments.
//!
//! The generator cross-checks these helpers against the golden fixture in
//! `tests/fixtures/regex-golden.json`.

// Helpers here are exercised through the builder UI and the golden fixture.
#![allow(dead_code)]

/// "At least `number`", as a fragment matching a number in a rendered stat.
pub fn generate_number_regex(number: &str, round10: bool) -> String {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return String::new();
    }
    let mut n: i64 = digits.parse().unwrap_or(0);
    if round10 {
        n = n / 10 * 10;
    }
    if n == 0 {
        // Rounding a single digit to zero still means "any": "." matches one char.
        if round10 && digits.len() == 1 {
            return ".".to_string();
        }
        return String::new();
    }
    if n >= 100 {
        return three_digit_min(n);
    }
    if n > 9 {
        let text = n.to_string();
        let bytes = text.as_bytes();
        let c = bytes[0] as char;
        let c2 = bytes[1] as char;
        if c2 != '0' {
            if c != '9' {
                let next = (bytes[0] + 1) as char;
                return format!("({c}[{c2}-9]|[{next}-9].|\\d..)");
            }
            return format!("({c}[{c2}-9]|\\d..)");
        }
        return format!("([{c}-9].|\\d..)");
    }
    format!("([{n}-9]|\\d..?)")
}

/// "Between `min` and `max`", as a fragment matching any allowed value.
pub fn generate_number_range_regex(min: &str, max: &str, round10: bool) -> String {
    let min_digits: String = min.chars().filter(char::is_ascii_digit).collect();
    let max_digits: String = max.chars().filter(char::is_ascii_digit).collect();
    if min_digits.is_empty() || max_digits.is_empty() {
        return String::new();
    }
    if min_digits.len() > 2 || max_digits.len() > 2 {
        return String::new();
    }
    let mut lo: i64 = min_digits.parse().unwrap_or(0);
    let mut hi: i64 = max_digits.parse().unwrap_or(0);
    if round10 {
        lo = lo / 10 * 10;
        hi = hi / 10 * 10;
    }
    if lo < 0 || hi > 99 || hi < lo {
        return String::new();
    }

    let mut parts: Vec<String> = Vec::new();
    if lo <= 9 {
        parts.push(single_digit_part(lo, hi.min(9)));
    }
    if hi >= 10 {
        parts.extend(two_digit_parts(lo.max(10), hi));
    }
    match parts.len() {
        0 => String::new(),
        1 => parts.remove(0),
        _ => format!("({})", parts.join("|")),
    }
}

/// A value prefix for a stat line, e.g. `8\d\(` for "at least 80%".
///
/// The trailing `\(` is deliberate: it makes the fragment match up to the opening
/// bracket of a rendered `(5-20)%`-style stat.
pub fn generate_bounded_value_regex(min: &str, max: &str, round10: bool) -> String {
    let range = generate_number_range_regex(min, max, round10);
    let base = if range.is_empty() {
        generate_number_regex(min, round10)
    } else {
        range
    };
    // `.` becomes `\d` so a wildcard can't match a non-digit; then the literal `\(`.
    format!("{}\\(", base.replace('.', "\\d"))
}

fn single_digit_part(lo: i64, hi: i64) -> String {
    if lo == hi {
        return lo.to_string();
    }
    if lo != 0 || hi != 9 {
        return format!("[{lo}-{hi}]");
    }
    ".".to_string()
}

fn two_digit_parts(lo: i64, hi: i64) -> Vec<String> {
    let tens_lo = lo / 10;
    let ones_lo = lo % 10;
    let tens_hi = hi / 10;
    let ones_hi = hi % 10;

    if tens_lo == tens_hi {
        if ones_lo == ones_hi {
            return vec![format!("{tens_lo}{ones_lo}")];
        }
        return vec![if ones_lo == 0 && ones_hi == 9 {
            format!("{tens_lo}.")
        } else {
            format!("{tens_lo}[{ones_lo}-{ones_hi}]")
        }];
    }

    let mut out = Vec::new();
    if ones_lo != 0 {
        out.push(if ones_lo == 9 {
            format!("{tens_lo}9")
        } else {
            format!("{tens_lo}[{ones_lo}-9]")
        });
    }
    let mid_lo = if ones_lo == 0 { tens_lo } else { tens_lo + 1 };
    let mid_hi = if ones_hi == 9 { tens_hi } else { tens_hi - 1 };
    if mid_lo <= mid_hi {
        out.push(if mid_lo == mid_hi {
            format!("{mid_lo}.")
        } else {
            format!("[{mid_lo}-{mid_hi}].")
        });
    }
    if ones_hi != 9 {
        out.push(if ones_hi == 0 {
            format!("{tens_hi}0")
        } else {
            format!("{tens_hi}[0-{ones_hi}]")
        });
    }
    out
}

fn three_digit_min(n: i64) -> String {
    let text = n.to_string();
    let b = text.as_bytes();
    let (c, c2, c3) = (b[0] as char, b[1] as char, b[2] as char);
    let lead = (b[0] - b'0') as i64;
    let second = (b[1] - b'0') as i64;

    if c2 == '0' && c3 == '0' {
        if lead == 9 {
            return format!("{c}..");
        }
        return format!("[{c}-9]..");
    }

    let inner = if c3 == '0' {
        if c2 == '9' {
            format!("{c}9.")
        } else {
            format!("{c}[{c2}-9].")
        }
    } else if c2 == '0' {
        format!("{c}(0[{c3}-9]|[1-9].)")
    } else if c2 == '9' && c3 == '9' {
        format!("{c}99")
    } else if c2 != '9' {
        format!("{c}({c2}[{c3}-9]|[{}-9].)", second + 1)
    } else {
        format!("{c}9[{c3}-9]")
    };

    if lead != 9 {
        return format!("({inner}|[{}-9]..)", lead + 1);
    }
    inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_yields_empty() {
        assert_eq!(generate_number_regex("", false), "");
        assert_eq!(generate_number_regex("abc", false), "");
        assert_eq!(generate_number_range_regex("", "10", false), "");
        assert_eq!(generate_number_range_regex("1", "", false), "");
    }

    #[test]
    fn zero_is_empty_unless_rounded_single_digit() {
        assert_eq!(generate_number_regex("0", false), "");
        assert_eq!(generate_number_regex("5", true), ".");
    }

    #[test]
    fn single_digit_minimum() {
        assert_eq!(generate_number_regex("5", false), "([5-9]|\\d..?)");
    }

    #[test]
    fn two_digit_minimums() {
        assert_eq!(generate_number_regex("80", false), "([8-9].|\\d..)");
        assert_eq!(generate_number_regex("85", false), "(8[5-9]|[9-9].|\\d..)");
        assert_eq!(generate_number_regex("95", false), "(9[5-9]|\\d..)");
    }

    #[test]
    fn three_digit_minimums() {
        assert_eq!(generate_number_regex("100", false), "[1-9]..");
        assert_eq!(generate_number_regex("900", false), "9..");
        assert_eq!(generate_number_regex("150", false), "(1[5-9].|[2-9]..)");
    }

    #[test]
    fn ranges_cover_digits_and_tens() {
        assert_eq!(generate_number_range_regex("5", "9", false), "[5-9]");
        assert_eq!(generate_number_range_regex("10", "99", false), "[1-9].");
        assert_eq!(
            generate_number_range_regex("25", "75", false),
            "(2[5-9]|[3-6].|7[0-5])"
        );
        assert_eq!(generate_number_range_regex("0", "9", false), ".");
    }

    #[test]
    fn invalid_ranges_are_rejected() {
        // max below min, and out of the 0..=99 window this dialect supports.
        assert_eq!(generate_number_range_regex("50", "10", false), "");
        assert_eq!(generate_number_range_regex("1", "100", false), "");
    }

    #[test]
    fn bounded_value_appends_the_bracket_escape() {
        // "[8-9]." is the 80..99 range; '.' widens to '\d', then the literal '\('.
        assert_eq!(
            generate_bounded_value_regex("80", "99", false),
            "[8-9]\\d\\(",
            "range form keeps the bracket escape"
        );
        assert!(generate_bounded_value_regex("5", "5", false).ends_with("\\("));
    }

    #[test]
    fn rounding_to_tens() {
        assert_eq!(
            generate_number_regex("87", true),
            generate_number_regex("80", false)
        );
        assert_eq!(
            generate_number_range_regex("13", "47", true),
            generate_number_range_regex("10", "40", false)
        );
    }
}
