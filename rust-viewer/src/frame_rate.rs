#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameSample {
    pub fps: f64,
    pub mean_submit_ms: Option<f64>,
}

pub(crate) struct FrameRate {
    since_ms: f64,
    submitted: u32,
    submit_ms: f64,
}

impl FrameRate {
    pub(crate) fn start(now_ms: f64) -> Self {
        Self {
            since_ms: now_ms,
            submitted: 0,
            submit_ms: 0.0,
        }
    }

    pub(crate) fn submit(&mut self, duration_ms: f64) {
        if duration_ms.is_finite() && duration_ms >= 0.0 {
            self.submitted = self.submitted.saturating_add(1);
            self.submit_ms += duration_ms;
        }
    }

    pub(crate) fn sample(&mut self, now_ms: f64) -> Option<FrameSample> {
        let elapsed = now_ms - self.since_ms;
        if !elapsed.is_finite() || elapsed <= 0.0 {
            return None;
        }
        let n = f64::from(self.submitted);
        let sample = FrameSample {
            fps: n * 1000.0 / elapsed,
            mean_submit_ms: (n > 0.0).then(|| self.submit_ms / n),
        };
        *self = Self::start(now_ms);
        Some(sample)
    }
}

pub(crate) const HISTORY: usize = 48;

/// SVG polyline coordinates for a single metric. A missing measurement leaves a gap.
pub(crate) fn trace(samples: impl ExactSizeIterator<Item = Option<f64>>, ceiling: f64) -> String {
    use std::fmt::Write as _;
    let mut trace = String::new();
    let offset = HISTORY.saturating_sub(samples.len());
    let mut connected = false;
    for (i, value) in samples.enumerate() {
        if let Some(value) = value {
            let verb = if connected { 'L' } else { 'M' };
            let y = 23.0 - 21.0 * (value / ceiling).clamp(0.0, 1.0);
            let x = 0.5 + (offset + i) as f64 * 2.0;
            let _ = write!(trace, "{verb}{x:.1},{y:.1}h0.01");
            connected = true;
        } else {
            connected = false;
        }
    }
    trace
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_draws_and_wall_time_and_distinguishes_idle() {
        let mut rate = FrameRate::start(100.0);
        for i in 0..40 {
            rate.submit(if i % 2 == 0 { 0.25 } else { 0.75 });
        }
        rate.submit(f64::NAN);
        let sample = rate.sample(900.0).unwrap();
        assert_eq!(sample.fps, 50.0);
        assert_eq!(sample.mean_submit_ms, Some(0.5));
        assert!(rate.sample(900.0).is_none());
        let idle = rate.sample(1400.0).unwrap();
        assert_eq!(idle.fps, 0.0);
        assert_eq!(idle.mean_submit_ms, None);
    }

    #[test]
    fn right_aligns_trace_and_keeps_missing_intervals_as_gaps() {
        assert_eq!(
            trace([Some(60.0), None, Some(0.0)].into_iter(), 60.0),
            "M90.5,2.0h0.01M94.5,23.0h0.01"
        );
        assert!(trace([None].into_iter(), 60.0).is_empty());
    }
}
