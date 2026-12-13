//! A link's words on a refusal in a debug line (#2852): they are the
//! link's, so a line shows them escaped and bounded, never raw.
use super::*;
use std::sync::Mutex;
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber, span};

/// The `details` field of each line this crate logs on the test's thread,
/// as the line formats it.
#[derive(Clone, Default)]
struct Details(Arc<Mutex<Vec<String>>>);

struct Fields<'a>(&'a mut Vec<String>);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn core::fmt::Debug) {
        if field.name() == "details" {
            self.0.push(format!("{value:?}"));
        }
    }
}

impl Subscriber for Details {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("bacnet_objects")
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        event.record(&mut Fields(&mut self.0.lock().unwrap()));
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// A refusal's words in the debug line of a validation and of a
/// preparation: escaped (the tab shows as `\t`) and cut to 512 bytes, of
/// a refusal three times longer.
#[test]
fn a_refusal_is_logged_escaped_and_bounded() {
    let details = Details::default();
    let _guard = tracing::subscriber::set_default(details.clone());
    let link = Arc::new(Link::default());
    let (mut db, owner) = served(&link);
    let row = P::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
    apply(&mut db, &owner, Kind::DirectAccept, row, off()).unwrap();
    link.refuse.store(true, Ordering::SeqCst);
    link.wordy.store(true, Ordering::SeqCst);
    validate(&mut db, &owner).unwrap();
    let pending = db.sc_ports_pending_internal().remove(0);
    assert!(pending.prepare().is_err());

    let words = format!("no\tlistener {}", "y".repeat(WORDY));
    let shown = format!("{:?}", &words[..512]);
    assert!(shown.starts_with(r#""no\tlistener y"#), "{shown}");
    let logged = details.0.lock().unwrap().clone();
    assert_eq!(logged, [shown.clone(), shown], "validated, then prepared");
}
