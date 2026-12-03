//! DURATION values (RFC 5545 3.3.6).

/// Parses a DURATION like `PT1H30M`, `P1D`, `-P2W`. Returns seconds.
///
/// Units must come in order (`W` alone; else `D`, then `T` and `H`, `M`, `S`), each at most
/// once, and `T` must be followed by a time unit. Letters are case-insensitive. A unit may be
/// left out in the middle (`PT1H5S`), which RFC 5545's grammar does not allow but ISO 8601
/// does. Overflow gives `None`.
pub fn parse_duration(v: &str) -> Option<i64> {
    let v = v.trim();
    let (sign, v) = match v.as_bytes().first()? {
        b'-' => (-1, &v[1..]),
        b'+' => (1, &v[1..]),
        _ => (1, v),
    };
    let mut rest = v.strip_prefix(['P', 'p'])?;
    let mut total: i64 = 0;
    let mut in_time = false;
    let mut any_time = false;
    let mut last_rank = 0;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix(['T', 't']) {
            if in_time || last_rank > 2 {
                return None;
            }
            in_time = true;
            rest = r;
            continue;
        }
        let n_end = rest.find(|c: char| !c.is_ascii_digit())?;
        let n: i64 = rest[..n_end].parse().ok()?;
        let unit = rest[n_end..].chars().next()?.to_ascii_uppercase();
        let (rank, mult) = match (unit, in_time) {
            ('W', false) => (1, 7 * 86_400),
            ('D', false) => (2, 86_400),
            ('H', true) => (3, 3600),
            ('M', true) => (4, 60),
            ('S', true) => (5, 1),
            _ => return None,
        };
        if rank <= last_rank || last_rank == 1 {
            return None;
        }
        last_rank = rank;
        any_time |= in_time;
        total = total.checked_add(n.checked_mul(mult)?)?;
        rest = &rest[n_end + 1..];
    }
    if last_rank == 0 || in_time != any_time {
        return None;
    }
    Some(sign * total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_durations() {
        assert_eq!(parse_duration("PT1H30M"), Some(5400));
        assert_eq!(parse_duration("P1W"), Some(604_800));
        assert_eq!(parse_duration("-P1DT1S"), Some(-86_401));
        assert_eq!(parse_duration("+P2D"), Some(172_800));
        assert_eq!(parse_duration(" pt15m "), Some(900));
        assert_eq!(parse_duration("P1DT2H3M4S"), Some(93_784));
        assert_eq!(parse_duration("PT1H5S"), Some(3605));
        assert_eq!(parse_duration("PT0S"), Some(0));
        assert_eq!(parse_duration("P15DT5H0M20S"), Some(1_314_020));
    }

    #[test]
    fn invalid_durations() {
        for bad in [
            "", "P", "-P", "PT", "P1DT", "P1H", "PT1D", "P1W2D", "P2D1W", "PT1M1H", "PT1H1H",
            "P1D1D", "PTT1H", "P1DTT1H", "1D", "P1", "P-1D", "P1.5D", "PT1HX", "P1Dé",
        ] {
            assert_eq!(parse_duration(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn huge_durations_are_64_bit_and_overflow_safely() {
        assert_eq!(parse_duration("P100000000W"), Some(60_480_000_000_000));
        assert_eq!(parse_duration("PT9223372036854775807S"), Some(i64::MAX));
        assert_eq!(parse_duration("PT9223372036854775808S"), None);
        assert_eq!(parse_duration("P9223372036854775807D"), None);
        assert_eq!(parse_duration("P106751991167300DT55807S"), Some(i64::MAX));
        assert_eq!(parse_duration("P106751991167300DT55808S"), None);
    }
}
