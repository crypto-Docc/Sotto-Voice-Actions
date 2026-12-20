//! Passive, one-attempt observation. Only fresh Windows audio evidence can
//! rearm the wake listener. Nothing here authorizes dispatch or a retry.
const EXPLICIT_OFF: u64 = 2_000;
const NO_SESSION: u64 = 3_000;
const NO_ACTIVITY_GRACE: u64 = 7_000;
const MAX_GAP: u64 = 900;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
    Off(u32),
    Other(u32),
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Wait,
    Ready,
    Rearm,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Watch {
    pid: Option<u32>,
    last_ms: Option<u64>,
    quiet: Option<(u64, Option<u32>)>,
    had_capture: bool,
    completed: bool,
}

impl Watch {
    pub(crate) fn for_panel(pid: u32) -> Self {
        Self {
            pid: Some(pid),
            ..Self::default()
        }
    }
    fn uncertain(&mut self) -> Outcome {
        self.quiet = None;
        Outcome::Uncertain
    }
    pub(crate) fn observe(
        &mut self,
        ms: u64,
        panel: Panel,
        audio: Result<(&'static str, Option<u32>), &'static str>,
    ) -> Outcome {
        if self.completed {
            return Outcome::Wait;
        }
        if let Some(last) = self.last_ms.replace(ms) {
            if ms < last || ms - last > MAX_GAP {
                return self.uncertain();
            }
        }
        let (active, pid) = match audio {
            Ok(("active", Some(p))) if p != 0 => (true, Some(p)),
            Ok(("inactive", Some(p))) if p != 0 => (false, Some(p)),
            Ok(("idle", None)) => (false, None),
            _ => return self.uncertain(),
        };
        // A changed process invalidates all earlier evidence and vetoes the
        // current shortcut. A new series of audio-only checks can still recover.
        let visible = match panel {
            Panel::Off(p) | Panel::Other(p) => Some(p),
            Panel::Missing => None,
        };
        if visible == Some(0) || (visible.is_some() && pid.is_some() && visible != pid) {
            return self.uncertain();
        }
        if let Some(p) = pid.or(visible) {
            let prior = self.pid.replace(p);
            if prior.is_some_and(|old| old != p) {
                return self.uncertain();
            }
        }
        if active {
            self.quiet = None;
            let first = !self.had_capture;
            self.had_capture = true;
            return if first { Outcome::Ready } else { Outcome::Wait };
        }
        // A disappearing endpoint or an audio error cannot be counted as a
        // quiet observation. An "idle" sample is a successful, empty scan.
        let since = match self.quiet {
            Some((t, owner)) if owner == pid => t,
            _ => {
                self.quiet = Some((ms, pid));
                ms
            }
        };
        let duration = if pid.is_some() {
            EXPLICIT_OFF
        } else {
            NO_SESSION
        };
        if ms - since >= duration && (self.had_capture || ms >= NO_ACTIVITY_GRACE) {
            self.completed = true;
            Outcome::Rearm
        } else {
            Outcome::Wait
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Outcome::*, Panel::*, *};
    type Audio = Result<(&'static str, Option<u32>), &'static str>;
    const ACTIVE: Audio = Ok(("active", Some(42)));
    const OFF: Audio = Ok(("inactive", Some(42)));
    const IDLE: Audio = Ok(("idle", None));
    #[test]
    fn live_trace_hidden_during_and_after_voice_never_needs_the_icon() {
        let mut w = Watch::for_panel(42);
        assert_eq!(w.observe(0, Other(42), OFF), Wait);
        assert_eq!(w.observe(300, Missing, ACTIVE), Ready);
        for ms in (600..=90_000).step_by(300) {
            assert_eq!(w.observe(ms, Missing, ACTIVE), Wait);
        }
        for ms in (90_300..=92_100).step_by(300) {
            assert_eq!(w.observe(ms, Missing, OFF), Wait);
        }
        assert_eq!(w.observe(92_300, Missing, OFF), Rearm);
        assert_eq!(w.observe(92_600, Off(42), OFF), Wait);
    }
    #[test]
    fn empty_scan_requires_three_seconds_and_no_active_capture() {
        let mut w = Watch::default();
        assert_eq!(w.observe(0, Missing, ACTIVE), Ready);
        for ms in (300..=3000).step_by(300) {
            assert_eq!(w.observe(ms, Missing, IDLE), Wait);
        }
        assert_eq!(w.observe(3300, Missing, IDLE), Rearm);
    }
    #[test]
    fn no_start_or_restored_lock_waits_out_grace() {
        for sample in [IDLE, OFF] {
            let mut w = Watch::default();
            for ms in (0..=6900).step_by(300) {
                assert_eq!(w.observe(ms, Missing, sample), Wait);
            }
            assert_eq!(w.observe(7000, Missing, sample), Rearm);
        }
    }
    #[test]
    fn active_capture_cannot_unlock_on_off_icon_or_intermittent_silence() {
        let mut w = Watch::default();
        assert_eq!(w.observe(0, Off(42), ACTIVE), Ready);
        for i in 1..500 {
            assert_eq!(
                w.observe(i * 300, Off(42), if i % 5 == 0 { ACTIVE } else { OFF }),
                Wait
            );
        }
    }
    #[test]
    fn ambiguity_is_temporary_but_never_evidence_of_release() {
        for (panel, audio) in [
            (Missing, Err("audio_read")),
            (Other(42), Ok(("inactive", Some(99)))),
            (Off(0), IDLE),
            (Missing, Ok(("active", None))),
            (Missing, Ok(("inactive", Some(0)))),
            (Missing, Ok(("idle", Some(42)))),
        ] {
            let mut w = Watch::default();
            assert_eq!(w.observe(0, Other(42), ACTIVE), Ready);
            for ms in (300..=2100).step_by(300) {
                assert_eq!(w.observe(ms, Missing, OFF), Wait);
            }
            for ms in (2400..=18000).step_by(300) {
                assert_eq!(w.observe(ms, panel, audio), Uncertain);
            }
            for ms in (18300..=20100).step_by(300) {
                assert_eq!(w.observe(ms, Missing, OFF), Wait);
            }
            assert_eq!(w.observe(20300, Missing, OFF), Rearm);
        }
    }
    #[test]
    fn clock_gaps_pid_changes_and_loss_of_session_reset_quiet_evidence() {
        let mut w = Watch::default();
        assert_eq!(w.observe(0, Missing, ACTIVE), Ready);
        assert_eq!(w.observe(300, Missing, OFF), Wait);
        assert_eq!(w.observe(2500, Missing, OFF), Uncertain);
        assert_eq!(w.observe(2400, Missing, OFF), Uncertain);
        let new = Ok(("inactive", Some(7)));
        assert_eq!(w.observe(2700, Missing, new), Uncertain);
        for ms in (3000..=4800).step_by(300) {
            assert_eq!(w.observe(ms, Missing, new), Wait);
        }
        for ms in (5100..=7800).step_by(300) {
            assert_eq!(w.observe(ms, Missing, IDLE), Wait);
        }
        assert_eq!(w.observe(8100, Missing, IDLE), Rearm);
    }
}
