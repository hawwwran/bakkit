// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server times for the terminal. The API gives a deadline as Unix seconds
//! of the server's clock; a person reads a date.

/// `YYYY-MM-DD hh:mm:ss` in UTC, the form the server writes `received_at` in.
pub fn utc(unix_seconds: i64) -> String {
    let days = unix_seconds.div_euclid(86_400);
    let second_of_day = unix_seconds.rem_euclid(86_400);
    // Days to a date after Howard Hinnant's `civil_from_days`
    // (https://howardhinnant.github.io/date_algorithms.html): eras of 400
    // years that begin on 1 March, so that a leap day is the last of its year.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        second_of_day / 3600,
        second_of_day / 60 % 60,
        second_of_day % 60
    )
}

/// A deadline, or a dash where there is none.
pub fn utc_or_dash(unix_seconds: Option<i64>) -> String {
    unix_seconds.map_or_else(|| "-".to_owned(), utc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_seconds_become_the_utc_date_and_time() {
        for (seconds, expected) in [
            (0, "1970-01-01 00:00:00"),
            (-1, "1969-12-31 23:59:59"),
            (951_782_400, "2000-02-29 00:00:00"),
            (951_868_799, "2000-02-29 23:59:59"),
            (951_868_800, "2000-03-01 00:00:00"),
            (1_767_225_600, "2026-01-01 00:00:00"),
            (1_796_292_245, "2026-12-03 10:04:05"),
            // 2100 is not a leap year.
            (4_107_542_399, "2100-02-28 23:59:59"),
            (4_107_542_400, "2100-03-01 00:00:00"),
        ] {
            assert_eq!(utc(seconds), expected, "{seconds}");
        }
        assert_eq!(utc_or_dash(None), "-");
        assert_eq!(utc_or_dash(Some(0)), "1970-01-01 00:00:00");
    }
}
