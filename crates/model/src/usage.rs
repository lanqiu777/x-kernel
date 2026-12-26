use crate::Reply;
use serde::{Deserialize, Serialize};

/// Raw counters may overlap. Never add cached or reasoning counts to the total.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached_input: Option<u64>,
    pub reasoning: Option<u64>,
    pub total: Option<u64>,
}
impl Reply {
    pub fn tokens(&self) -> Usage {
        let lookup = |fields: &[&str]| {
            fields
                .iter()
                .find_map(|path| self.usage.pointer(path)?.as_u64())
        };
        Usage {
            input: lookup(&["/input_tokens", "/prompt_tokens", "/promptTokenCount"]),
            output: lookup(&[
                "/output_tokens",
                "/completion_tokens",
                "/candidatesTokenCount",
            ]),
            cached_input: lookup(&[
                "/cache_read_input_tokens",
                "/prompt_cache_hit_tokens",
                "/input_tokens_details/cached_tokens",
                "/prompt_tokens_details/cached_tokens",
                "/cachedContentTokenCount",
            ]),
            reasoning: lookup(&[
                "/output_tokens_details/reasoning_tokens",
                "/completion_tokens_details/reasoning_tokens",
                "/thoughtsTokenCount",
            ]),
            total: lookup(&["/total_tokens", "/totalTokenCount"]),
        }
    }
}
