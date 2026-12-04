//! Shared formatting utilities (`src/lib/format.ts`).

/// `word` pluralised with a trailing `s` unless `n` is 1.
pub fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        word.to_string()
    } else {
        format!("{word}s")
    }
}

/// `x` with exactly `digits` decimals, rounding a tie away from zero, as JS
/// `Number.prototype.toFixed` does (Rust's own `{:.N}` rounds a tie to even).
pub fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return format!("{x}");
    }
    let neg = x < 0.0;
    // Rust prints the exact decimal expansion for any precision; 80 places cover every
    // tail that matters for the magnitudes formatted here.
    let exact = format!("{:.80}", x.abs());
    let (int_part, frac_part) = exact.split_once('.').unwrap_or((exact.as_str(), ""));
    let mut digits_vec: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes().take(digits))
        .map(|b| b - b'0')
        .collect();
    let round_up = frac_part.as_bytes().get(digits).is_some_and(|b| *b >= b'5');
    if round_up {
        let mut i = digits_vec.len();
        loop {
            if i == 0 {
                digits_vec.insert(0, 1);
                break;
            }
            i -= 1;
            if digits_vec[i] == 9 {
                digits_vec[i] = 0;
            } else {
                digits_vec[i] += 1;
                break;
            }
        }
    }
    let int_len = digits_vec.len() - digits;
    let mut out = String::new();
    let all_zero = digits_vec.iter().all(|d| *d == 0);
    if neg && !all_zero {
        out.push('-');
    }
    for d in &digits_vec[..int_len] {
        out.push((b'0' + d) as char);
    }
    if digits > 0 {
        out.push('.');
        for d in &digits_vec[int_len..] {
            out.push((b'0' + d) as char);
        }
    }
    out
}

/// A duration in milliseconds as an uptime: `45s`, `3m 4s`, `3h 12m`, `2d 5h 7m`.
pub fn format_uptime(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        return format!("{s}s");
    }
    let m = s / 60;
    if m < 60 {
        return format!("{m}m {}s", s % 60);
    }
    let h = m / 60;
    if h < 24 {
        return format!("{h}h {}m", m % 60);
    }
    let d = h / 24;
    format!("{d}d {}h {}m", h % 24, m % 60)
}

/// A byte count as a compact size (`84 MB`, `1.2 GB`): binary units, a decimal only below
/// 10 in a unit, `—` for a negative or non-finite count.
pub fn format_bytes(bytes: f64) -> String {
    if !bytes.is_finite() || bytes < 0.0 {
        return "—".to_string();
    }
    if bytes < 1024.0 {
        return format!("{} B", js_round(bytes));
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // Decide decimals from the value after one-decimal rounding, so 9.95 shows as "10".
    let rounded1 = js_round(value * 10.0) / 10.0;
    if rounded1 >= 10.0 {
        format!("{} {}", js_round(value), UNITS[unit])
    } else {
        format!("{} {}", to_fixed(rounded1, 1), UNITS[unit])
    }
}

/// A bytes-per-second rate (`1.2 MB/s`); `—` for the inputs `format_bytes` rejects.
pub fn format_rate(bytes_per_sec: f64) -> String {
    let b = format_bytes(bytes_per_sec);
    if b == "—" {
        b
    } else {
        format!("{b}/s")
    }
}

/// A CPU percentage with one decimal always (`1.0%`); `—` for invalid input.
pub fn format_cpu(percent: f64) -> String {
    if !percent.is_finite() || percent < 0.0 {
        return "—".to_string();
    }
    format!("{}%", to_fixed(percent, 1))
}

/// JS `Math.round`: halves round toward +∞.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            if leap {
                29
            } else {
                28
            }
        }
    }
}

/// A fixed-width run of ASCII digits at the front of `s`, and what follows it.
fn take_digits(s: &str, n: usize) -> Option<(u32, &str)> {
    let head = s.get(..n)?;
    if !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((head.parse().ok()?, &s[n..]))
}

