use anyhow::Result;
use std::sync::Arc;
use std::time::Duration;

use super::ModelProvider;

const DEFAULT_TICK: Duration = Duration::from_secs(12);

pub struct CoachLoop {
    _provider: Arc<dyn ModelProvider>,
    _tick: Duration,
}

impl CoachLoop {
    pub fn new(provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            _provider: provider,
            _tick: DEFAULT_TICK,
        }
    }

    pub async fn run(&self) -> Result<()> {
        // TODO: 12-second cadence. On each tick, collect the latest transcript
        // window, call the live prompt with prompt caching enabled, validate the
        // strict JSON schema, and emit nudges to the session event bus.
        unimplemented!("coach loop not yet implemented")
    }
}
