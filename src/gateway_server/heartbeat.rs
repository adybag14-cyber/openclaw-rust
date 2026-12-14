//! Authenticated v4 transport liveness is independent of the JSON tick
//! event. The writer measures grace from successful completion of the Ping,
//! and the reader accepts only an eligible Pong for the current attempt.
use super::*;
use futures_util::Sink;
use tokio::time::Instant;

const INTERVAL: Duration = Duration::from_secs(25);
const CONTROL_GRACE: Duration = Duration::from_secs(90);
const WRITE_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Legacy,
    Standard,
    ControlUi,
}

pub(super) struct Heartbeat {
    mode: Mode,
    waiting: AtomicU64,
}

impl Heartbeat {
    pub(super) fn new(wire: Wire, role: &str, client: Option<&str>) -> Self {
        // The browser copilot is explicitly not a Control UI heartbeat peer.
        let mode = if wire != Wire::V4 {
            Mode::Legacy
        } else if role == "operator" && client == Some("openclaw-control-ui") {
            Mode::ControlUi
        } else {
            Mode::Standard
        };
        Self {
            mode,
            waiting: AtomicU64::new(0),
        }
    }

    fn arm(&self, sequence: u64) -> Message {
        self.waiting.store(sequence, Ordering::Release);
        Message::Ping(if self.mode == Mode::ControlUi {
            (sequence as u32).to_be_bytes().to_vec()
        } else {
            Vec::new()
        })
    }