/// Epoch ms for an ISO 8601 date-time with a zone: `YYYY-MM-DDTHH:MM[:SS[.fff]]` then
/// `Z` or `±HH:MM` / `±HHMM`. The formats Keitora's backend emits; anything else is `None`.
pub fn parse_iso_zoned(s: &str) -> Option<i64> {
    let (y, r) = take_digits(s, 4)?;
    let r = r.strip_prefix('-')?;
    let (mo, r) = take_digits(r, 2)?;
    let r = r.strip_prefix('-')?;
    let (d, r) = take_digits(r, 2)?;
    let r = r.strip_prefix('T')?;
    let (h, r) = take_digits(r, 2)?;
    let r = r.strip_prefix(':')?;
    let (mi, mut r) = take_digits(r, 2)?;
    let mut sec = 0;
    let mut ms = 0i64;
    if let Some(rest) = r.strip_prefix(':') {
        let (s2, rest) = take_digits(rest, 2)?;
        sec = s2;
        r = rest;
        if let Some(frac) = r.strip_prefix('.') {
            let n = frac.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            // Milliseconds: the first three fraction digits, padded.
            let mut f = frac[..n.min(3)].to_string();
            while f.len() < 3 {
                f.push('0');
            }
            ms = f.parse().ok()?;
            r = &frac[n..];
        }
    }
    let offset_min: i64 = if r == "Z" || r == "z" {
        0
    } else {
        let sign = match r.as_bytes().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let r = &r[1..];
        let (oh, r) = take_digits(r, 2)?;
        let r = r.strip_prefix(':').unwrap_or(r);
        let (om, r) = take_digits(r, 2)?;
        if !r.is_empty() || oh > 23 || om > 59 {
            return None;
        }
        sign * (oh as i64 * 60 + om as i64)
    };
    let y = y as i64;
    if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y, mo) {
        return None;
    }
    if h > 24 || mi > 59 || sec > 59 || (h == 24 && (mi, sec, ms) != (0, 0, 0)) {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + h as i64 * 3600 + mi as i64 * 60 + sec as i64 - offset_min * 60;
    Some(secs * 1000 + ms)
}

/// Whether `s` ends in a zone designator (`Z`, `+02:00`, `-0500`).
fn has_zone(s: &str) -> bool {
    if s.ends_with('Z') || s.ends_with('z') {
        return true;
    }
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let sign = |i: usize| b.get(i).is_some_and(|c| *c == b'+' || *c == b'-');
    let n = b.len();
    // ±HH:MM
    if n >= 6
        && sign(n - 6)
        && digit(n - 5)
        && digit(n - 4)
        && b[n - 3] == b':'
        && digit(n - 2)
        && digit(n - 1)
    {
        return true;
    }
    // ±HHMM
    n >= 5 && sign(n - 5) && digit(n - 4) && digit(n - 3) && digit(n - 2) && digit(n - 1)
}

/// Epoch ms for `utc`: an ISO string with a zone, or SQLite's zoneless
/// `YYYY-MM-DD HH:MM:SS` (which is UTC). `None` for an empty or unparseable time.
pub fn parse_utc(utc: Option<&str>) -> Option<i64> {
    let utc = utc.filter(|s| !s.is_empty())?;
    if has_zone(utc) {
        parse_iso_zoned(utc)
    } else {
        parse_iso_zoned(&format!("{}Z", utc.replacen(' ', "T", 1)))
    }
}

/// Compact time since `utc` at `now_ms`: `now` under a minute (or in the future), then
/// `5m`, `3h`, `2d`. `None` for an empty or unparseable time.
pub fn format_ago(utc: Option<&str>, now_ms: i64) -> Option<String> {
    let t = parse_utc(utc)?;
    let m = (now_ms - t).div_euclid(60_000);
    if m < 1 {
        return Some("now".to_string());
    }
    if m < 60 {
        return Some(format!("{m}m"));
    }
    let h = m / 60;
    if h < 24 {
        return Some(format!("{h}h"));
    }
    Some(format!("{}d", h / 24))
}

/// Days since 1970-01-01 to a proleptic Gregorian `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `ms` since the epoch as SQLite's UTC timestamp (`YYYY-MM-DD HH:MM:SS`, seconds
/// truncated): the inverse of `parse_utc` to the second. The mock stamps heartbeats with it.
pub fn format_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1_000);
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{mo:02}-{d:02} {}", format_hms(secs))
}

/// The time of day of `secs` since the epoch, as `HH:MM:SS`.
pub fn format_hms(secs: i64) -> String {
    let tod = secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", tod / 3_600, (tod / 60) % 60, tod % 60)
}

/// Forward slashes, minus a Windows verbatim prefix.
fn display_slashes(path: &str) -> String {
    let p = path.replace('\\', "/");
    if let Some(rest) = p.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    if let Some(rest) = p.strip_prefix("//?/") {
        return rest.to_string();
    }
    p
}

