const SECONDS_PER_DAY: i64 = 86_400;

pub fn utc_timestamp(unix: i64) -> String {
    let (year, month, day) = utc_date(unix);
    let (hour, minute, second) = utc_clock(unix);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn utc_date(unix: i64) -> (i64, i64, i64) {
    civil_from_days(unix.div_euclid(SECONDS_PER_DAY))
}

pub fn utc_clock(unix: i64) -> (i64, i64, i64) {
    let seconds = unix.rem_euclid(SECONDS_PER_DAY);
    (seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_renders_the_epoch_and_the_second_before_it() {
        assert_eq!(utc_timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_timestamp(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn utc_timestamp_renders_seconds() {
        assert_eq!(utc_timestamp(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(utc_timestamp(1_709_210_096), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn utc_timestamp_crosses_a_year_boundary() {
        assert_eq!(utc_timestamp(946_684_799), "1999-12-31T23:59:59Z");
    }

    #[test]
    fn utc_timestamp_has_a_leap_day_in_2000() {
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_timestamp(951_868_800), "2000-03-01T00:00:00Z");
    }

    #[test]
    fn utc_timestamp_has_no_leap_day_in_2100() {
        assert_eq!(utc_timestamp(4_107_542_399), "2100-02-28T23:59:59Z");
        assert_eq!(utc_timestamp(4_107_542_400), "2100-03-01T00:00:00Z");
    }
}