    pub(super) fn pong(&self, data: &[u8]) {
        let sequence = self.waiting.load(Ordering::Acquire);
        if sequence == 0 {
            return;
        }
        if self.mode == Mode::ControlUi
            && !data.is_empty()
            && data != (sequence as u32).to_be_bytes()
        {
            return;
        }
        // Never credit a late wake to the next Ping.
        let _ = self
            .waiting
            .compare_exchange(sequence, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    // Long-running RPCs must not mask a Pong. This pump runs alongside
    // the writer, never dispatches requests and hands off non-Pongs in
    // wire order. One queued frame + one pending send bounds read-ahead
    // to two MAX_PAYLOADs. A full queue deliberately backpressures TCP;
    // no extra application work or unbounded per-frame tasks.
    pub(super) async fn pump<R, E>(
        &self,
        source: Option<R>,
        frames: mpsc::Sender<Result<Message, E>>,
    ) where
        R: futures_util::Stream<Item = Result<Message, E>> + Unpin,
    {
        let Some(mut input) = source else {
            return std::future::pending().await;
        };
        while let Some(frame) = input.next().await {
            match frame {
                Ok(Message::Pong(data)) => self.pong(&data),
                other => {
                    if frames.send(other).await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    // Only the connection writer touches the sink. An unanswered peer or
    // blocked write releases its bounded event queue and wakes the reader.
    pub(super) async fn run<S>(&self, mut sink: S, mut queue: mpsc::Receiver<Message>)
    where
        S: Sink<Message> + Unpin,
    {
        let mut clock = tokio::time::interval_at(Instant::now() + INTERVAL, INTERVAL);
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut sequence = 0_u64;
        let mut deadline = None;
        loop {
            let message = tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if self.mode == Mode::ControlUi && deadline.is_some() => {
                    if self.waiting.load(Ordering::Acquire) != 0 {
                        return;
                    }
                    deadline = None;
                    continue;
                }
                _ = clock.tick(), if self.mode != Mode::Legacy => {
                    if self.waiting.load(Ordering::Acquire) != 0 {
                        if deadline.is_some_and(|until| Instant::now() >= until) {
                            return;
                        }
                        continue;
                    }
                    sequence = sequence.wrapping_add(1).max(1);
                    let ping = self.arm(sequence);
                    if !matches!(timeout(WRITE_TIMEOUT, sink.send(ping)).await, Ok(Ok(()))) {
                        return;
                    }
                    let grace = if self.mode == Mode::ControlUi { CONTROL_GRACE } else { INTERVAL };
                    deadline = Some(Instant::now() + grace);
                    continue;
                }
                frame = queue.recv() => match frame {
                    Some(message) => message,
                    None => return,
                },
            };
            if !matches!(timeout(WRITE_TIMEOUT, sink.send(message)).await, Ok(Ok(()))) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context as TaskContext, Poll};
    use tokio::task::yield_now;
    use tokio::time::advance;

    struct Fixture {
        frames: mpsc::Sender<Message>,
        writing: bool,
    }
    impl Sink<Message> for Fixture {
        type Error = ();
        fn poll_ready(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), ()>> {
            Poll::Ready(Ok(()))
        }
        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), ()> {
            self.frames.try_send(item).map_err(|_| ())
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), ()>> {
            if self.writing {
                Poll::Pending
            } else {
                Poll::Ready(Ok(()))
            }
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), ()>> {
            Poll::Ready(Ok(()))
        }
    }
    struct Peer {
        beat: Arc<Heartbeat>,
        frames: mpsc::Receiver<Message>,
        tx: mpsc::Sender<Message>,
        writer: tokio::task::JoinHandle<()>,
    }
    async fn peer(wire: Wire, id: &str, writing: bool) -> Peer {
        let beat = Arc::new(Heartbeat::new(wire, "operator", Some(id)));
        let (tx, rx) = mpsc::channel(4);
        let (capture, frames) = mpsc::channel(4);
        let worker = Arc::clone(&beat);
        let writer = tokio::spawn(async move {
            worker
                .run(
                    Fixture {
                        frames: capture,
                        writing,
                    },
                    rx,
                )
                .await
        });
        yield_now().await;
        Peer {
            beat,
            frames,
            tx,
            writer,
        }
    }
    async fn step(ms: u64) {
        advance(Duration::from_millis(ms)).await;
        yield_now().await;
    }
    #[tokio::test(start_paused = true)]
    async fn standard_pong_holds_one_interval_and_close_releases_the_writer() {
        let mut p = peer(Wire::V4, "cli", false).await;
        step(24_999).await;
        assert!(p.frames.try_recv().is_err());
        step(1).await;
        assert_eq!(p.frames.try_recv().unwrap(), Message::Ping(Vec::new()));
        p.beat.pong(&[7]);
        step(25_000).await;
        assert_eq!(p.frames.try_recv().unwrap(), Message::Ping(Vec::new()));
        step(24_999).await;
        assert!(!p.writer.is_finished());
        step(1).await;
        assert!(p.writer.is_finished());
        assert!(p.tx.is_closed());
        p.writer.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn parked_dispatch_still_sees_pongs_and_preserves_request_order() {
        let mut p = peer(Wire::V4, "openclaw-control-ui", false).await;
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 1])
        );
        let (wire, mut incoming) = mpsc::channel(4);
        let stream = futures_util::stream::poll_fn(move |cx| incoming.poll_recv(cx));
        wire.try_send(Ok::<_, ()>(Message::Text("first".into())))
            .unwrap();
        wire.try_send(Ok(Message::Pong(vec![0, 0, 0, 1]))).unwrap();
        wire.try_send(Ok(Message::Text("second".into()))).unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        let pump = Arc::clone(&p.beat);
        let reader = tokio::spawn(async move { pump.pump(Some(stream), tx).await });
        yield_now().await;
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 2])
        );
        wire.try_send(Ok(Message::Pong(vec![0, 0, 0, 2]))).unwrap();
        yield_now().await;
        // The second request is blocked until the first is dispatched.
        // Its following Pong cannot jump ahead of that bounded handoff.
        assert_eq!(p.beat.waiting.load(Ordering::Acquire), 2);
        assert_eq!(
            rx.recv().await.unwrap().unwrap(),
            Message::Text("first".into())
        );
        yield_now().await;
        assert_eq!(
            rx.recv().await.unwrap().unwrap(),
            Message::Text("second".into())
        );
        assert_eq!(p.beat.waiting.load(Ordering::Acquire), 0);
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 3])
        );
        drop(wire);
        reader.await.unwrap();
        drop(p.tx);
        p.writer.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn control_ui_must_echo_latest_ping_or_empty_and_has_extra_grace() {
        let mut p = peer(Wire::V4, "openclaw-control-ui", false).await;
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 1])
        );
        p.beat.pong(&[0, 0, 0, 1]);
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 2])
        );
        p.beat.pong(&[]);
        step(25_000).await;
        assert_eq!(
            p.frames.try_recv().unwrap(),
            Message::Ping(vec![0, 0, 0, 3])
        );
        p.beat.pong(&[0, 0, 0, 2]);
        step(89_999).await;
        assert!(p.frames.try_recv().is_err() && !p.writer.is_finished());
        step(1).await;
        assert!(p.writer.is_finished());
        assert!(p.tx.is_closed());
        p.writer.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn a_stalled_write_is_bounded_before_any_control_grace_begins() {
        let mut p = peer(Wire::V4, "openclaw-control-ui", true).await;
        step(25_000).await;
        assert!(matches!(p.frames.try_recv(), Ok(Message::Ping(_))));
        step(24_999).await;
        assert!(!p.writer.is_finished());
        step(1).await;
        assert!(p.writer.is_finished());
        p.writer.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn legacy_client_receives_no_injected_ping_and_browser_copilot_is_standard() {
        let mut legacy = peer(Wire::Legacy, "openclaw-control-ui", false).await;
        let mut copilot = peer(Wire::V4, "openclaw-browser-copilot", false).await;
        step(25_000).await;
        assert_eq!(
            copilot.frames.try_recv().unwrap(),
            Message::Ping(Vec::new())
        );
        assert!(legacy.frames.try_recv().is_err());
        legacy.tx.try_send(Message::Text("payload".into())).unwrap();
        yield_now().await;
        assert_eq!(
            legacy.frames.try_recv().unwrap(),
            Message::Text("payload".into())
        );
        drop(legacy.tx);
        drop(copilot.tx);
        legacy.writer.await.unwrap();
        copilot.writer.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn capture_timed_outcomes_for_the_upstream_oracle() {
        let mut results = Vec::new();
        for (id, events) in [
            (
                "cli",
                vec![
                    (24_999, None),
                    (25_000, Some(vec![9u8])),
                    (50_000, None),
                    (74_999, None),
                    (75_000, None),
                ],
            ),
            (
                "openclaw-control-ui",
                vec![
                    (25_000, Some(vec![0, 0, 0, 1])),
                    (50_000, Some(vec![])),
                    (75_000, Some(vec![0, 0, 0, 2])),
                    (100_000, None),
                    (125_000, None),
                    (150_000, None),
                    (164_999, None),
                    (165_000, None),
                ],
            ),
            (
                "openclaw-browser-copilot",
                vec![(25_000, None), (50_000, None)],
            ),
        ] {
            let mut p = peer(Wire::V4, id, false).await;
            let start = Instant::now();
            let mut last = 0;
            let mut outcomes = Vec::new();
            for (at, pong) in events {
                step(at - last).await;
                last = at;
                let mut frames = Vec::new();
                while let Ok(frame) = p.frames.try_recv() {
                    let Message::Ping(payload) = frame else {
                        panic!("unexpected non-ping frame")
                    };
                    frames.push(payload);
                }
                let elapsed = start.elapsed().as_millis() as u64;
                assert_eq!(elapsed, at);
                outcomes.push(json!([elapsed, frames, p.writer.is_finished(), pong]));
                if let Some(data) = pong {
                    p.beat.pong(&data);
                }
            }
            assert!(p.writer.is_finished());
            p.writer.await.unwrap();
            results.push(json!([id, outcomes]));
        }
        println!("heartbeat-oracle:{}", json!(results));
    }
}
