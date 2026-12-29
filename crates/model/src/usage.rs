use crate::Reply;
use serde::{Deserialize, Serialize};

/// Raw counters may overlap. Never add cached or reasoning counts to the total.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Reported input token count.
    pub input: Option<u64>,
    /// Reported output token count.
    pub output: Option<u64>,
    /// Input tokens served from cache, if disclosed.
    pub cached_input: Option<u64>,
    /// Reasoning tokens, if disclosed.
    pub reasoning: Option<u64>,
    /// Provider total. Missing values are not silently estimated.
    pub total: Option<u64>,
}
impl Reply {
    /// Normalize usage counters across protocols while preserving unknown values.
    pub fn tokens(&self) -> Usage {
        let lookup = |fields: &[&str]| {
            fields
                .iter()
                .find_map(|path| self.usage.pointer(path)?.as_u64())
        };
        let mut usage = Usage {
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
        };
        // These protocols break out billable tokens that other providers
        // already include in their input/output totals.
        match self.protocol {
            crate::Protocol::Messages => {
                usage.input = usage
                    .input
                    .and_then(|n| n.checked_add(usage.cached_input.unwrap_or(0)))
                    .and_then(|n| {
                        n.checked_add(lookup(&["/cache_creation_input_tokens"]).unwrap_or(0))
                    });
            }
            crate::Protocol::Gemini => {
                usage.output = usage
                    .output
                    .and_then(|n| n.checked_add(usage.reasoning.unwrap_or(0)));
            }
            _ => {}
        }
        usage
    }
}

#[test]
fn normalize_disjoint_categories_without_duplicating_subsets() {
    use crate::Protocol;
    use serde_json::json;
    let usage = |protocol, raw| {
        let mut r = Reply::text(protocol, String::new());
        r.usage = raw;
        r.tokens()
    };
    let messages = usage(
        Protocol::Messages,
        json!({"input_tokens":9, "cache_read_input_tokens":3, "cache_creation_input_tokens":2}),
    );
    assert_eq!((messages.input, messages.cached_input), (Some(14), Some(3)));
    let gemini = usage(
        Protocol::Gemini,
        json!({"candidatesTokenCount":6, "thoughtsTokenCount":4}),
    );
    assert_eq!((gemini.output, gemini.reasoning), (Some(10), Some(4)));
    let responses = usage(
        Protocol::Responses,
        json!({"input_tokens":12, "input_tokens_details":{"cached_tokens":2}, "output_tokens":8,"output_tokens_details":{"reasoning_tokens":7}}),
    );
    assert_eq!((responses.input, responses.output), (Some(12), Some(8)));
    assert_eq!(
        usage(
            Protocol::Messages,
            json!({"input_tokens":u64::MAX, "cache_read_input_tokens":3})
        )
        .input,
        None
    );
}
