use std::time::Instant;

/// A structure, which is able to store the exact time of the last update.
pub struct DeltaTimeMeter {
    last_update: Instant,
    current: u64,
}

impl Default for DeltaTimeMeter {
    fn default() -> Self {
        Self {
            last_update: Instant::now(),
            current: 0,
        }
    }
}

impl DeltaTimeMeter {
    /// Creates a new delta-time instance.
    /// The instance will
    pub fn new() -> Self {
        Self::default()
    }

    /// Logs a new delta-time.
    pub fn update(&mut self) {
        self.current = self.last_update.elapsed().as_nanos() as u64;
        self.last_update = Instant::now()
    }

    pub fn get_seconds(&self) -> f64 {
        self.current as f64 / 1_000_000_000.
    }
}
