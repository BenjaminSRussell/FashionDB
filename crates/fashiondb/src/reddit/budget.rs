//! Request budget + RPM throttle (port of `reddit_db/request_budget.py`).

use std::time::{SystemTime, UNIX_EPOCH};

fn time_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone)]
pub struct RequestBudget {
    pub requests_per_minute: f64,
    pub daily_max: i64,
    count: i64,
    window_start: f64,
    window_count: i64,
    pub exhausted: bool,
}

impl RequestBudget {
    pub fn new(requests_per_minute: f64, daily_max: i64) -> Self {
        RequestBudget {
            requests_per_minute,
            daily_max,
            count: 0,
            window_start: time_now(),
            window_count: 0,
            exhausted: false,
        }
    }

    pub fn remaining_today(&self) -> i64 {
        (self.daily_max - self.count).max(0)
    }

    pub fn allow(&mut self) -> bool {
        if self.count >= self.daily_max {
            self.exhausted = true;
            return false;
        }
        true
    }

    /// Block for RPM spacing, then consume one slot; `false` when the daily budget is exhausted.
    /// `now` and `sleep` are injectable for tests.
    pub fn wait_turn(&mut self, now: Option<f64>, sleep: &mut dyn FnMut(f64)) -> bool {
        let mut now = now.unwrap_or_else(time_now);
        if !self.allow() {
            return false;
        }
        let rpm = self.requests_per_minute.max(0.01);
        let min_interval = 60.0 / rpm;
        if self.window_count == 0 {
            self.window_start = now;
        }
        let elapsed = now - self.window_start;
        if self.window_count as f64 >= rpm {
            let sleep_for = (60.0 - elapsed).max(0.0);
            if sleep_for > 0.0 {
                sleep(sleep_for);
                now += sleep_for;
            }
            self.window_start = now;
            self.window_count = 0;
        } else {
            let target = self.window_start + self.window_count as f64 * min_interval;
            let sleep_for = (target - now).max(0.0);
            if sleep_for > 0.0 {
                sleep(sleep_for);
            }
        }
        self.window_count += 1;
        self.count += 1;
        if self.count >= self.daily_max {
            self.exhausted = true;
        }
        true
    }

    /// Real-time variant that actually sleeps.
    pub fn wait_turn_real(&mut self) -> bool {
        self.wait_turn(None, &mut |s| {
            std::thread::sleep(std::time::Duration::from_secs_f64(s))
        })
    }
}
