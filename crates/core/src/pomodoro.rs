//! Pomodoro timer state machine: pure logic, unit-testable without a window.
//!
//! Classic cadence: 25 minutes of focus, 5 minutes of short break, and a
//! 15-minute long break after every fourth completed focus session. When a
//! phase reaches zero the next phase is loaded but stays paused so the user
//! decides when to continue; the caller plays the alarm on the returned event.

/// Number of focus sessions in a cycle before a long break.
pub const FOCUS_PER_CYCLE: u32 = 4;

/// One of the three pomodoro phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Focus,
    ShortBreak,
    LongBreak,
}

impl Phase {
    /// Tabs are shown in this order.
    pub const ALL: [Phase; 3] = [Phase::Focus, Phase::ShortBreak, Phase::LongBreak];

    pub const fn duration_secs(self) -> u32 {
        match self {
            Phase::Focus => 25 * 60,
            Phase::ShortBreak => 5 * 60,
            Phase::LongBreak => 15 * 60,
        }
    }

    pub const fn duration_ms(self) -> u32 {
        self.duration_secs() * 1000
    }

    pub const fn label(self) -> &'static str {
        match self {
            Phase::Focus => "专注",
            Phase::ShortBreak => "短休息",
            Phase::LongBreak => "长休息",
        }
    }

    pub const fn is_break(self) -> bool {
        !matches!(self, Phase::Focus)
    }
}

/// A phase that just ran to zero; drives the in-view notice and the alarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finished {
    /// The phase whose countdown reached zero.
    pub phase: Phase,
    /// The phase that is now loaded and ready to start.
    pub next: Phase,
}

impl Finished {
    pub const fn message(self) -> &'static str {
        match (self.phase, self.next) {
            (Phase::Focus, Phase::LongBreak) => "完成 4 个番茄！长休息 15 分钟，起来活动一下",
            (Phase::Focus, _) => "专注完成！短休息 5 分钟，喝口水吧",
            _ => "休息结束，准备开始下一个番茄",
        }
    }
}

/// Formats a whole number of seconds as `MM:SS` (minutes are not capped at 59).
pub fn format_mm_ss(total_secs: u32) -> String {
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}

/// Pomodoro timer state. Time is tracked in milliseconds so a rapidly ticking
/// UI stays accurate; the display rounds up to whole seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pomodoro {
    phase: Phase,
    running: bool,
    remaining_ms: u32,
    focus_done: u32,
    focus_ms: u32,
    cycle_done: u32,
    notice: Option<Finished>,
}

impl Default for Pomodoro {
    fn default() -> Self {
        Self::new()
    }
}

