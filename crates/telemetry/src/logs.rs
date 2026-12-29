//! Only application event names cross the log facade. Never stringify arbitrary
//! dependency records, interpolated errors, prompts, arguments or responses.
use super::SIGNALS;
use log::{Level, Log, Metadata, Record};
use opentelemetry::{
    logs::{LogRecord, Logger, Severity},
    trace::SpanContext,
};
use serde_json::json;
use std::{
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Facade;

impl Log for Facade {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "x_kernel" && metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata())
            && let Some(name) = record.args().as_str()
            && name.len() <= 80
            && name.contains('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || matches!(b, b'.' | b'_'))
        {
            emit(record.level(), name, None, 0.0);
        }
    }

    fn flush(&self) {}
}

pub(super) fn emit(level: Level, event: &'static str, span: Option<&SpanContext>, seconds: f64) {
    let Some(signals) = SIGNALS.get() else { return };
    let now = SystemTime::now();
    if level <= signals.console {
        let record = json!({
            "time_unix_ms":now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "level":level.as_str(),"event":event,
            "trace_id":span.map(|s|s.trace_id().to_string()),
            "span_id":span.map(|s|s.span_id().to_string()),
            "duration_s":seconds
        });
        let _ = writeln!(std::io::stderr().lock(), "{record}");
    }
    if let Some(remote) = &signals.remote {
        let mut record = remote.logger.create_log_record();
        record.set_timestamp(now);
        record.set_event_name(event);
        record.set_body(event.into());
        record.set_severity_text(level.as_str());
        record.set_severity_number(match level {
            Level::Trace => Severity::Trace,
            Level::Debug => Severity::Debug,
            Level::Info => Severity::Info,
            Level::Warn => Severity::Warn,
            Level::Error => Severity::Error,
        });
        if let Some(cx) = span {
            record.set_trace_context(cx.trace_id(), cx.span_id(), Some(cx.trace_flags()));
            record.add_attribute("x_kernel.duration_s", seconds);
        }
        remote.logger.emit(record);
    }
}

pub(super) fn exception(name: &'static str, cx: &SpanContext, category: &'static str) {
    let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) else {
        return;
    };
    let mut record = remote.logger.create_log_record();
    record.set_event_name(name);
    record.set_timestamp(SystemTime::now());
    record.set_trace_context(cx.trace_id(), cx.span_id(), Some(cx.trace_flags()));
    record.set_severity_number(Severity::Warn);
    record.set_severity_text("WARN");
    record.add_attribute("exception.type", category);
    remote.logger.emit(record);
}

/// Emit only the whitelisted GenAI metadata; never attach input/output content.
pub(super) fn inference(cx: &SpanContext, fields: &[opentelemetry::KeyValue]) {
    use opentelemetry::Value;
    let Some(remote) = SIGNALS.get().and_then(|s| s.remote.as_ref()) else {
        return;
    };
    let mut record = remote.logger.create_log_record();
    record.set_timestamp(SystemTime::now());
    record.set_event_name("gen_ai.client.inference.operation.details");
    record.set_trace_context(cx.trace_id(), cx.span_id(), Some(cx.trace_flags()));
    record.set_severity_number(Severity::Debug);
    record.set_severity_text("DEBUG");
    for field in fields {
        let key = field.key.clone();
        match &field.value {
            Value::String(v) => record.add_attribute(key, v.to_string()),
            Value::I64(v) => record.add_attribute(key, *v),
            Value::F64(v) => record.add_attribute(key, *v),
            Value::Bool(v) => record.add_attribute(key, *v),
            _ => {}
        }
    }
    remote.logger.emit(record);
}
