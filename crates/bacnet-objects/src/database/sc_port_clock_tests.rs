//! The clock a publication lends a BACnet/SC link (#2852): the database's
//! clock reader, read on its own, giving the Device's local date and time
//! as it was a given time ago.
use super::*;
use crate::clock::{ClockFrame, ClockReader};
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::ScPortClock;
use core::time::Duration;
use std::sync::{Arc, Mutex};

/// A view that keeps the clock it is lent.
#[derive(Default)]
struct Lent(Mutex<Option<ScPortClock>>);

impl ScPortStatus for Lent {
    fn hub_connector_state(&self) -> ScHubConnectorState {
        ScHubConnectorState::NO_HUB_CONNECTION
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        Some(VMAC)
    }
    fn settings(&self) -> Option<ScPortSettings> {
        None
    }
    fn lend_clock(&self, clock: ScPortClock) {
        *self.0.lock().unwrap() = Some(clock);
    }
}

/// A clock a test moves.
struct Wall(Mutex<Option<ClockFrame>>);

impl ClockReader for Wall {
    fn read_clock(&self) -> Option<ClockFrame> {
        *self.0.lock().unwrap()
    }
}

fn frame(day: u8, day_of_week: u8, hour: u8) -> ClockFrame {
    ClockFrame {
        local_date: Date {
            year: 126,
            month: 12,
            day,
            day_of_week,
        },
        local_time: Time {
            hour,
            minute: 15,
            second: 0,
            hundredths: 0,
        },
        utc_offset: 0,
        daylight_savings_status: false,
    }
}

fn publish(db: &mut ObjectDatabase) -> Arc<Lent> {
    let view = Arc::new(Lent::default());
    db.publish_sc_ports_internal(Some(view.clone()), &pems(), [0; 16])
        .unwrap();
    view
}

/// The lent clock reads the database's reader each time it is asked, and
/// takes the age off across midnight; a frame that is no real date and
/// time, or no frame, gives no date.
#[test]
fn a_publication_lends_the_link_the_databases_clock() {
    let wall = Arc::new(Wall(Mutex::new(Some(frame(7, 1, 1)))));
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.set_clock_reader(Some(wall.clone()));
    let view = publish(&mut db);
    let lent = view.0.lock().unwrap().take().expect("a clock is lent");
    let now = frame(7, 1, 1);
    assert_eq!(lent(Duration::ZERO), Some((now.local_date, now.local_time)));
    let earlier = frame(6, 7, 23);
    assert_eq!(
        lent(Duration::from_secs(2 * 3600)),
        Some((earlier.local_date, earlier.local_time))
    );
    // The reader is read at each call, with the database let go of.
    drop(db);
    let later = frame(8, 2, 4);
    *wall.0.lock().unwrap() = Some(later);
    assert_eq!(
        lent(Duration::ZERO),
        Some((later.local_date, later.local_time))
    );
    // A weekday that is not the date's is no actual date and time.
    *wall.0.lock().unwrap() = Some(frame(8, 5, 4));
    assert_eq!(lent(Duration::ZERO), None);
    *wall.0.lock().unwrap() = None;
    assert_eq!(lent(Duration::ZERO), None);
}

/// A reader bound after the publication is lent to the link in its turn,
/// as when a device core lends its clock again after a time
/// synchronization, and so is the first one bound to a database published
/// without any; taking the reader away lends a clock with no date.
#[test]
fn a_reader_bound_later_is_lent_to_the_link_again() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(None)))));
    let view = publish(&mut db);
    let lent = view.0.lock().unwrap().take().expect("a clock is lent");
    assert_eq!(lent(Duration::ZERO), None);
    let synced = frame(7, 1, 9);
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(Some(synced))))));
    let lent = view.0.lock().unwrap().take().expect("the new one is lent");
    assert_eq!(
        lent(Duration::ZERO),
        Some((synced.local_date, synced.local_time))
    );
    db.set_clock_reader(None);
    let lent = view.0.lock().unwrap().take().expect("no clock is lent");
    assert_eq!(lent(Duration::ZERO), None);

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    let view = publish(&mut db);
    assert!(view.0.lock().unwrap().is_none());
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(Some(synced))))));
    let lent = view
        .0
        .lock()
        .unwrap()
        .take()
        .expect("the first one is lent");
    assert_eq!(
        lent(Duration::ZERO),
        Some((synced.local_date, synced.local_time))
    );
}

/// A database with no clock lends none, so the link's records keep waiting
/// for one; nor does one holding no BACnet/SC port.
#[test]
fn no_clock_is_lent_without_a_reader_or_a_port() {
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(sc_port(2)).unwrap();
    assert!(publish(&mut db).0.lock().unwrap().is_none());

    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(Some(frame(7, 1, 1)))))));
    assert!(publish(&mut db).0.lock().unwrap().is_none());
}

/// A hub's view that keeps the clock it is lent.
#[derive(Default)]
struct LentHub(Mutex<Option<ScPortClock>>);

impl bacnet_types::sc_port::ScHubFunctionStatus for LentHub {
    fn enabled(&self) -> bool {
        true
    }
    fn connections(&self) -> Vec<bacnet_types::constructed::BACnetSCHubFunctionConnection> {
        Vec::new()
    }
    fn failed_requests(&self) -> Vec<bacnet_types::constructed::BACnetSCFailedConnectionRequest> {
        Vec::new()
    }
    fn lend_clock(&self, clock: ScPortClock) {
        *self.0.lock().unwrap() = Some(clock);
    }
}

fn port_lending(hub: &Arc<LentHub>) -> Box<NetworkPortObject> {
    use crate::network_port::{ScHubFunction, ScPortProfile};
    let profile = ScPortProfile::default().with_hub_function(ScHubFunction::new(hub.clone()));
    let port = NetworkPortObject::new_sc_with_profile(2, "port-2", 7, VMAC, 1476, profile);
    Box::new(port.unwrap())
}

/// A port that comes in with a hub lent after the reader was bound, and
/// is never published, is lent the clock as it is added; with no reader
/// bound an add lends none.
#[test]
fn a_port_added_after_the_reader_lends_its_hub_the_clock() {
    let hub = Arc::new(LentHub::default());
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(port_lending(&hub)).unwrap();
    assert!(hub.0.lock().unwrap().is_none(), "no reader, no clock");

    let hub = Arc::new(LentHub::default());
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    let now = frame(7, 1, 9);
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(Some(now))))));
    db.add(port_lending(&hub)).unwrap();
    let lent = hub.0.lock().unwrap().take().expect("lent at the add");
    assert_eq!(lent(Duration::ZERO), Some((now.local_date, now.local_time)));
}

/// A hub lent to a port's declaration is lent the clock the link is, at
/// publication and when a reader is bound later; a port with no hub lends
/// only its link one.
#[test]
fn a_lent_hub_is_lent_the_clock_too() {
    let hub = Arc::new(LentHub::default());
    let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    db.add(port_lending(&hub)).unwrap();
    let now = frame(7, 1, 9);
    db.set_clock_reader(Some(Arc::new(Wall(Mutex::new(Some(now))))));
    let lent = hub.0.lock().unwrap().take().expect("lent with the reader");
    assert_eq!(lent(Duration::ZERO), Some((now.local_date, now.local_time)));
    let view = publish(&mut db);
    assert!(view.0.lock().unwrap().is_some());
    let lent = hub.0.lock().unwrap().take().expect("lent at publication");
    assert_eq!(
        lent(Duration::from_secs(3600)),
        Some((now.local_date, frame(7, 1, 8).local_time))
    );
}
