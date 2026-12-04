use super::*;
use chrono::Datelike;
use std::collections::{BTreeMap, HashMap, HashSet};

fn ranked(counts: HashMap<&str, u64>) -> Vec<FileCount> {
    let mut files: Vec<_> = counts
        .into_iter()
        .map(|(file, count)| FileCount {
            file: file.into(),
            count,
        })
        .collect();
    files.sort_unstable_by(|a, b| b.count.cmp(&a.count).then_with(|| a.file.cmp(&b.file)));
    files
}

fn order(entries: &mut [Entry]) {
    entries.sort_unstable_by_key(|entry| (entry.report.time_ms, entry.id));
}

pub(super) fn unfinished(
    mut entries: Vec<Entry>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    order(&mut entries);
    let mut seen = HashSet::new();
    let mut resume = Vec::new();
    for entry in entries.iter().rev() {
        check_stop(ctx)?;
        ctx.progress();
        let report = &entry.report;
        if seen.insert(&report.file) && report.action == Action::Stopped && report.position_ms > 0 {
            resume.push(ResumePoint {
                file: report.file.clone(),
                position_ms: report.position_ms,
            });
        }
    }
    Ok(Response::Unfinished { entries: resume })
}

pub(super) fn most_skipped(
    entries: &[Entry],
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let mut counts = HashMap::new();
    for entry in entries {
        check_stop(ctx)?;
        ctx.progress();
        if matches!(entry.report.action, Action::Skipped { .. }) {
            *counts.entry(entry.report.file.as_str()).or_insert(0) += 1;
        }
    }
    Ok(Response::MostSkipped {
        files: ranked(counts),
    })
}

pub(super) fn stats(
    mut entries: Vec<Entry>,
    as_of_ms: u64,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let reference = date(as_of_ms)?;
    let year = reference.year();
    order(&mut entries);
    let mut latest = HashMap::<&str, (&PlayerReport, bool)>::new();
    let mut plays = HashMap::new();
    let mut year_plays = HashMap::new();
    let mut year_skips = 0;
    let mut year_ms = 0_u64;
    let mut weeks = BTreeMap::<_, u64>::new();
    let mut day_ids = HashSet::new();

    for entry in entries
        .iter()
        .take_while(|entry| entry.report.time_ms <= as_of_ms)
    {
        check_stop(ctx)?;
        ctx.progress();
        let report = &entry.report;
        let file = report.file.as_str();
        let when = date(report.time_ms)?;
        let this_year = when.year() == year;
        let previous = latest.get(file).copied();
        let playing = match report.action {
            Action::Played => true,
            Action::Skipped { .. } => previous.is_some_and(|(_, playing)| playing),
            Action::Paused | Action::Stopped => false,
        };
        latest.insert(file, (report, playing));

        if report.action == Action::Played
            && previous.is_none_or(|(report, _)| report.action == Action::Stopped)
        {
            *plays.entry(file).or_insert(0) += 1;
            if this_year {
                *year_plays.entry(file).or_insert(0) += 1;
            }
        }
        if this_year && matches!(report.action, Action::Skipped { .. }) {
            year_skips += 1;
        }
        if let Some((previous, true)) = previous
            && report.action != Action::Played
        {
            // Use the position before a seek so the jump does not count as play.
            let end = match report.action {
                Action::Skipped { from_ms } => from_ms,
                _ => report.position_ms,
            };
            let played_ms = end.saturating_sub(previous.position_ms);
            if played_ms > 0 {
                let week = when.iso_week();
                let total = weeks.entry((week.year(), week.week())).or_default();
                *total = total.saturating_add(played_ms);
                if this_year {
                    year_ms = year_ms.saturating_add(played_ms);
                }
            }
        }
        if !this_year && when.month() == reference.month() && when.day() == reference.day() {
            day_ids.insert(entry.id);
        }
    }

    let yearly_review = YearlyReview {
        year,
        plays: year_plays.values().sum(),
        skips: year_skips,
        played_ms: year_ms,
        most_played: ranked(year_plays),
    };
    let most_played = ranked(plays);
    let hours_per_week = weeks
        .into_iter()
        .map(|((iso_year, iso_week), played_ms)| Week {
            iso_year,
            iso_week,
            played_ms,
        })
        .collect();
    let mut on_this_day = Vec::new();
    for entry in entries {
        check_stop(ctx)?;
        ctx.progress();
        if day_ids.contains(&entry.id) {
            on_this_day.push(entry);
        }
    }
    Ok(Response::Stats {
        most_played,
        hours_per_week,
        yearly_review,
        on_this_day,
    })
}
