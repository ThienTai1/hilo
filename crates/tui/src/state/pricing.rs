//! Pricing and usage calculations for the active endpoint.

use super::*;

impl TuiState {
    /// Pricing for the active endpoint, when it is a hosted model with known
    /// or configured rates.
    pub fn pricing(&self) -> Option<hilo_core::config::TokenPricing> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.name == self.endpoint)
            .and_then(|endpoint| endpoint.pricing)
    }

    /// Estimated cost for an input/output token pair on the active endpoint.
    pub fn format_usage_cost(&self, input: u64, output: u64) -> Option<String> {
        let pricing = self.pricing()?;
        if input == 0 && output == 0 {
            return None;
        }
        Some(format_estimated_cost(pricing.estimate(input, output)))
    }

    /// Estimated cost of the current/last turn.
    pub fn turn_cost(&self) -> Option<String> {
        let input = self.turn_usage.input_tokens.unwrap_or(0);
        let output = self.turn_usage.output_tokens.unwrap_or(0);
        self.format_usage_cost(input, output)
    }

    /// Estimated cost across completed turns in this session.
    pub fn session_cost(&self) -> Option<String> {
        let metrics = &self.session_metrics;
        self.format_usage_cost(metrics.input_tokens, metrics.output_tokens)
    }

    /// Whether any tool call is currently executing.
    pub fn tool_running(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.speaker == Speaker::Tool && entry.tool_status().is_active())
    }
}
