//! Terminal progress bar in the style of the original `TerminalGraphics.h`
//! (`Events: [ 42%] [#####.....]`). Shown only when stderr is a terminal, so
//! logs and CI output stay clean.

use std::io::{IsTerminal, Write};

pub struct Progress {
    label: String,
    total: u64,
    last_pct: i64,
    enabled: bool,
    width: usize,
}

impl Progress {
    pub fn new(label: &str, total: u64) -> Progress {
        Progress {
            label: label.to_string(),
            total,
            last_pct: -1,
            enabled: total > 0 && std::io::stderr().is_terminal(),
            width: 50,
        }
    }

    /// Redraw when the percentage changed.
    pub fn update(&mut self, done: u64) {
        if !self.enabled {
            return;
        }
        let pct = ((100.0 * done as f64) / self.total as f64).clamp(0.0, 100.0) as i64;
        if pct == self.last_pct {
            return;
        }
        self.last_pct = pct;
        let filled = (self.width as i64 * pct / 100) as usize;
        let bar: String = (0..self.width)
            .map(|i| if i < filled { '#' } else { '.' })
            .collect();
        let mut e = std::io::stderr().lock();
        let _ = write!(e, "\r{}: [{pct:>3}%] [{bar}]", self.label);
        if pct >= 100 {
            let _ = writeln!(e);
        }
        let _ = e.flush();
    }

    /// End the line if the bar is still open.
    pub fn finish(&mut self) {
        if self.enabled && self.last_pct < 100 {
            self.update(self.total);
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.finish();
    }
}
