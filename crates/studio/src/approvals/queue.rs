//! A grant is a single-use answer to one live invocation. Never serialize the
//! grant into a checkpoint. On restart an unresolved claim stays unresolved.
use super::Preview;
use crate::api::{ApiResult, Error};
use anyhow::Result;
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const WINDOW: Duration = Duration::from_secs(180);

#[derive(Default, Clone)]
pub(super) struct Queue(Arc<Mutex<Pending>>);

#[derive(Default)]
struct Pending {
    items: BTreeMap<String, Ticket>,
    // Global bound, private to the current process. No path or content history.
    events: VecDeque<(String, Value)>,
}

struct Ticket {
    session: String,
    preview: Preview,
    expires: Instant,
    answer: Option<oneshot::Sender<bool>>,
}

pub(super) struct Lease {
    queue: Queue,
    key: String,
    result: &'static str,
}

impl Lease {
    pub fn finish(&mut self, result: &'static str) {
        self.result = result;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut pending = self.queue.0.lock().unwrap();
        if let Some(ticket) = pending.items.remove(&self.key) {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            pending.events.push_front((
                ticket.session,
                json!({"id":self.key,"tool":ticket.preview.tool,"result":self.result,"at":now}),
            ));
            pending.events.truncate(128);
            log::info!(target:"x_kernel","approval.closed");
        }
    }
}

fn expired() -> Error {
    Error(StatusCode::CONFLICT, "审批已失效或已由其他页面处理")
}

impl Queue {
    pub fn view(&self, session: &str) -> Value {
        let pending = self.0.lock().unwrap();
        let now = Instant::now();
        let items: Vec<_> = pending
            .items
            .iter()
            .filter(|(_, item)| {
                item.session == session && item.answer.is_some() && item.expires > now
            })
            .map(|(id, item)| {
                let remaining_ms = item.expires.saturating_duration_since(now).as_millis();
                json!({"id":id,"preview":item.preview,"remaining_ms":remaining_ms})
            })
            .collect();
        let events: Vec<_> = pending
            .events
            .iter()
            .filter(|(id, _)| id == session)
            .map(|(_, event)| event)
            .take(12)
            .collect();
        json!({"pending":items,"events":events})
    }

    pub fn answer(&self, session: &str, key: &str, allow: bool) -> ApiResult<()> {
        let mut pending = self.0.lock().unwrap();
        let item = pending
            .items
            .get_mut(key)
            .filter(|t| t.session == session && t.expires > Instant::now())
            .ok_or_else(expired)?;
        item.answer
            .take()
            .ok_or_else(expired)?
            .send(allow)
            .map_err(|_| expired())?;
        if allow {
            log::info!(target:"x_kernel","approval.allowed");
        } else {
            log::info!(target:"x_kernel","approval.denied");
        }
        Ok(())
    }

    pub async fn request(
        &self,
        session: String,
        preview: Preview,
        stop: &CancellationToken,
    ) -> Result<std::result::Result<Lease, &'static str>> {
        let key = crate::random_hex::<16>()?;
        let (tx, rx) = oneshot::channel();
        let expires = Instant::now() + WINDOW;
        self.0.lock().unwrap().items.insert(
            key.clone(),
            Ticket {
                session,
                preview,
                expires,
                answer: Some(tx),
            },
        );
        let mut lease = Lease {
            queue: self.clone(),
            key,
            result: "interrupted",
        };
        log::info!(target:"x_kernel","approval.requested");
        let status = tokio::select! {
            biased;
            _=stop.cancelled()=>"cancelled",
            _=tokio::time::sleep_until(expires.into())=>"expired",
            response=rx=>match response{
                Ok(true)=>return Ok(Ok(lease)),
                Ok(false)=>"denied",
                Err(_)=>"cancelled",
            }
        };
        lease.finish(status);
        Ok(Err(status))
    }
}