fn starts_with_drive(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_bare_drive(p: &str) -> bool {
    p.len() == 2 && starts_with_drive(p)
}

/// `path` for display: forward slashes, no Windows verbatim prefix, and a leading `home`
/// shown as `~`. Home matches only at a path boundary, ignoring case only for a Windows
/// (drive-letter) path.
pub fn short_path(path: &str, home: Option<&str>) -> String {
    let p = display_slashes(path);
    let Some(home) = home.filter(|h| !h.is_empty()) else {
        return p;
    };
    let h = display_slashes(home).trim_end_matches('/').to_string();
    if h.is_empty() {
        return p;
    }
    let Some(head) = p.get(..h.len()) else {
        return p;
    };
    let rest = &p[h.len()..];
    let same = if starts_with_drive(&p) {
        head.to_lowercase() == h.to_lowercase()
    } else {
        head == h
    };
    if same && (rest.is_empty() || rest.starts_with('/')) {
        return format!("~{rest}");
    }
    p
}

/// A display path cut to its last `levels` folders (at least one) when it has more than
/// that below its root (`~`, a drive, a `//server/share`, or `/`); shallower paths come
/// back whole. Trailing slashes are dropped, except a bare drive's.
pub fn tail_path(path: &str, levels: i64) -> String {
    let keep = levels.max(1) as usize;
    let mut p = if path.chars().count() > 1 {
        path.trim_end_matches('/').to_string()
    } else {
        path.to_string()
    };
    if is_bare_drive(&p) && path.len() > p.len() {
        p.push('/');
    }

    let rest: Vec<&str> = if let Some(r) = p.strip_prefix("//") {
        r.split('/').skip(2).collect()
    } else if let Some(r) = p.strip_prefix('/') {
        r.split('/').collect()
    } else {
        let parts: Vec<&str> = p.split('/').collect();
        let rooted = parts[0] == "~" || is_bare_drive(parts[0]);
        if rooted {
            parts[1..].to_vec()
        } else {
            parts
        }
    };
    let rest: Vec<&str> = rest.into_iter().filter(|s| !s.is_empty()).collect();
    if rest.len() > keep {
        rest[rest.len() - keep..].join("/")
    } else {
        p
    }
}

/// The default `tail_path` depth.
pub const TAIL_LEVELS: i64 = 2;

/// `s` cut to `max` characters (not bytes) with `…` when it was longer.
pub fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_utc_formats_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_792_152_000_000), "2026-10-16 12:00:00");
        assert_eq!(format_utc(951_782_400_000), "2000-02-29 00:00:00");
    }

    #[test]
    fn format_utc_round_trips_through_parse_utc() {
        for ms in [1_792_152_000_000i64, 1_792_152_002_500, 1_709_164_799_000] {
            let back = parse_utc(Some(&format_utc(ms))).unwrap();
            assert_eq!(back, ms - ms.rem_euclid(1_000));
        }
    }

    const MB: f64 = 1024.0 * 1024.0;

    fn ms(iso: &str) -> i64 {
        parse_utc(Some(iso)).unwrap()
    }

    // formatBytes
    #[test]
    fn bytes_exact_under_1_kb() {
        assert_eq!(format_bytes(0.0), "0 B");
        assert_eq!(format_bytes(512.0), "512 B");
        assert_eq!(format_bytes(1023.0), "1023 B");
    }

    #[test]
    fn bytes_round_into_units_with_a_space() {
        assert_eq!(format_bytes(1024.0), "1.0 KB");
        assert_eq!(format_bytes(88.0 * MB), "88 MB");
        assert_eq!(format_bytes(1.5 * 1024.0 * MB), "1.5 GB");
    }

    #[test]
    fn bytes_drop_the_decimal_at_or_above_10() {
        assert_eq!(format_bytes(9.4 * MB), "9.4 MB");
        assert_eq!(format_bytes(10.6 * MB), "11 MB");
    }

    #[test]
    fn bytes_round_9_95_up_to_10() {
        assert_eq!(format_bytes(9.95 * MB), "10 MB");
    }

    #[test]
    fn bytes_em_dash_for_invalid_input() {
        assert_eq!(format_bytes(-1.0), "—");
        assert_eq!(format_bytes(f64::NAN), "—");
    }

    // formatCpu
    #[test]
    fn cpu_always_shows_one_decimal() {
        assert_eq!(format_cpu(0.0), "0.0%");
        assert_eq!(format_cpu(1.0), "1.0%");
        assert_eq!(format_cpu(12.34), "12.3%");
    }

    #[test]
    fn cpu_em_dash_for_invalid_input() {
        assert_eq!(format_cpu(-1.0), "—");
        assert_eq!(format_cpu(f64::NAN), "—");
    }

    // formatRate
    #[test]
    fn rate_appends_per_second() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(1536.0), "1.5 KB/s");
        assert_eq!(format_rate(5.0 * MB), "5.0 MB/s");
    }

    #[test]
    fn rate_em_dash_for_invalid_input() {
        assert_eq!(format_rate(-1.0), "—");
        assert_eq!(format_rate(f64::NAN), "—");
    }

    // formatUptime
    #[test]
    fn uptime_formats_seconds_minutes_hours_and_days() {
        assert_eq!(format_uptime(45 * 1000), "45s");
        assert_eq!(format_uptime(3 * 60 * 1000 + 4 * 1000), "3m 4s");
        assert_eq!(format_uptime((3 * 60 + 12) * 60 * 1000), "3h 12m");
        assert_eq!(
            format_uptime(((2 * 24 + 5) * 60 + 7) * 60 * 1000),
            "2d 5h 7m"
        );
    }

    // formatAgo
    #[test]
    fn ago_reads_sqlite_zoneless_timestamps_as_utc() {
        let now = ms("2026-10-16T12:00:00Z");
        assert_eq!(
            format_ago(Some("2026-10-16 11:55:00"), now).as_deref(),
            Some("5m")
        );
        assert_eq!(
            format_ago(Some("2026-10-16 09:00:00"), now).as_deref(),
            Some("3h")
        );
        assert_eq!(
            format_ago(Some("2026-10-14 11:00:00"), now).as_deref(),
            Some("2d")
        );
    }

    #[test]
    fn ago_honours_an_explicit_zone() {
        let now = ms("2026-10-16T12:00:00Z");
        assert_eq!(
            format_ago(Some("2026-10-16T11:30:00Z"), now).as_deref(),
            Some("30m")
        );
        assert_eq!(
            format_ago(Some("2026-10-16T13:30:00+02:00"), now).as_deref(),
            Some("30m")
        );
    }

    #[test]
    fn ago_says_now_under_a_minute_or_ahead_of_the_clock() {
        let now = ms("2026-10-16T12:00:00Z");
        assert_eq!(
            format_ago(Some("2026-10-16 11:59:30"), now).as_deref(),
            Some("now")
        );
        assert_eq!(
            format_ago(Some("2026-10-16 12:05:00"), now).as_deref(),
            Some("now")
        );
    }

    #[test]
    fn ago_is_none_for_an_empty_or_unparseable_time() {
        let now = ms("2026-10-16T12:00:00Z");
        assert_eq!(format_ago(Some(""), now), None);
        assert_eq!(format_ago(None, now), None);
        assert_eq!(format_ago(Some("yesterday"), now), None);
    }

    // parseUtc
    #[test]
    fn parse_utc_reads_zoneless_as_utc_and_zoned_as_given() {
        // 2026-10-16T12:00:00Z, computed independently: 20742 days since the epoch.
        let noon = (20_742 * 86_400 + 12 * 3600) * 1000;
        assert_eq!(parse_utc(Some("2026-10-16 12:00:00")), Some(noon));
        assert_eq!(parse_utc(Some("2026-10-16T14:00:00+02:00")), Some(noon));
        assert_eq!(parse_utc(Some("")), None);
        assert_eq!(parse_utc(Some("nope")), None);
    }

    #[test]
    fn parse_utc_extras_fractions_compact_offsets_and_bad_dates() {
        assert_eq!(parse_utc(Some("1970-01-01T00:00:00.25Z")), Some(250));
        assert_eq!(parse_utc(Some("1970-01-01T01:00:00+0100")), Some(0));
        assert_eq!(parse_utc(Some("1969-12-31 23:59:59")), Some(-1000));
        assert_eq!(parse_utc(Some("2026-02-30 00:00:00")), None);
        assert!(parse_utc(Some("2024-02-29 00:00:00")).is_some());
    }

    #[test]
    fn to_fixed_rounds_ties_away_from_zero_like_js() {
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(1.005, 2), "1.00"); // 1.005 is 1.00499… as a double
        assert_eq!(to_fixed(9.96, 1), "10.0");
        assert_eq!(to_fixed(-0.25, 1), "-0.3");
        assert_eq!(to_fixed(-0.01, 1), "0.0");
        assert_eq!(to_fixed(12.0, 0), "12");
    }

    // shortPath
    #[test]
    fn short_path_shows_a_leading_home_as_tilde() {
        assert_eq!(
            short_path("C:\\Users\\me\\repos\\proj", Some("C:\\Users\\me")),
            "~/repos/proj"
        );
        assert_eq!(
            short_path("/Users/me/repos/proj", Some("/Users/me/")),
            "~/repos/proj"
        );
        assert_eq!(short_path("/Users/me", Some("/Users/me")), "~");
    }

    #[test]
    fn short_path_ignores_case_for_windows_paths_only() {
        assert_eq!(short_path("c:/users/ME/x", Some("C:\\Users\\me")), "~/x");
        assert_eq!(
            short_path("/home/Bob/proj", Some("/home/bob")),
            "/home/Bob/proj"
        );
    }

    #[test]
    fn short_path_only_matches_home_at_a_boundary() {
        assert_eq!(
            short_path("/Users/meg/x", Some("/Users/me")),
            "/Users/meg/x"
        );
    }

    #[test]
    fn short_path_leaves_other_paths_alone_apart_from_slashes() {
        assert_eq!(
            short_path("D:\\repos\\proj", Some("C:\\Users\\me")),
            "D:/repos/proj"
        );
        assert_eq!(short_path("D:\\repos", None), "D:/repos");
        assert_eq!(short_path("/x", Some("")), "/x");
    }

    #[test]
    fn short_path_drops_a_windows_verbatim_prefix() {
        assert_eq!(
            short_path("\\\\?\\C:\\Users\\me\\proj", Some("C:\\Users\\me")),
            "~/proj"
        );
        assert_eq!(short_path("\\\\?\\D:\\repos\\proj", None), "D:/repos/proj");
        assert_eq!(
            short_path("\\\\?\\UNC\\srv\\share\\a", None),
            "//srv/share/a"
        );
    }

    // tailPath
    #[test]
    fn tail_path_keeps_a_root_plus_two_folders_whole() {
        assert_eq!(tail_path("D:/scratch", TAIL_LEVELS), "D:/scratch");
        assert_eq!(tail_path("D:/repos/proj", TAIL_LEVELS), "D:/repos/proj");
        assert_eq!(tail_path("~/oss/some-tool", TAIL_LEVELS), "~/oss/some-tool");
        assert_eq!(tail_path("/a/b", TAIL_LEVELS), "/a/b");
        assert_eq!(tail_path("//srv/share/a/b", TAIL_LEVELS), "//srv/share/a/b");
    }

    #[test]
    fn tail_path_cuts_deeper_paths_to_their_last_two_folders() {
        assert_eq!(
            tail_path("C:/Users/x/src/repos/shared-tools", TAIL_LEVELS),
            "repos/shared-tools"
        );
        assert_eq!(tail_path("D:/repos/proj/x", TAIL_LEVELS), "proj/x");
        assert_eq!(tail_path("~/a/b/c", TAIL_LEVELS), "b/c");
        assert_eq!(tail_path("/a/b/c", TAIL_LEVELS), "b/c");
        assert_eq!(tail_path("//srv/share/a/b/c", TAIL_LEVELS), "b/c");
    }

    #[test]
    fn tail_path_drops_trailing_slashes_except_a_bare_drives() {
        assert_eq!(tail_path("D:/repos/", TAIL_LEVELS), "D:/repos");
        assert_eq!(tail_path("D:/repos/proj/x/", TAIL_LEVELS), "proj/x");
        assert_eq!(tail_path("D:/", TAIL_LEVELS), "D:/");
    }

    #[test]
    fn tail_path_handles_bare_roots_and_empty_input() {
        assert_eq!(tail_path("~", TAIL_LEVELS), "~");
        assert_eq!(tail_path("/", TAIL_LEVELS), "/");
        assert_eq!(tail_path("D:", TAIL_LEVELS), "D:");
        assert_eq!(tail_path("", TAIL_LEVELS), "");
    }

    #[test]
    fn tail_path_keeps_at_least_one_folder() {
        assert_eq!(tail_path("D:/a/b/c", 0), "c");
        assert_eq!(tail_path("D:/a/b/c", -1), "c");
    }

    #[test]
    fn tail_path_takes_a_levels_override() {
        assert_eq!(tail_path("D:/repos/proj", 1), "proj");
        assert_eq!(
            tail_path("C:/Users/x/src/repos/shared-tools", 3),
            "src/repos/shared-tools"
        );
    }

    #[test]
    fn plural_adds_s_unless_one() {
        assert_eq!(plural(1, "prompt"), "prompt");
        assert_eq!(plural(0, "prompt"), "prompts");
        assert_eq!(plural(2, "prompt"), "prompts");
    }

    // A cut counts characters, never bytes, and leaves a short string alone.
    #[test]
    fn cut_chars_counts_characters() {
        assert_eq!(cut_chars("abcdef", 3), "abc…");
        assert_eq!(cut_chars("abc", 3), "abc");
        assert_eq!(cut_chars("😀😀😀😀", 2), "😀😀…");
    }
}
