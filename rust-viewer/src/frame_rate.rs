pub(crate) struct FrameRate {
    since_ms: f64,
    submitted: u32,
}

impl FrameRate {
    pub(crate) fn start(now_ms: f64) -> Self {
        Self {
            since_ms: now_ms,
            submitted: 0,
        }
    }

    pub(crate) fn submit(&mut self) {
        self.submitted = self.submitted.saturating_add(1);
    }

    pub(crate) fn sample(&mut self, now_ms: f64) -> Option<f64> {
        let elapsed = now_ms - self.since_ms;
        if !elapsed.is_finite() || elapsed <= 0.0 {
            return None;
        }
        let fps = f64::from(self.submitted) * 1000.0 / elapsed;
        *self = Self::start(now_ms);
        Some(fps)
    }
}

#[cfg(test)]
mod tests {
    use super::FrameRate;

    #[test]
    fn counts_submitted_frames_over_elapsed_time_and_reports_idle() {
        let mut rate = FrameRate::start(100.0);
        for _ in 0..40 {
            rate.submit();
        }
        assert_eq!(rate.sample(900.0), Some(50.0));
        assert_eq!(rate.sample(1400.0), Some(0.0));
        assert_eq!(rate.sample(1400.0), None);
    }
}
