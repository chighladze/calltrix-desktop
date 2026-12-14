//! Date formats shared by persisted records, recovery files and IPC.
use jiff::{civil::DateTime, fmt::temporal::Pieces, tz::Offset, SignedDuration, Timestamp};

// Keep the historical UTC suffix and fractional precision. SQLite orders
// existing history and message timestamp strings lexicographically.
pub(crate) fn rfc3339(at: Timestamp) -> String {
    let pattern = match at.subsec_nanosecond() {
        0 => "%Y-%m-%dT%H:%M:%S+00:00",
        n if n % 1_000_000 == 0 => "%Y-%m-%dT%H:%M:%S%.3f+00:00",
        n if n % 1_000 == 0 => "%Y-%m-%dT%H:%M:%S%.6f+00:00",
        _ => "%Y-%m-%dT%H:%M:%S%.9f+00:00",
    };
    at.strftime(pattern).to_string()
}

pub(crate) fn now() -> String {
    rfc3339(Timestamp::now())
}

pub(crate) fn recovery_stamp(at: Timestamp) -> String {
    at.strftime("%Y%m%d%H%M%S%3f").to_string()
}

// The Temporal parser also accepts annotations, short times and offsets
// without a colon. Those forms must not enter validated records. Use civil
// time for reminders because Timestamp excludes the last day of year 9999.
pub(crate) fn parse_utc(input: &str) -> Option<DateTime> {
    let bytes = input.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let end = if matches!(bytes.last(), Some(b'Z' | b'z')) {
        bytes.len() - 1
    } else {
        let split = bytes.len() - 6;
        if !matches!(bytes[split], b'+' | b'-') || bytes[split + 3] != b':' {
            return None;
        }
        split
    };
    let fraction = bytes.get(19..end)?;
    if !fraction.is_empty()
        && (fraction[0] != b'.'
            || fraction.len() == 1
            || !fraction[1..].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    // RFC 3339 permits arbitrarily precise fractions. Keep nanoseconds.
    let truncated;
    let input = if fraction.len() > 10 {
        truncated = format!("{}{}", input.get(..29)?, input.get(end..)?);
        &truncated
    } else {
        input
    };
    let pieces = Pieces::parse(input).ok()?;
    let offset = pieces.offset()?.to_numeric_offset().seconds();
    if offset.unsigned_abs() >= 86_400 {
        return None;
    }
    pieces
        .date()
        .to_datetime(pieces.time()?)
        .checked_sub(SignedDuration::from_secs(i64::from(offset)))
        .ok()
}

pub(crate) fn parse(input: &str) -> Option<Timestamp> {
    Offset::UTC.to_timestamp(parse_utc(input)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_keep_offset_and_fraction_precision() {
        for fraction in ["", ".001", ".012", ".123400", ".123456700"] {
            let record = format!("2024-02-29T12:34:56{fraction}+00:00");
            assert_eq!(rfc3339(parse(&record).unwrap()), record);
        }
        let at = parse("2024-03-01T01:04:56.1234567891+05:30").unwrap();
        assert_eq!(rfc3339(at), "2024-02-29T19:34:56.123456789+00:00");
        assert_eq!(recovery_stamp(at), "20240229193456123");
        assert_eq!(
            recovery_stamp(parse("2024-02-29T12:00:00Z").unwrap()),
            "20240229120000000"
        );
    }

    #[test]
    fn reject_non_rfc3339_temporal_extensions_and_invalid_dates() {
        for input in [
            "2026-02-29T12:00:00Z",
            "2026-01-01T12:00:00",
            "2026-01-01T12:00Z",
            "2026-01-01T12:00:00+0000",
            "2026-01-01T12:00:00+24:00",
            "2026-01-01T12:00:00Z[UTC]",
            "2026-01-01T12:00:00,001Z",
            "2026-01-01T12:00:00.100000000xZ",
            "2026-01-01T12:00:00Z ",
        ] {
            assert!(parse_utc(input).is_none(), "{input}");
        }
    }
}
