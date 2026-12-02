//! Pipeline-worker receipts. A successful exit alone never proves a build.
#![cfg_attr(not(windows), allow(dead_code))]

#[derive(Debug, PartialEq)]
pub(crate) struct Made {
    pub(crate) index: usize,
    pub(crate) ms: f64,
    pub(crate) there: bool,
}

pub(crate) struct Receipts<'a> {
    expected: &'a [usize],
    completed: usize,
    active: Option<usize>,
}

impl<'a> Receipts<'a> {
    pub(crate) fn new(expected: &'a [usize]) -> Self {
        Self { expected, completed: 0, active: None }
    }

    pub(crate) fn completed(&self) -> usize { self.completed }

    pub(crate) fn line(&mut self, line: &str) -> Result<Option<Made>, String> {
        let words: Vec<_> = line.split_whitespace().collect();
        let Some(&kind) = words.first() else { return Ok(None) };
        if kind != "at" && kind != "made" { return Ok(None) }
        let bad = || format!("invalid pipeline worker receipt: {line}");
        let index = words.get(1).and_then(|n| n.parse::<usize>().ok()).ok_or_else(bad)?;
        if self.expected.get(self.completed) != Some(&index) { return Err(bad()) }
        if kind == "at" {
            if words.len() != 2 || self.active.is_some() { return Err(bad()) }
            self.active = Some(index);
            return Ok(None);
        }
        if words.len() != 4 || self.active != Some(index) { return Err(bad()) }
        let ms = words[2].parse::<f64>().ok().filter(|ms| ms.is_finite() && *ms >= 0.0).ok_or_else(bad)?;
        let there = match words[3] { "1" => true, "0" => false, _ => return Err(bad()) };
        self.completed += 1;
        self.active = None;
        Ok(Some(Made { index, ms, there }))
    }

    /// A crash during a named pipeline can be isolated and retried after
    /// skipping it. Startup/protocol failures must stop the pass instead.
    pub(crate) fn finish(&self, success: bool, why: String) -> Result<(usize, Option<String>), String> {
        if success && self.completed == self.expected.len() {
            return Ok((self.completed, None));
        }
        if !success && self.active == self.expected.get(self.completed).copied() && self.active.is_some() {
            return Ok((self.completed, Some(why)));
        }
        Err(format!("pipeline worker reported {}/{} results: {why}", self.completed, self.expected.len()))
    }
}

pub(crate) fn completion_stamp(fingerprint: &str) -> String {
    // Older passes also marked refused pipelines as done. Retry those
    // records without deleting shaders or the driver's own pipeline cache.
    format!("pso2-{fingerprint}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_acknowledged_ordered_results_count() {
        let mut r = Receipts::new(&[5, 9]);
        assert_eq!(r.line("an unrelated diagnostic").unwrap(), None);
        r.line("at 5").unwrap();
        assert_eq!(r.line("made 5 12.50 1").unwrap(), Some(Made { index: 5, ms: 12.5, there: true }));
        r.line("at 9").unwrap();
        assert!(!r.line("made 9 0.01 0").unwrap().unwrap().there);
        assert_eq!(r.finish(true, "exit 0".into()).unwrap(), (2, None));
    }

    #[test]
    fn exit_zero_without_results_is_an_error() {
        let r = Receipts::new(&[1, 2]);
        assert!(r.finish(true, "exit 0".into()).unwrap_err().contains("0/2"));
    }

    #[test]
    fn incomplete_success_does_not_skip_the_remainder() {
        let mut r = Receipts::new(&[1, 2]);
        r.line("at 1").unwrap(); r.line("made 1 3 1").unwrap();
        assert_eq!(r.completed(), 1);
        assert!(r.finish(true, "exit 0".into()).is_err());
    }

    #[test]
    fn only_a_started_pipeline_is_blamed_for_a_crash() {
        let mut r = Receipts::new(&[1, 2]);
        assert!(r.finish(false, "startup failed".into()).is_err());
        r.line("at 1").unwrap(); r.line("made 1 3 1").unwrap();
        assert!(r.finish(false, "exited between pipelines".into()).is_err());
        r.line("at 2").unwrap();
        assert_eq!(r.finish(false, "compiler crashed".into()).unwrap(), (1, Some("compiler crashed".into())));
    }

    #[test]
    fn duplicate_and_out_of_order_results_are_rejected() {
        let mut r = Receipts::new(&[1, 2]);
        assert!(r.line("at 2").is_err());
        assert!(r.line("made 1 1 1").is_err());
        r.line("at 1").unwrap();
        assert!(r.line("at 1").is_err());
        r.line("made 1 1 1").unwrap();
        assert!(r.line("made 1 1 1").is_err());
    }

    #[test]
    fn malformed_times_and_outcomes_are_rejected() {
        for line in ["made 1 NaN 1", "made 1 inf 1", "made 1 -1 1", "made 1 2 yes", "made 1 2 1 extra", "at nope"] {
            let mut r = Receipts::new(&[1]); r.line("at 1").unwrap();
            assert!(r.line(line).is_err(), "{line}");
            assert_eq!(r.completed(), 0);
        }
    }

    #[test]
    fn old_completion_records_are_not_trusted() {
        assert_eq!(completion_stamp("abc"), "pso2-abc");
        assert_ne!(completion_stamp("abc"), "abc");
    }
}