impl Pomodoro {
    pub fn new() -> Self {
        let phase = Phase::Focus;
        Self {
            phase,
            running: false,
            remaining_ms: phase.duration_ms(),
            focus_done: 0,
            focus_ms: 0,
            cycle_done: 0,
            notice: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn remaining_ms(&self) -> u32 {
        self.remaining_ms
    }

    /// Whole seconds left, rounded up so the display reads `25:00` at the start.
    pub fn remaining_secs(&self) -> u32 {
        self.remaining_ms.div_ceil(1000)
    }

    pub fn total_ms(&self) -> u32 {
        self.phase.duration_ms()
    }

    /// Completion of the current phase, 0.0..=100.0.
    pub fn progress(&self) -> f32 {
        let total = self.total_ms() as f32;
        if total <= 0.0 {
            0.0
        } else {
            (1.0 - self.remaining_ms as f32 / total).clamp(0.0, 1.0) * 100.0
        }
    }

    /// `MM:SS` countdown for the current phase.
    pub fn time_text(&self) -> String {
        format_mm_ss(self.remaining_secs())
    }

    /// True once the current phase has run past its first instant.
    pub fn is_started(&self) -> bool {
        self.remaining_ms < self.total_ms()
    }

    /// Completed focus sessions since the app started.
    pub fn focus_done(&self) -> u32 {
        self.focus_done
    }

    /// Completed focus minutes since the app started.
    pub fn focus_minutes(&self) -> u32 {
        self.focus_ms / 60_000
    }

    /// Focus sessions completed in the current cycle, 0..=FOCUS_PER_CYCLE.
    pub fn cycle_done(&self) -> u32 {
        self.cycle_done.min(FOCUS_PER_CYCLE)
    }

    /// Set when a phase just finished; cleared by the next user action.
    pub fn notice(&self) -> Option<Finished> {
        self.notice
    }

    /// The phase that will follow the current one if it completes.
    pub fn next_phase(&self) -> Phase {
        match self.phase {
            Phase::Focus => {
                if self.cycle_done + 1 >= FOCUS_PER_CYCLE {
                    Phase::LongBreak
                } else {
                    Phase::ShortBreak
                }
            }
            Phase::ShortBreak | Phase::LongBreak => Phase::Focus,
        }
    }

    /// Starts a paused countdown, or pauses a running one.
    pub fn toggle(&mut self) {
        if self.running {
            self.running = false;
        } else {
            self.running = true;
            self.notice = None;
        }
    }

    /// Stops the countdown and restores the current phase's full duration.
    pub fn reset(&mut self) {
        self.running = false;
        self.remaining_ms = self.phase.duration_ms();
        self.notice = None;
    }

    /// Abandons the current phase without counting it and loads the next one.
    pub fn skip(&mut self) {
        self.running = false;
        self.notice = None;
        let next = match self.phase {
            Phase::Focus => Phase::ShortBreak,
            Phase::ShortBreak => Phase::Focus,
            Phase::LongBreak => {
                self.cycle_done = 0;
                Phase::Focus
            }
        };
        self.load(next);
    }

    /// Picks a phase from the mode tabs and resets the countdown to it. The
    /// cycle counter stays as it is.
    pub fn select(&mut self, phase: Phase) {
        if self.phase == phase && !self.running && !self.is_started() && self.notice.is_none() {
            return;
        }
        self.running = false;
        self.notice = None;
        self.load(phase);
    }

    /// Advances a running countdown by `elapsed_ms`. Returns the finished
    /// phase once the countdown reaches zero and loads the next phase paused.
    pub fn tick(&mut self, elapsed_ms: u32) -> Option<Finished> {
        if !self.running || elapsed_ms == 0 {
            return None;
        }
        self.remaining_ms = self.remaining_ms.saturating_sub(elapsed_ms);
        if self.remaining_ms > 0 {
            return None;
        }
        let finished = self.phase;
        let next = match finished {
            Phase::Focus => {
                self.focus_done += 1;
                self.focus_ms = self.focus_ms.saturating_add(self.total_ms());
                self.cycle_done += 1;
                if self.cycle_done >= FOCUS_PER_CYCLE {
                    Phase::LongBreak
                } else {
                    Phase::ShortBreak
                }
            }
            Phase::ShortBreak => Phase::Focus,
            Phase::LongBreak => {
                self.cycle_done = 0;
                Phase::Focus
            }
        };
        self.running = false;
        self.load(next);
        let event = Finished {
            phase: finished,
            next,
        };
        self.notice = Some(event);
        Some(event)
    }

    fn load(&mut self, phase: Phase) {
        self.phase = phase;
        self.remaining_ms = phase.duration_ms();
    }
}

#[cfg(test)]
mod tests {
    use super::{FOCUS_PER_CYCLE, Finished, Phase, Pomodoro, format_mm_ss};

    #[test]
    fn starts_paused_on_a_full_focus_phase() {
        let timer = Pomodoro::new();
        assert_eq!(timer.phase(), Phase::Focus);
        assert!(!timer.is_running());
        assert!(!timer.is_started());
        assert_eq!(timer.remaining_secs(), 25 * 60);
        assert_eq!(timer.time_text(), "25:00");
        assert_eq!(timer.progress(), 0.0);
        assert_eq!(timer.notice(), None);
        assert_eq!(timer.focus_done(), 0);
        assert_eq!(timer.cycle_done(), 0);
        assert_eq!(timer.next_phase(), Phase::ShortBreak);
    }

    #[test]
    fn paused_timer_ignores_ticks_and_records_elapsed_time_while_running() {
        let mut timer = Pomodoro::new();
        assert_eq!(timer.tick(5_000), None);
        assert_eq!(timer.remaining_ms(), 1_500_000);

        timer.toggle();
        assert!(timer.is_running());
        assert_eq!(timer.tick(1_000), None);
        assert_eq!(timer.remaining_ms(), 1_499_000);
        assert_eq!(timer.remaining_secs(), 1499);
        assert_eq!(timer.time_text(), "24:59");
        assert!(timer.is_started());
        assert!((timer.progress() - 100.0 / 1500.0).abs() < 1e-3);

        timer.toggle();
        assert!(!timer.is_running());
        assert_eq!(timer.tick(10_000), None);
        assert_eq!(timer.remaining_ms(), 1_499_000);
    }

    #[test]
    fn focus_completion_counts_a_pomodoro_and_loads_a_short_break() {
        let mut timer = Pomodoro::new();
        timer.toggle();
        assert_eq!(timer.tick(1_499_999), None);
        assert_eq!(timer.remaining_secs(), 1);

        let event = timer.tick(1);
        assert_eq!(
            event,
            Some(Finished {
                phase: Phase::Focus,
                next: Phase::ShortBreak,
            })
        );
        assert!(!timer.is_running());
        assert_eq!(timer.phase(), Phase::ShortBreak);
        assert_eq!(timer.time_text(), "05:00");
        assert_eq!(timer.focus_done(), 1);
        assert_eq!(timer.focus_minutes(), 25);
        assert_eq!(timer.cycle_done(), 1);
        assert_eq!(timer.notice(), event);
        assert_eq!(timer.progress(), 0.0);
        // Loaded paused: stray ticks do nothing until the user continues.
        assert_eq!(timer.tick(1_000), None);
    }

    #[test]
    fn fourth_focus_completion_triggers_a_long_break_and_resets_the_cycle() {
        let mut timer = Pomodoro::new();
        for round in 1..=FOCUS_PER_CYCLE {
            assert_eq!(timer.phase(), Phase::Focus);
            timer.toggle();
            let event = timer.tick(Phase::Focus.duration_ms()).expect("focus ends");
            let expected_next = if round == FOCUS_PER_CYCLE {
                Phase::LongBreak
            } else {
                Phase::ShortBreak
            };
            assert_eq!(event.next, expected_next);
            assert_eq!(timer.cycle_done(), round);
            if expected_next == Phase::ShortBreak {
                timer.toggle();
                let brk = timer
                    .tick(Phase::ShortBreak.duration_ms())
                    .expect("break ends");
                assert_eq!(brk.next, Phase::Focus);
                assert_eq!(timer.phase(), Phase::Focus);
            }
        }
        assert_eq!(timer.phase(), Phase::LongBreak);
        assert_eq!(timer.time_text(), "15:00");
        assert_eq!(timer.focus_done(), 4);
        assert_eq!(timer.focus_minutes(), 100);
        assert_eq!(timer.next_phase(), Phase::Focus);
        assert_eq!(
            timer.notice().map(Finished::message),
            Some("完成 4 个番茄！长休息 15 分钟，起来活动一下")
        );

        timer.toggle();
        let event = timer
            .tick(Phase::LongBreak.duration_ms())
            .expect("long break ends");
        assert_eq!(event.next, Phase::Focus);
        assert_eq!(timer.phase(), Phase::Focus);
        assert_eq!(timer.cycle_done(), 0);
        assert_eq!(timer.focus_done(), 4);
        assert_eq!(
            timer.notice().map(Finished::message),
            Some("休息结束，准备开始下一个番茄")
        );
    }

    #[test]
    fn reset_restores_the_phase_and_clears_the_notice() {
        let mut timer = Pomodoro::new();
        timer.toggle();
        timer.tick(60_000);
        timer.reset();
        assert!(!timer.is_running());
        assert!(!timer.is_started());
        assert_eq!(timer.time_text(), "25:00");
        assert_eq!(timer.notice(), None);

        timer.toggle();
        timer.tick(Phase::Focus.duration_ms());
        assert!(timer.notice().is_some());
        timer.reset();
        assert_eq!(timer.notice(), None);
        assert_eq!(timer.phase(), Phase::ShortBreak);
        assert_eq!(timer.time_text(), "05:00");
    }

    #[test]
    fn skip_moves_on_without_counting_the_abandoned_phase() {
        let mut timer = Pomodoro::new();
        timer.toggle();
        timer.tick(30_000);
        timer.skip();
        assert!(!timer.is_running());
        assert_eq!(timer.phase(), Phase::ShortBreak);
        assert_eq!(timer.time_text(), "05:00");
        assert_eq!(timer.focus_done(), 0);
        assert_eq!(timer.focus_minutes(), 0);
        assert_eq!(timer.cycle_done(), 0);

        // Skipping the short break returns to focus.
        timer.skip();
        assert_eq!(timer.phase(), Phase::Focus);

        // Skipping a long break ends the cycle.
        timer.select(Phase::LongBreak);
        timer.skip();
        assert_eq!(timer.phase(), Phase::Focus);
        assert_eq!(timer.cycle_done(), 0);
    }

    #[test]
    fn selecting_a_phase_switches_and_stops_the_timer() {
        let mut timer = Pomodoro::new();
        timer.toggle();
        timer.tick(5_000);
        timer.select(Phase::ShortBreak);
        assert!(!timer.is_running());
        assert_eq!(timer.phase(), Phase::ShortBreak);
        assert_eq!(timer.time_text(), "05:00");
        assert_eq!(timer.focus_done(), 0);

        timer.select(Phase::LongBreak);
        assert_eq!(timer.phase(), Phase::LongBreak);
        assert_eq!(timer.time_text(), "15:00");

        // Re-selecting the same idle phase is a no-op; starting and pausing mid-way
        // then picking the phase again restarts it from the top.
        timer.select(Phase::LongBreak);
        timer.toggle();
        timer.tick(2_000);
        timer.select(Phase::LongBreak);
        assert!(!timer.is_running());
        assert_eq!(timer.time_text(), "15:00");
    }

    #[test]
    fn a_single_large_tick_completes_only_the_running_phase() {
        let mut timer = Pomodoro::new();
        timer.toggle();
        let event = timer.tick(10_000_000).expect("focus ends");
        assert_eq!(event.next, Phase::ShortBreak);
        assert!(!timer.is_running());
        assert_eq!(timer.phase(), Phase::ShortBreak);
        assert_eq!(timer.focus_done(), 1);
        assert_eq!(timer.time_text(), "05:00");
    }

    #[test]
    fn formats_mm_ss() {
        assert_eq!(format_mm_ss(0), "00:00");
        assert_eq!(format_mm_ss(59), "00:59");
        assert_eq!(format_mm_ss(60), "01:00");
        assert_eq!(format_mm_ss(1499), "24:59");
        assert_eq!(format_mm_ss(1500), "25:00");
        assert_eq!(format_mm_ss(3599), "59:59");
        assert_eq!(format_mm_ss(3600), "60:00");
    }
}
