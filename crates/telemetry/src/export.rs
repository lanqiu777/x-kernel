//! Separate collector transport. The SDK's batch processors own synchronous
//! worker threads. Neither model credentials nor a model HTTP client is reused.
use super::{Remote, SCOPE};
use anyhow::{Result, ensure};
use opentelemetry::{logs::LoggerProvider, metrics::MeterProvider, trace::TracerProvider};
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response};
use opentelemetry_otlp::{
    LogExporter, MetricExporter, Protocol, RetryPolicy, SpanExporter, WithExportConfig,
    WithHttpConfig,
};
use opentelemetry_sdk::{
    Resource, logs::SdkLoggerProvider, metrics::SdkMeterProvider, trace::SdkTracerProvider,
};
use reqwest::{Url, blocking::Client};
use std::{io::Read, time::Duration};

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
struct Transport(Client);

#[async_trait::async_trait]
impl HttpClient for Transport {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let (parts, body) = request.into_parts();
        // The model host may inherit OTEL_EXPORTER_OTLP_HEADERS for a
        // different destination. Never copy those credentials to ours.
        let response = self
            .0
            .post(parts.uri.to_string())
            .header("content-type", "application/json")
            .body(body)
            .send()?;
        let mut reply = Response::builder().status(response.status());
        if let Some(headers) = reply.headers_mut() {
            *headers = response.headers().clone();
        }
        let mut data = Vec::new();
        response.take(MAX_REPLY + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_REPLY {
            return Err("oversized collector response".into());
        }
        Ok(reply.body(Bytes::from(data))?)
    }
}

fn endpoint(value: &str) -> Result<String> {
    let url = Url::parse(value)?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "OTLP endpoint cannot contain credentials, a query or a fragment"
    );
    ensure!(
        url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
        "use HTTPS for non-loopback OTLP endpoints"
    );
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub(super) fn build(service: &'static str, base: &str) -> Result<Remote> {
    let base = endpoint(base)?;
    // reqwest::blocking owns a private runtime, even for construction.
    let client = std::thread::spawn(|| {
        Client::builder()
            .timeout(TIMEOUT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
    })
    .join()
    .map_err(|_| anyhow::anyhow!("cannot start OTLP client"))??;
    macro_rules! exporter {
        ($kind:ty, $signal:literal) => {
            <$kind>::builder()
                .with_http()
                .with_http_client(Transport(client.clone()))
                .with_protocol(Protocol::HttpJson)
                .with_endpoint(format!("{base}/v1/{}", $signal))
                .with_retry_policy(RetryPolicy::disabled())
                .with_timeout(TIMEOUT)
                .build()?
        };
    }
    let resource = Resource::builder_empty().with_service_name(service).build();
    let trace = SdkTracerProvider::builder()
        .with_resource(resource.clone())
        .with_batch_exporter(exporter!(SpanExporter, "traces"))
        .build();
    let logs = SdkLoggerProvider::builder()
        .with_resource(resource.clone())
        .with_batch_exporter(exporter!(LogExporter, "logs"))
        .build();
    let metrics = SdkMeterProvider::builder()
        .with_resource(resource)
        .with_periodic_exporter(exporter!(MetricExporter, "metrics"))
        .build();
    let meter = metrics.meter(SCOPE);
    // The SDK defaults group short calls together. Use seconds throughout,
    // covering local tools and slow model streams without high-cardinality IDs.
    let durations = vec![
        0.001, 0.005, 0.01, 0.02, 0.04, 0.08, 0.16, 0.32, 0.64, 1.28, 2.56, 5.12, 10.24, 20.48,
        40.96, 81.92, 163.84, 327.68,
    ];
    let latency = meter
        .f64_histogram("gen_ai.client.operation.duration")
        .with_boundaries(durations.clone())
        .with_unit("s")
        .build();
    let tool_latency = meter
        .f64_histogram("x_kernel.tool.duration")
        .with_boundaries(durations)
        .with_unit("s")
        .build();
    let tokens = meter
        .u64_histogram("gen_ai.client.token.usage")
        .with_boundaries((0..=22).map(|n| f64::from(1 << n)).collect())
        .with_unit("{token}")
        .build();
    Ok(Remote {
        logger: logs.logger(SCOPE),
        tracer: trace.tracer(SCOPE),
        trace,
        logs,
        metrics,
        decisions: meter.u64_counter("x_kernel.scheduler.decisions").build(),
        inbox: meter
            .u64_histogram("x_kernel.scheduler.inbox")
            .with_boundaries(vec![0., 1., 2., 4., 8., 16., 32., 64., 128., 256.])
            .build(),
        latency,
        tokens,
        tool_latency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_private_or_tls_destination() {
        for value in [
            "http://example.org",
            "https://person:pass@example.org",
            "http://127.0.0.1:4318/?key=secret",
            "https://example.org/#fragment",
        ] {
            assert!(endpoint(value).is_err());
        }
        assert_eq!(endpoint("http://[::1]:4318/").unwrap(), "http://[::1]:4318");
        assert!(endpoint("https://collector.example.org").is_ok());
    }
}
