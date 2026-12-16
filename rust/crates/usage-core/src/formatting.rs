use chrono::{DateTime, Datelike, Local, Timelike};

pub fn format_percent(fraction: f64) -> String {
    let clamped = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    format!("{}%", (clamped * 100.0).round() as u32)
}

pub fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000_000 {
        format!("{:.2}B", tokens as f64 / 1_000_000_000.0)
    } else if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

pub fn format_currency_usd(amount: f64) -> String {
    let safe = if amount.is_finite() { amount.max(0.0) } else { 0.0 };
    format!("${safe:.2}")
}

pub fn format_currency_compact(amount: f64) -> String {
    let safe = if amount.is_finite() { amount.max(0.0) } else { 0.0 };
    if safe >= 1000.0 {
        format!("${:.1}k", safe / 1000.0)
    } else if safe >= 100.0 {
        format!("${safe:.0}")
    } else if safe >= 10.0 {
        format!("${safe:.1}")
    } else {
        format!("${safe:.2}")
    }
}

pub fn format_countdown_seconds(seconds: u64, zh: bool) -> String {
    if seconds == 0 {
        return if zh {
            "已重置".to_string()
        } else {
            "Reset".to_string()
        };
    }

    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let mins = (seconds % 3_600) / 60;

    if days > 0 {
        if zh {
            format!("{days}天 {hours}小时")
        } else {
            format!("{days}d {hours}h")
        }
    } else if hours > 0 {
        if zh {
            format!("{hours}小时 {mins}分")
        } else {
            format!("{hours}h {mins}m")
        }
    } else if zh {
        format!("{mins}分")
    } else {
        format!("{mins}m")
    }
}

pub fn format_relative_age(seconds: f64, zh: bool) -> String {
    let sec = if seconds.is_finite() {
        seconds.max(0.0).round() as u64
    } else {
        0
    };
    if sec < 60 {
        return if zh {
            format!("{sec}秒前")
        } else {
            format!("{sec}s ago")
        };
    }
    let mins = sec / 60;
    if mins < 60 {
        return if zh {
            format!("{mins}分钟前")
        } else {
            format!("{mins}m ago")
        };
    }
    let hours = mins / 60;
    if hours < 24 {
        return if zh {
            format!("{hours}小时前")
        } else {
            format!("{hours}h ago")
        };
    }
    let days = hours / 24;
    if zh {
        format!("{days}天前")
    } else {
        format!("{days}d ago")
    }
}

pub fn format_day_key(dt: &DateTime<Local>) -> String {
    format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
}

const EN_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn format_month_day(dt: &DateTime<Local>, zh: bool) -> String {
    if zh {
        format!("{}月{}日", dt.month(), dt.day())
    } else {
        let mon = EN_MONTHS[(dt.month().saturating_sub(1) as usize).min(11)];
        format!("{mon} {}", dt.day())
    }
}

pub fn format_period_date_time(dt: &DateTime<Local>, zh: bool) -> String {
    if zh {
        format!(
            "{}月{}日 {:02}:{:02}",
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute()
        )
    } else {
        let mon = EN_MONTHS[(dt.month().saturating_sub(1) as usize).min(11)];
        format!("{mon} {}, {:02}:{:02}", dt.day(), dt.hour(), dt.minute())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tokens_and_currency_consistently() {
        assert_eq!(format_compact_tokens(89_120_000), "89.12M");
        assert_eq!(format_compact_tokens(14_200_000), "14.20M");
        assert_eq!(format_compact_tokens(950), "950");
        assert_eq!(format_currency_usd(186.2), "$186.20");
        assert_eq!(format_currency_compact(33.4), "$33.4");
        assert_eq!(format_currency_compact(1.25), "$1.25");
        assert_eq!(format_currency_compact(186.2), "$186");
    }

    #[test]
    fn formats_countdown_zh_and_en() {
        assert_eq!(
            format_countdown_seconds(2 * 3600 + 18 * 60, true),
            "2小时 18分"
        );
        assert_eq!(format_countdown_seconds(4 * 86400, true), "4天 0小时");
        assert_eq!(format_countdown_seconds(2 * 3600 + 18 * 60, false), "2h 18m");
    }
}
