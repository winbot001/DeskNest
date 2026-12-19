//! Local wall-clock value and its Chinese display strings.

/// A local calendar date/time. `weekday` uses ISO numbering (1 = Monday ..
/// 7 = Sunday).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalTime {
    pub const fn weekday_cn(&self) -> &'static str {
        match self.weekday {
            1 => "星期一",
            2 => "星期二",
            3 => "星期三",
            4 => "星期四",
            5 => "星期五",
            6 => "星期六",
            7 => "星期日",
            _ => "",
        }
    }

    /// `HH:MM:SS`.
    pub fn time_text(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    /// `2026年12月19日 星期六`.
    pub fn date_text(&self) -> String {
        format!(
            "{}年{}月{}日 {}",
            self.year,
            self.month,
            self.day,
            self.weekday_cn()
        )
    }

    /// `12月19日 星期六`, compact enough for the titlebar.
    pub fn short_date_text(&self) -> String {
        format!("{}月{}日 {}", self.month, self.day, self.weekday_cn())
    }
}

#[cfg(test)]
mod tests {
    use super::LocalTime;

    fn saturday() -> LocalTime {
        LocalTime {
            year: 2026,
            month: 12,
            day: 19,
            weekday: 6,
            hour: 22,
            minute: 6,
            second: 9,
        }
    }

    #[test]
    fn formats_time_with_zero_padding() {
        assert_eq!(saturday().time_text(), "22:06:09");
        let midnight = LocalTime {
            hour: 0,
            minute: 0,
            second: 0,
            ..saturday()
        };
        assert_eq!(midnight.time_text(), "00:00:00");
    }

    #[test]
    fn formats_dates_in_chinese() {
        assert_eq!(saturday().date_text(), "2026年12月19日 星期六");
        assert_eq!(saturday().short_date_text(), "12月19日 星期六");
        let sunday = LocalTime {
            weekday: 7,
            ..saturday()
        };
        assert_eq!(sunday.weekday_cn(), "星期日");
        assert_eq!(
            LocalTime {
                weekday: 1,
                ..sunday
            }
            .weekday_cn(),
            "星期一"
        );
    }
}
