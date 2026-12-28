//! Live text is a bounded preview. Only the journal can publish a final reply.
//! A slow subscriber can catch up from a single watch value without a token queue.
use crate::{api::ApiResult, sessions::Studio};
use anyhow::{Context, Result};
use axum::{
    extract::{Path, State},
    response::{
        Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::{Stream, stream};
use serde_json::json;
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::sync::watch;
use x_app::{Session, StreamEvent};
use x_kernel::Scope;
use x_model::Update;

const MAX_PREVIEW: usize = 128 * 1024;
#[derive(Default)]
pub struct Preview {
    key: Option<(u64, usize)>,
    text: String,
    summary: String,
    clipped: bool,
}
pub type Feed = watch::Receiver<Preview>;

impl Preview {
    fn accept(&mut self, event: &StreamEvent) {
        let key = Some((event.turn, event.round));
        if self.key != key || matches!(event.update, Update::Complete) {
            *self = Self {
                key,
                ..Self::default()
            };
        }
        if let Update::ReasoningSummary(fragment) = &event.update {
            let remaining = 16 * 1024 - self.summary.len();
            self.summary
                .push_str(&fragment[..fragment.floor_char_boundary(remaining.min(fragment.len()))]);
        }
        if let Update::Text(fragment) = &event.update
            && !self.clipped
        {
            let remaining = MAX_PREVIEW - self.text.len();
            let n = fragment.floor_char_boundary(remaining.min(fragment.len()));
            self.text.push_str(&fragment[..n]);
            self.clipped = n < fragment.len();
        }
    }
}

pub fn attach(session: &Session) -> Result<(Scope, Feed)> {
    let generation = session.generation().context("missing generation")?;
    let owner = generation.fork()?;
    let channel = generation.service::<Arc<x_kernel::Event<StreamEvent>>>()?;
    let (tx, rx) = watch::channel(Preview::default());
    channel.on(&owner, move |event| {
        if event.agent == 1 {
            tx.send_modify(|p| p.accept(event));
        }
    })?;
    Ok((owner, rx))
}

#[derive(Default)]
struct Cursor {
    key: Option<(u64, usize)>,
    offset: usize,
}
impl Cursor {
    fn frame(&mut self, p: &Preview) -> Event {
        let reset = self.key != p.key || self.offset > p.text.len();
        if reset {
            self.offset = 0;
        }
        let chunk = &p.text[self.offset..];
        self.offset = p.text.len();
        self.key = p.key;
        Event::default().data(
            json!({"type":if reset {"reset"} else {"append"},"text":chunk,"summary":p.summary,"clipped":p.clipped})
                .to_string(),
        )
    }
}

pub async fn events(
    State(s): State<Arc<Studio>>,
    Path(id): Path<String>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let mut feed = s.feed(&id).await?;
    if let Some(feed) = &mut feed {
        feed.mark_changed();
    }
    let shutdown = s.shutdown.clone();
    let stream = stream::unfold(
        (feed, Cursor::default(), shutdown),
        |(feed, mut cursor, stop)| async move {
            let mut rx = feed?;
            tokio::select! {
                _=stop.cancelled()=>return None,
                result=rx.changed()=>if result.is_err(){
                    let done=Event::default().data(r#"{"type":"end"}"#);
                    return Some((Ok(done),(None,cursor,stop)));
                }
            }
            // Bound the write frequency. No watch borrow lives across an await.
            tokio::time::sleep(Duration::from_millis(32)).await;
            let event = cursor.frame(&rx.borrow_and_update());
            Some((Ok(event), (Some(rx), cursor, stop)))
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[test]
fn preview_restarts_across_rounds_and_never_splits_unicode() {
    let mut preview = Preview::default();
    let mut event = StreamEvent {
        agent: 1,
        turn: 1,
        round: 0,
        update: Update::Text("网".repeat(MAX_PREVIEW)),
    };
    preview.accept(&event);
    assert!(preview.clipped && preview.text.len() <= MAX_PREVIEW);
    event.round = 1;
    event.update = Update::Text("下一轮".into());
    preview.accept(&event);
    assert!(!preview.clipped);
    assert_eq!(preview.text, "下一轮");
    event.update = Update::Complete;
    preview.accept(&event);
    assert!(preview.text.is_empty());
}
