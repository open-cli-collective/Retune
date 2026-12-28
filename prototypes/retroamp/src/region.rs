//! Dates and numbers, as they are written where the user lives.
use chrono::{DateTime, Datelike, Local, Timelike};
use icu_calendar::{types::RataDie, Gregorian};
use icu_datetime::{
    fieldsets::{MD, T, YM, YMD, YMDT},
    input::{Date, DateTime as Moment, Time},
    DateTimeFormatterLoadError, FixedCalendarDateTimeFormatter as Dates,
};
use icu_decimal::DecimalFormatter;
use icu_locale_core::Locale;

pub struct Region {
    day: Dates<Gregorian, MD>,
    month: Dates<Gregorian, YM>,
    date: Dates<Gregorian, YMD>,
    moment: Dates<Gregorian, YMDT>,
    time: Dates<Gregorian, T>,
    number: DecimalFormatter,
}

fn on(at: DateTime<Local>) -> Date<Gregorian> {
    // Both count the days from the start of the year 1.
    let day = RataDie::new(at.num_days_from_ce().into());
    Date::from_rata_die(day, Gregorian)
}

fn clock(at: DateTime<Local>) -> Time {
    let time = Time::try_new(at.hour() as u8, at.minute() as u8, 0, 0);
    time.unwrap_or(Time::start_of_day())
}

/// Between 2:05 and PM there is a space that many fonts do not have.
fn plain(text: impl ToString) -> String {
    text.to_string().replace('\u{202f}', " ")
}

impl Region {
    /// For a tag such as `de-AT`. One that is unknown gets what most of the world
    /// uses.
    pub fn new(tag: &str) -> Self {
        let locale = tag.parse().unwrap_or(Locale::UNKNOWN);
        Self::of(&locale).expect("the rules for every place are part of the program")
    }

    fn of(locale: &Locale) -> Result<Self, DateTimeFormatterLoadError> {
        Ok(Self {
            day: Dates::try_new(locale.into(), MD::medium())?,
            month: Dates::try_new(locale.into(), YM::medium())?,
            date: Dates::try_new(locale.into(), YMD::medium())?,
            moment: Dates::try_new(locale.into(), YMD::medium().with_time_hm())?,
            time: Dates::try_new(locale.into(), T::hm())?,
            number: DecimalFormatter::try_new(locale.into(), Default::default())
                .map_err(DateTimeFormatterLoadError::Data)?,
        })
    }

    /// Without its year.
    pub fn day(&self, at: DateTime<Local>) -> String {
        plain(self.day.format(&on(at)))
    }

    pub fn month(&self, at: DateTime<Local>) -> String {
        plain(self.month.format(&on(at)))
    }

    pub fn date(&self, at: DateTime<Local>) -> String {
        plain(self.date.format(&on(at)))
    }

    pub fn moment(&self, at: DateTime<Local>) -> String {
        let (date, time) = (on(at), clock(at));
        plain(self.moment.format(&Moment { date, time }))
    }

    pub fn time(&self, at: DateTime<Local>) -> String {
        plain(self.time.format(&clock(at)))
    }

    /// A number as Rust writes it, such as `1234.5`.
    pub fn number(&self, number: String) -> String {
        match number.parse() {
            Ok(number) => plain(self.number.format(&number)),
            Err(_) => number,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn dates_and_numbers_are_those_of_the_place() {
        let at = Local.with_ymd_and_hms(2026, 1, 9, 14, 5, 0).unwrap();
        let all = |tag| {
            let region = Region::new(tag);
            [
                region.day(at),
                region.month(at),
                region.date(at),
                region.moment(at),
                region.time(at),
                region.number("12345.6".into()),
            ]
        };
        let us = [
            "Jan 9",
            "Jan 2026",
            "Jan 9, 2026",
            "Jan 9, 2026, 2:05 PM",
            "2:05 PM",
            "12,345.6",
        ];
        assert_eq!(all("en"), us);
        assert_eq!(all("en-GB")[2], "9 Jan 2026");
        let german = [
            "9. Jan.",
            "01/2026",
            "09.01.2026",
            "09.01.2026, 14:05",
            "14:05",
            "12.345,6",
        ];
        assert_eq!(all("de"), german);
        assert_eq!(all("de-AT")[0], "9. Jän.");
        assert_eq!(all("de-CH")[5], "12'345.6");
        // Nobody is left without a date.
        assert!(!all("not a tag")[3].is_empty());
    }
}
