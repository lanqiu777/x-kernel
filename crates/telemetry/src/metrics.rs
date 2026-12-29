//! OpenTelemetry GenAI v0.1.0. Counter contributions are positive, modality
//! is never guessed, and no identifiers are attached as metric dimensions.
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram, Meter},
};

pub(super) struct Instruments {
    pub inference: Histogram<f64>,
    pub tool: Histogram<f64>,
    pub agent: Histogram<f64>,
    pub calls: [Histogram<u64>; 2],
    pub first: Histogram<f64>,
    pub interval: Histogram<f64>,
    pub decisions: Counter<u64>,
    pub inbox: Histogram<u64>,
    usage: [Counter<u64>; 5],
    distribution: [Histogram<u64>; 2],
}

impl Instruments {
    pub fn new(meter: Meter) -> Self {
        let seconds = |name| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_boundaries(vec![
                    0.001, 0.005, 0.01, 0.02, 0.04, 0.08, 0.16, 0.32, 0.64, 1.28, 2.56, 5.12,
                    10.24, 20.48, 40.96, 81.92, 163.84, 327.68,
                ])
                .build()
        };
        let counter = |name| meter.u64_counter(name).with_unit("{token}").build();
        let tokens = |name| {
            meter
                .u64_histogram(name)
                .with_unit("{token}")
                .with_boundaries((0..=22).map(|n| f64::from(1 << n)).collect())
                .build()
        };
        Self {
            inference: seconds("gen_ai.client.inference.duration"),
            tool: seconds("gen_ai.execute_tool.duration"),
            agent: seconds("gen_ai.invoke_agent.duration"),
            calls: [
                meter
                    .u64_histogram("gen_ai.invoke_agent.inference_calls")
                    .with_unit("{inference_call}")
                    .build(),
                meter
                    .u64_histogram("gen_ai.invoke_agent.tool_calls")
                    .with_unit("{tool_call}")
                    .build(),
            ],
            first: seconds("gen_ai.client.inference.time_to_first_chunk"),
            interval: seconds("gen_ai.client.inference.time_per_output_chunk"),
            usage: [
                counter("gen_ai.client.inference.usage.input_tokens"),
                counter("gen_ai.client.inference.usage.output_tokens"),
                counter("gen_ai.client.inference.usage.cache_read.input_tokens"),
                counter("gen_ai.client.inference.usage.cache_write.input_tokens"),
                counter("gen_ai.client.inference.usage.reasoning.output_tokens"),
            ],
            distribution: [
                tokens("gen_ai.client.inference.operation.input_tokens"),
                tokens("gen_ai.client.inference.operation.output_tokens"),
            ],
            decisions: meter.u64_counter("x_kernel.scheduler.decisions").build(),
            inbox: meter
                .u64_histogram("x_kernel.scheduler.inbox")
                .with_boundaries(vec![0., 1., 2., 4., 8., 16., 32., 64., 128., 256.])
                .build(),
        }
    }

    pub fn tokens(&self, counts: [Option<u64>; 5], attrs: &[KeyValue]) {
        let mut unknown = attrs.to_vec();
        unknown.push(KeyValue::new("gen_ai.token.modality", "unknown"));
        for (i, count) in counts.into_iter().enumerate() {
            let Some(n) = count else {
                continue;
            };
            if i < 2 {
                self.distribution[i].record(n, attrs);
            }
            if n > 0 {
                self.usage[i].add(n, if i == 4 { attrs } else { &unknown });
            }
        }
    }
}
