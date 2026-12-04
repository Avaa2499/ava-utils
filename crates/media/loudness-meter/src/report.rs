use super::*;

#[derive(Default)]
pub(super) struct Report {
    timeline: Vec<LoudnessSample>,
    silences: Vec<Silence>,
    silence_start: Option<u64>,
    integrated: Option<f64>,
    range: Option<f64>,
    invalid: bool,
}

impl Report {
    /// Returns true for lines that can carry a decoder diagnostic.
    pub(super) fn read_line(&mut self, line: &str, ctx: &mut dyn Ctx<Response>) -> bool {
        if let Some(line) = filter_line(line, "[Parsed_ebur128_") {
            if line.starts_with("t:") {
                if let Some(sample) = sample(line) {
                    self.timeline.push(sample);
                    ctx.progress();
                } else {
                    self.invalid = true;
                }
            }
        } else if let Some(line) = filter_line(line, "[Parsed_silencedetect_") {
            if let Some(value) = line.strip_prefix("silence_start:") {
                self.invalid |= self.silence_start.is_some();
                self.silence_start = offset(value);
                self.invalid |= self.silence_start.is_none();
            } else if let Some(value) = line.strip_prefix("silence_end:") {
                match (self.silence_start.take(), offset(value)) {
                    (Some(start), Some(end)) if start <= end => self.silences.push(Silence {
                        start_offset_ms: start,
                        end_offset_ms: end,
                    }),
                    _ => self.invalid = true,
                }
            }
        } else if line.starts_with("I:") {
            self.integrated = number(field(line, "I:"));
        } else if line.starts_with("LRA:") {
            self.range = number(field(line, "LRA:")).filter(|range| *range >= 0.0);
        } else {
            return !line.is_empty();
        }
        false
    }

    pub(super) fn finish(self) -> Result<Response, Error> {
        if self.invalid || self.silence_start.is_some() {
            return Err(Error::InvalidReport);
        }
        Ok(Response {
            integrated_lufs: self.integrated.ok_or(Error::InvalidReport)?,
            loudness_range_lu: self.range.ok_or(Error::InvalidReport)?,
            timeline: self.timeline,
            silences: self.silences,
        })
    }
}

fn filter_line<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    Some(line.strip_prefix(prefix)?.split_once("] ")?.1)
}

fn sample(line: &str) -> Option<LoudnessSample> {
    let offset_ms = offset(field(line, "t:")?)?;
    let momentary = number(field(line, "M:"))?;
    let short_term = number(field(line, "S:"))?;
    Some(LoudnessSample {
        offset_ms,
        momentary_lufs: (offset_ms >= 400).then_some(momentary),
        short_term_lufs: (offset_ms >= 3_000).then_some(short_term),
    })
}

fn field<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    Some(line.split_once(label)?.1)
}

fn number(value: Option<&str>) -> Option<f64> {
    value?
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn offset(value: &str) -> Option<u64> {
    let ms = (number(Some(value))? * 1000.0).round();
    (ms >= 0.0 && ms < u64::MAX as f64).then_some(ms as u64)
}
