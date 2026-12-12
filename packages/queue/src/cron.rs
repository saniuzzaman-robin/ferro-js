/// Zero-dependency 5-field cron expression parser & next-occurrence calculator.
/// Fields: `minute (0-59) hour (0-23) day-of-month (1-31) month (1-12) day-of-week (0-6, 7=Sun)`.

#[derive(Debug, Clone)]
pub struct CronSchedule {
    minutes: u64, // bits 0..59
    hours: u32,   // bits 0..23
    dom: u32,     // bits 1..31
    months: u16,  // bits 1..12
    dow: u8,      // bits 0..6 (0=Sun)
    dom_wildcard: bool,
    dow_wildcard: bool,
}

fn parse_field(field: &str, min: u32, max: u32, map_7_to_0: bool) -> Result<(u64, bool), String> {
    if field == "*" {
        let mut mask = 0u64;
        for v in min..=max {
            let bit = if map_7_to_0 && v == 7 { 0 } else { v };
            mask |= 1u64 << bit;
        }
        return Ok((mask, true));
    }

    let mut mask = 0u64;
    for part in field.split(',') {
        if part.is_empty() {
            return Err(format!("Empty segment in cron field '{field}'"));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let s: u32 = rhs
                    .parse()
                    .map_err(|_| format!("Invalid cron step '{rhs}'"))?;
                if s == 0 {
                    return Err("Cron step must be > 0".to_owned());
                }
                (lhs, s)
            }
            None => (part, 1),
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let s: u32 = a
                .parse()
                .map_err(|_| format!("Invalid cron value '{a}'"))?;
            let e: u32 = b
                .parse()
                .map_err(|_| format!("Invalid cron value '{b}'"))?;
            if s > e {
                return Err(format!("Cron range start > end in '{range_part}'"));
            }
            (s, e)
        } else {
            let v: u32 = range_part
                .parse()
                .map_err(|_| format!("Invalid cron value '{range_part}'"))?;
            if step > 1 {
                (v, max)
            } else {
                (v, v)
            }
        };

        let upper_bound = if map_7_to_0 { 7 } else { max };
        if start < min || end > upper_bound {
            return Err(format!(
                "Cron value out of bounds ({min}..={upper_bound}) in '{part}'"
            ));
        }

        let mut v = start;
        while v <= end {
            let bit = if map_7_to_0 && v == 7 { 0 } else { v };
            mask |= 1u64 << bit;
            v = v.saturating_add(step);
        }
    }

    if mask == 0 {
        return Err(format!("Cron field '{field}' matched no values"));
    }
    Ok((mask, false))
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

/// 1970-01-01 was a Thursday (4). Returns 0=Sunday .. 6=Saturday.
#[inline]
fn weekday_from_days(days_since_epoch: i64) -> u32 {
    (days_since_epoch + 4).rem_euclid(7) as u32
}

pub fn validate_tz_offset(tz_offset_min: i32) -> Result<(), String> {
    if !(-720..=840).contains(&tz_offset_min) {
        return Err(format!(
            "tzOffsetMinutes must be between -720 and 840, got {tz_offset_min}"
        ));
    }
    Ok(())
}

impl CronSchedule {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!(
                "Cron expression must have 5 fields (min hour dom month dow), got '{expr}'"
            ));
        }
        let (minutes, _) = parse_field(parts[0], 0, 59, false)?;
        let (hours, _) = parse_field(parts[1], 0, 23, false)?;
        let (dom, dom_wildcard) = parse_field(parts[2], 1, 31, false)?;
        let (months, _) = parse_field(parts[3], 1, 12, false)?;
        let (dow, dow_wildcard) = parse_field(parts[4], 0, 6, true)?;

        Ok(Self {
            minutes,
            hours: hours as u32,
            dom: dom as u32,
            months: months as u16,
            dow: dow as u8,
            dom_wildcard,
            dow_wildcard,
        })
    }

    /// Compute the next fire timestamp (Unix ms) strictly after `after_ms`,
    /// applying a fixed timezone offset in minutes (e.g., `360` for UTC+6).
    pub fn next_after_ms(&self, after_ms: i64, tz_offset_min: i32) -> Option<i64> {
        let offset_secs = i64::from(tz_offset_min) * 60;
        // Start at the next whole minute strictly after `after_ms`.
        let mut local_min = (after_ms.div_euclid(1000) + offset_secs).div_euclid(60) + 1;
        // Search up to 4 years (~2.1M minutes) to cover leap years safely.
        let max_local_min = local_min + 4 * 366 * 1440;

        while local_min <= max_local_min {
            let day = local_min.div_euclid(1440);
            let min_of_day = local_min.rem_euclid(1440) as u32;
            let hour = min_of_day / 60;
            let minute = min_of_day % 60;

            let (_year, month, dom) = civil_from_days(day);
            if (self.months & (1u16 << month)) == 0 {
                local_min = (day + 1) * 1440;
                continue;
            }

            let dow = weekday_from_days(day);
            let dom_ok = (self.dom & (1u32 << dom)) != 0;
            let dow_ok = (self.dow & (1u8 << dow)) != 0;
            let day_matches = if self.dom_wildcard && self.dow_wildcard {
                true
            } else if self.dom_wildcard {
                dow_ok
            } else if self.dow_wildcard {
                dom_ok
            } else {
                // Standard Vixie cron: if both DOM and DOW are restricted, either matches.
                dom_ok || dow_ok
            };

            if !day_matches {
                local_min = (day + 1) * 1440;
                continue;
            }

            // Jump to the next matching hour on this day via bitmask.
            let remaining_hours = self.hours >> hour;
            if remaining_hours == 0 {
                local_min = (day + 1) * 1440;
                continue;
            }
            let hour_delta = remaining_hours.trailing_zeros();
            if hour_delta > 0 {
                local_min = day * 1440 + i64::from(hour + hour_delta) * 60;
                continue;
            }

            // Jump to the next matching minute in this hour via bitmask.
            let remaining_mins = self.minutes >> minute;
            if remaining_mins == 0 {
                local_min = day * 1440 + i64::from(hour + 1) * 60;
                continue;
            }
            let min_delta = remaining_mins.trailing_zeros();
            let target_local_min = local_min + i64::from(min_delta);
            if target_local_min <= max_local_min {
                let utc_secs = target_local_min * 60 - offset_secs;
                return Some(utc_secs * 1000);
            }
            break;
        }
        None
    }
}
