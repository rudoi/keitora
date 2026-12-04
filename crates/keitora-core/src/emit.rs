//! The event seam: how backend code tells its host that something changed, without
//! depending on the host. The app forwards events to its views; tests record them.

/// Where backend code sends change events. Production hosts forward them to their UI; tests use a channel or no-op sink. Payloads are
/// `serde_json::Value` so the one method covers every event shape a backend emits.
pub trait EmitSink: Send + Sync {
    fn emit(&self, event: &str, payload: serde_json::Value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Every event emitted, in order.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, serde_json::Value)>>);

    impl EmitSink for Recorder {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_string(), payload));
        }
    }

    #[test]
    fn a_shared_sink_receives_events_from_other_threads_in_order() {
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn EmitSink> = rec.clone();
        std::thread::spawn(move || {
            sink.emit("a://one", serde_json::Value::Null);
            sink.emit("a://two", serde_json::json!(["x"]));
        })
        .join()
        .unwrap();
        assert_eq!(
            *rec.0.lock().unwrap(),
            vec![
                ("a://one".to_string(), serde_json::Value::Null),
                ("a://two".to_string(), serde_json::json!(["x"])),
            ]
        );
    }
}
