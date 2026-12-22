use std::sync::{Mutex, PoisonError};

/// Money that one or more agents may spend, in US dollars. Requests to models
/// without a known price are not counted.
#[derive(Debug)]
pub struct Budget {
    limit: f64,
    spent: Mutex<f64>,
}

impl Budget {
    pub fn new(limit: f64) -> Self {
        Self::with_spent(limit, 0.0)
    }

    pub fn with_spent(limit: f64, spent: f64) -> Self {
        Self { limit, spent: Mutex::new(spent) }
    }

    pub fn spend(&self, cost: f64) {
        *self.spent.lock().unwrap_or_else(PoisonError::into_inner) += cost;
    }

    pub fn spent(&self) -> f64 {
        *self.spent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn limit(&self) -> f64 {
        self.limit
    }

    pub fn is_used_up(&self) -> bool {
        self.spent() >= self.limit
    }

    /// Time to come to an end.
    pub(crate) fn is_low(&self) -> bool {
        self.spent() >= self.limit * 0.8
    }
}
