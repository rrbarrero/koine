use std::sync::Mutex;

use async_trait::async_trait;
use chrono::Utc;
use koine_protocol::telemetry::{Batch, Event};

use super::*;

/// Records batches; answers with `answer`, or never when `hang`.
#[derive(Default)]
struct Sink {
    batches: Mutex<Vec<Batch>>,
    answer: Mutex<Option<fn() -> SinkError>>,
    hang: AtomicBool,
}

#[async_trait]
impl TelemetrySink for Sink {
    async fn send(&self, batch: &Batch) -> Result<(), SinkError> {
        if self.hang.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        if let Some(answer) = *self.answer.lock().unwrap() {
            return Err(answer());
        }
        self.batches.lock().unwrap().push(batch.clone());
        Ok(())
    }
}

fn stop() -> Event {
    Event::Stop {
        at: Utc::now(),
        clean: true,
    }
}

fn sent(sink: &Sink) -> Vec<Batch> {
    sink.batches.lock().unwrap().clone()
}

#[tokio::test]
async fn events_go_in_batches_and_the_rest_on_finish() {
    let sink = Arc::new(Sink::default());
    let (t, task) = Telemetry::spawn_with(sink.clone(), 64, 3, Duration::from_secs(3600));
    for _ in 0..4 {
        t.record(stop());
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while sent(&sink).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(sent(&sink)[0].events.len(), 3, "a full batch goes at once");
    task.finish(Duration::from_secs(5)).await;
    let batches = sent(&sink);
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[1].events.len(), 1, "finish sends what is left");
}

#[tokio::test]
async fn a_partial_batch_goes_after_the_flush_interval() {
    let sink = Arc::new(Sink::default());
    let (t, _task) = Telemetry::spawn_with(sink.clone(), 64, 50, Duration::from_millis(50));
    t.record(stop());
    tokio::time::timeout(Duration::from_secs(5), async {
        while sent(&sink).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("sent without a full batch");
    assert_eq!(sent(&sink)[0].events.len(), 1);
}

#[tokio::test]
async fn a_full_queue_drops_and_counts_without_waiting() {
    let sink = Arc::new(Sink::default());
    sink.hang.store(true, Ordering::Relaxed);
    let (t, _task) = Telemetry::spawn_with(sink.clone(), 2, 1, Duration::from_secs(3600));
    let started = std::time::Instant::now();
    for _ in 0..1000 {
        t.record(stop());
    }
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(t.dropped() >= 990, "{}", t.dropped());
}

#[tokio::test]
async fn failed_batches_are_reported_as_lost_with_the_next_one() {
    let sink = Arc::new(Sink::default());
    *sink.answer.lock().unwrap() = Some(|| SinkError::Failed("koined down".into()));
    let (t, task) = Telemetry::spawn_with(sink.clone(), 64, 2, Duration::from_secs(3600));
    t.record(stop());
    t.record(stop());
    tokio::time::timeout(Duration::from_secs(5), async {
        while t.dropped() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    *sink.answer.lock().unwrap() = None;
    t.record(stop());
    task.finish(Duration::from_secs(5)).await;
    let batches = sent(&sink);
    assert_eq!(batches.len(), 1);
    assert_eq!((batches[0].events.len(), batches[0].dropped), (1, 2));
}

#[tokio::test]
async fn a_koined_without_telemetry_stops_the_sender() {
    let sink = Arc::new(Sink::default());
    *sink.answer.lock().unwrap() = Some(|| SinkError::Disabled);
    let (t, task) = Telemetry::spawn_with(sink.clone(), 64, 1, Duration::from_secs(3600));
    t.record(stop());
    tokio::time::timeout(Duration::from_secs(5), task.handle)
        .await
        .expect("the sender stops")
        .unwrap();
    t.record(stop());
    assert_eq!(t.dropped(), 0, "events are no longer queued or counted");
}

#[tokio::test]
async fn finish_gives_up_on_a_hung_koined() {
    let sink = Arc::new(Sink::default());
    sink.hang.store(true, Ordering::Relaxed);
    let (t, task) = Telemetry::spawn_with(sink, 64, 50, Duration::from_secs(3600));
    t.record(stop());
    let started = std::time::Instant::now();
    task.finish(Duration::from_millis(200)).await;
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_disabled_handle_records_nothing() {
    let t = Telemetry::disabled();
    t.record(stop());
    assert_eq!(t.dropped(), 0);
}
