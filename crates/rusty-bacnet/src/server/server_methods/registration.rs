use super::super::*;
use bacnet_types::enums::EngineeringUnits;

#[pymethods]
impl BACnetServer {
    /// Add a Calendar object to the server (before starting).
    ///
    /// `date_list` seeds Date_List with calendar entry mappings, the form a
    /// typed read of it gives (#1499): `kind` `date` with `date`,
    /// `date_range` with `start_date` and `end_date`, or `week_n_day` with
    /// `month`, `week_of_month` and `day_of_week`. An entry the Calendar
    /// refuses raises BacnetProtocolError and nothing is registered.
    #[pyo3(signature = (instance, name, *, date_list=None))]
    fn add_calendar(
        &self,
        instance: u32,
        name: &str,
        date_list: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let entries = date_list
            .map(crate::types::calendar_entries_from_py)
            .transpose()?
            .unwrap_or_default();
        let mut cal = CalendarObject::new(instance, name).map_err(to_py_err)?;
        for entry in entries {
            cal.add_date_entry(entry).map_err(to_py_err)?;
        }
        self.push_pending(Box::new(cal))
    }

    /// Add a Schedule object to the server (before starting).
    ///
    /// The keywords take the forms typed reads of the properties give
    /// (#1499): `weekly_schedule` seven lists of `(time, value)` pairs,
    /// Monday first; `exception_schedule` a list of mappings of `period` (a
    /// calendar entry mapping or a Calendar's ObjectIdentifier),
    /// `time_values` and `priority`; `effective_period` a `(start_date,
    /// end_date)` pair. What the Schedule refuses, such as a time given
    /// twice in a day or a priority outside 1 to 16, raises
    /// BacnetProtocolError and nothing is registered.
    ///
    /// `write_every_scheduled_action` sets Write_Every_Scheduled_Action
    /// (revision 24, #2853): TRUE writes the references at every scheduled
    /// action, not only when the value changes. A server claiming 24 serves
    /// the property, FALSE by default; one claiming less has none, and
    /// refuses TRUE with ValueError naming 24.
    #[pyo3(signature = (
        instance,
        name,
        *,
        weekly_schedule=None,
        exception_schedule=None,
        effective_period=None,
        write_every_scheduled_action=false
    ))]
    fn add_schedule(
        &self,
        instance: u32,
        name: &str,
        weekly_schedule: Option<&Bound<'_, PyAny>>,
        exception_schedule: Option<&Bound<'_, PyAny>>,
        effective_period: Option<&Bound<'_, PyAny>>,
        write_every_scheduled_action: bool,
    ) -> PyResult<()> {
        let week = weekly_schedule
            .map(crate::types::weekly_schedule_from_py)
            .transpose()?;
        let exceptions = exception_schedule
            .map(crate::types::special_events_from_py)
            .transpose()?
            .unwrap_or_default();
        let period = effective_period
            .map(|period| crate::types::date_range_from_py(period, "effective_period"))
            .transpose()?;
        let mut sched = schedule(instance, name, week, exceptions, period).map_err(to_py_err)?;
        sched.set_write_every_scheduled_action(write_every_scheduled_action);
        self.push_pending(Box::new(sched))
    }

    /// Add a Notification Class object to the server (before starting).
    ///
    /// With `storage_path`, a Recipient_List a client writes is kept in that
    /// file and restored when the server is built again. A write whose list
    /// cannot be saved is refused with DEVICE / OPERATIONAL_PROBLEM, and the
    /// old list stays. Without it the list lives in memory only. Give each
    /// class its own file: one that holds another object's list, or that
    /// this backend did not write, raises BacnetError here.
    ///
    /// `recipients` seeds Recipient_List with `Destination` mappings, as
    /// `add_notification_forwarder` does (#1364): more than 32, or an
    /// address MAC past 18 octets, raises BacnetProtocolError and nothing is
    /// registered. With `storage_path`, a saved, written list wins, and
    /// until a write sets the list the seed applies at every start.
    #[pyo3(signature = (
        instance,
        name,
        notification_class=0,
        storage_path=None,
        *,
        recipients=None
    ))]
    fn add_notification_class(
        &self,
        instance: u32,
        name: &str,
        notification_class: u32,
        storage_path: Option<&str>,
        recipients: Option<Vec<Bound<'_, PyAny>>>,
    ) -> PyResult<()> {
        let recipients = crate::types::destinations(recipients)?;
        self.precheck_pending(ObjectType::NOTIFICATION_CLASS, instance, name)?;
        let mut nc = match storage_path {
            Some(path) => {
                let storage =
                    Arc::new(FileNotificationClassPersistence::new(path).map_err(to_py_err)?);
                NotificationClass::with_persistence(instance, name, storage).map_err(to_py_err)?
            }
            None => NotificationClass::new(instance, name).map_err(to_py_err)?,
        };
        nc.notification_class = notification_class;
        for destination in recipients {
            nc.add_destination(destination).map_err(to_py_err)?;
        }
        self.push_pending(Box::new(nc))
    }

    /// Add an Audit Log object to the server (before starting).
    ///
    /// Its files sit beside `storage_path` (#2921): the two image slots,
    /// which 0.16's files open as, the journal and the lock file. On a
    /// file system without file locks it refuses to open unless
    /// `allow_unlocked_storage` is true.
    #[pyo3(signature = (instance, name, storage_path, buffer_size=100, allow_unlocked_storage=false))]
    fn add_audit_log(
        &self,
        instance: u32,
        name: &str,
        storage_path: &str,
        buffer_size: u32,
        allow_unlocked_storage: bool,
    ) -> PyResult<()> {
        self.precheck_pending(ObjectType::AUDIT_LOG, instance, name)?;
        let lock = if allow_unlocked_storage {
            bacnet_objects::log_persistence::LockPolicy::WarnIfUnsupported
        } else {
            bacnet_objects::log_persistence::LockPolicy::Require
        };
        let al = AuditLogObject::with_file(instance, name, buffer_size, storage_path, lock)
            .map_err(to_py_err)?;
        self.push_pending(Box::new(al))
    }

    /// Add an Audit Reporter object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_audit_reporter(&self, instance: u32, name: &str) -> PyResult<()> {
        let ar = AuditReporterObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(ar))
    }

    // -----------------------------------------------------------------------
    // Pattern A: new(instance, name) — simple two-param constructors
    // -----------------------------------------------------------------------

    /// Add a Command object to the server (before starting).
    ///
    /// `action` is the Action array: one list of `ActionCommand` mappings per
    /// element, so writing N to Present_Value runs list N. `action_text`
    /// serves Action_Text and needs one text per list. Shapes, Python types
    /// and each command's device identifier, which must be a Device, are
    /// checked here (TypeError / ValueError); the object's own setters refuse
    /// what else BACnet doesn't allow, such as a priority outside 1 to 16 or
    /// a text count that differs from the list count, as a protocol error
    /// (VALUE_OUT_OF_RANGE).
    #[pyo3(signature = (instance, name, *, action=None, action_text=None))]
    fn add_command(
        &self,
        instance: u32,
        name: &str,
        action: Option<Bound<'_, PyAny>>,
        action_text: Option<Vec<String>>,
    ) -> PyResult<()> {
        let action = action
            .map(|action| crate::types::action_lists_from_py(&action))
            .transpose()?;
        let obj = command(instance, name, action, action_text).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Timer object to the server (before starting).
    ///
    /// With `state_change_values` or `references`, the Timer serves
    /// State_Change_Values, List_Of_Object_Property_References and
    /// Priority_For_Writing (#2206): each transition writes its element of
    /// `state_change_values` to every reference at `priority_for_writing`.
    /// `state_change_values` holds seven entries, IDLE_TO_RUNNING first; an
    /// entry is a primitive `PropertyValue` (a NULL relinquishes) or `None`,
    /// which writes nothing. References take the `add_channel` members shape,
    /// and `priority_for_writing` defaults to 16. A wrong shape or type raises
    /// TypeError or ValueError, as does `priority_for_writing` given alone;
    /// the Timer's setter refuses a priority outside 1..=16 with
    /// VALUE_OUT_OF_RANGE.
    ///
    /// With `storage_path` (a `str`), the Timer keeps in that file what a
    /// peer writes to State_Change_Values, List_Of_Object_Property_References
    /// (with Priority_For_Writing), Default_Timeout (#2312) and Description
    /// (#2364), and a saved write wins over the keywords at the next start. A write that cannot
    /// be saved is refused with DEVICE / OPERATIONAL_PROBLEM.
    /// `clear_written_config` drops what was saved first, so the keywords
    /// apply. A file that doesn't load raises BacnetError.
    #[pyo3(signature = (
        instance,
        name,
        *,
        state_change_values=None,
        references=None,
        priority_for_writing=None,
        storage_path=None,
        clear_written_config=false
    ))]
    #[allow(clippy::too_many_arguments)]
    fn add_timer(
        &self,
        instance: u32,
        name: &str,
        state_change_values: Option<Vec<Option<crate::types::PyPropertyValue>>>,
        references: Option<Bound<'_, PyAny>>,
        priority_for_writing: Option<u64>,
        storage_path: Option<&str>,
        clear_written_config: bool,
    ) -> PyResult<()> {
        let set = if state_change_values.is_none() && references.is_none() {
            if priority_for_writing.is_some() {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "priority_for_writing needs state_change_values or references",
                ));
            }
            None
        } else {
            // Past 255 is out of range too: the setter refuses 0 as it would.
            let priority = priority_for_writing.map_or(16, |p| u8::try_from(p).unwrap_or(0));
            let values = timer_values(state_change_values)?;
            let references = references
                .map(|references| self.members_from_py(&references, "references"))
                .transpose()?
                .unwrap_or_default();
            Some((values, references, priority))
        };
        self.precheck_pending(ObjectType::TIMER, instance, name)?;
        // The setter's checks, run on a scratch Timer first: the real one
        // may clear its storage file, which a refusal must leave alone.
        if let Some((values, references, priority)) = &set {
            TimerObject::new(instance, name)
                .and_then(|mut scratch| {
                    scratch.set_state_change(values.clone(), references.clone(), *priority)
                })
                .map_err(to_py_err)?;
        }
        let mut obj = match storage_path {
            Some(path) => {
                timer_on_storage(instance, name, path, clear_written_config).map_err(to_py_err)?
            }
            None => TimerObject::new(instance, name).map_err(to_py_err)?,
        };
        if let Some((values, references, priority)) = set {
            obj.set_state_change(values, references, priority)
                .map_err(to_py_err)?;
        }
        self.push_pending(Box::new(obj))
    }

    /// Add a Load Control object to the server (before starting).
    ///
    /// `shed_levels` sets Shed_Levels and Shed_Level_Descriptions together,
    /// as `(level, description)` pairs in order of increasing shed; a level
    /// of 0, the no-shed level, raises BacnetProtocolError. `shed` and `stop`
    /// are the application's route for the loads (#2479, see
    /// [`crate::load_shedder`]): `shed` gets a `ShedRequest` and answers how
    /// the loads stand, and `stop` hears that a request it was asked about
    /// ended. Without `shed` nothing is shed. `full_duty_baseline`
    /// (kilowatts) and `state_description` serve those optional properties,
    /// and `agreed_duty_window` (minutes) is the Duty_Window a request takes
    /// when no client wrote one.
    ///
    /// With `storage_path` (a `str`), the object keeps its shed request in
    /// that file (#2497): the request properties, the agreed Duty_Window,
    /// the shed state, Enable, and a Description and the Shed_Levels
    /// elements a client wrote (#2502). A rebuilt object looks at a request
    /// that was pending or being shed again, as though Start_Time had just
    /// been written, and calls `shed` for it; one that was being shed calls
    /// `stop` when it ends. A write that cannot be saved is refused with
    /// DEVICE / OPERATIONAL_PROBLEM. The shed levels, baseline and state
    /// description are configuration the file does not keep: give them as
    /// keywords here at every start, so a restored request is put to `shed`
    /// with them. A written Shed_Levels element wins over the keyword's level
    /// for it, one past the end of the keyword's array is dropped, and
    /// `set_load_control_shed_levels_local` drops the written ones;
    /// `clear_written_shed_levels=True` drops them first, so the keyword
    /// applies whole (a refused level raises with the file untouched; the
    /// keyword does nothing without `storage_path`). Without `shed_levels`
    /// the written ones are neither
    /// served nor dropped: the file keeps them for a start that gives the
    /// levels. The `set_load_control_*_local` methods work only once the
    /// server runs, after that first look, so use them for changes while it
    /// runs. Give each Load Control its own file; one that holds another
    /// object's request raises BacnetError.
    #[pyo3(signature = (
        instance,
        name,
        *,
        shed_levels=None,
        shed=None,
        stop=None,
        full_duty_baseline=None,
        state_description=None,
        agreed_duty_window=None,
        storage_path=None,
        clear_written_shed_levels=false
    ))]
    fn add_load_control(
        &self,
        instance: u32,
        name: &str,
        shed_levels: Option<Vec<(u64, String)>>,
        shed: Option<&Bound<'_, PyAny>>,
        stop: Option<&Bound<'_, PyAny>>,
        full_duty_baseline: Option<f64>,
        state_description: Option<String>,
        agreed_duty_window: Option<u64>,
        storage_path: Option<&str>,
        clear_written_shed_levels: bool,
    ) -> PyResult<()> {
        let shedder = crate::load_shedder::PyLoadShedder::parse(shed, stop)?;
        self.precheck_pending(ObjectType::LOAD_CONTROL, instance, name)?;
        let mut obj = match storage_path {
            Some(path) => {
                let storage = Arc::new(FileLoadControlPersistence::new(path).map_err(to_py_err)?);
                LoadControlObject::with_persistence(instance, name, storage).map_err(to_py_err)?
            }
            None => LoadControlObject::new(instance, name).map_err(to_py_err)?,
        };
        // Before the levels are set, so `shed_levels` applies whole. The
        // levels are checked first, so a refused one leaves the file as it
        // was. Without storage there is nothing to clear.
        if clear_written_shed_levels {
            if let Some(levels) = &shed_levels {
                obj.set_shed_levels(levels.clone()).map_err(to_py_err)?;
            }
            obj.clear_written_shed_levels().map_err(to_py_err)?;
        }
        if let Some(levels) = shed_levels {
            obj.set_shed_levels(levels).map_err(to_py_err)?;
        }
        if let Some(kilowatts) = full_duty_baseline {
            // A value past REAL's range rounds to infinity, which is refused.
            obj.set_full_duty_baseline(Some(kilowatts as f32))
                .map_err(to_py_err)?;
        }
        obj.set_state_description(state_description);
        if let Some(minutes) = agreed_duty_window {
            obj.set_agreed_duty_window(minutes);
        }
        if let Some(shedder) = shedder {
            obj.set_shedder(Arc::new(shedder));
        }
        self.push_pending(Box::new(obj))
    }

    /// Add a Program object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_program(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = ProgramObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Life Safety Point object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_life_safety_point(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = LifeSafetyPointObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Life Safety Zone object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_life_safety_zone(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = LifeSafetyZoneObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Group object to the server (before starting); its Present_Value
    /// is rebuilt from `members` on each read, one result per member, in
    /// order.
    ///
    /// `members` takes the `read_property_multiple` spec shape, checked as
    /// the endpoint owners' `add_group` checks it: a member listing no
    /// properties, or a group's Present_Value, is a ValueError naming its
    /// position and the rule; any property identifier is taken.
    #[pyo3(signature = (instance, name, members=None))]
    fn add_group(
        &self,
        instance: u32,
        name: &str,
        members: Option<Vec<crate::types::PyReadAccessSpec>>,
    ) -> PyResult<()> {
        let members = crate::group_members::members(members);
        let obj = crate::group_members::group(instance, name, &members)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Global Group object to the server (before starting).
    ///
    /// `members` seeds Group_Members with property references, each a
    /// `(object, property)` or `(object, property, array_index)` tuple or a
    /// `DeviceObjectPropertyReference` mapping, the form a typed read of it
    /// gives (#1499). A member naming this server's Device is stored in its
    /// local form; a device identifier that isn't a Device raises ValueError.
    #[pyo3(signature = (instance, name, *, members=None))]
    fn add_global_group(
        &self,
        instance: u32,
        name: &str,
        members: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let members = members
            .map(|members| self.members_from_py(members, "members"))
            .transpose()?
            .unwrap_or_default();
        let mut obj = GlobalGroupObject::new(instance, name).map_err(to_py_err)?;
        obj.set_group_members(members).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Structured View object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_structured_view(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = StructuredViewObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add an Alert Enrollment object to the server (before starting).
    ///
    /// `storage_path` and `clear_written_reporting` keep the reporting
    /// settings and Description a peer writes in that file, as on
    /// `add_analog_input` (#2331, #2364).
    #[pyo3(signature = (
        instance, name, initial_source, *, storage_path=None, clear_written_reporting=false
    ))]
    fn add_alert_enrollment(
        &self,
        instance: u32,
        name: &str,
        initial_source: PyObjectIdentifier,
        storage_path: Option<&str>,
        clear_written_reporting: bool,
    ) -> PyResult<()> {
        self.precheck_pending(ObjectType::ALERT_ENROLLMENT, instance, name)?;
        let obj = crate::object_options::keep_reporting(
            || AlertEnrollmentObject::new(instance, name, initial_source.to_rust()),
            storage_path,
            clear_written_reporting,
            AlertEnrollmentObject::with_reporting_persistence,
            AlertEnrollmentObject::clear_written_reporting,
        )?;
        self.push_pending(Box::new(obj))
    }

    /// Add an Elevator Group object to the server (before starting).
    ///
    /// `machine_room_id` names the Positive Integer Value object served as
    /// Machine_Room_ID. Any other object type raises a protocol error
    /// (VALUE_OUT_OF_RANGE). Omit it to keep the "no room number" default.
    /// `members` fills Group_Members with the group's lifts or escalators;
    /// any other object type raises a protocol error (VALUE_OUT_OF_RANGE).
    /// Group_Mode, Landing_Calls and Landing_Call_Control are served only
    /// while one of them is a Lift (#2961).
    #[pyo3(signature = (instance, name, machine_room_id=None, *, members=None))]
    fn add_elevator_group(
        &self,
        instance: u32,
        name: &str,
        machine_room_id: Option<PyObjectIdentifier>,
        members: Option<Vec<PyObjectIdentifier>>,
    ) -> PyResult<()> {
        let mut obj = elevator_group(instance, name, machine_room_id.map(|oid| oid.to_rust()))
            .map_err(to_py_err)?;
        for member in members.unwrap_or_default() {
            obj.add_member(member.to_rust()).map_err(to_py_err)?;
        }
        self.push_pending(Box::new(obj))
    }

    /// Add an Escalator object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_escalator(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = EscalatorObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    // -----------------------------------------------------------------------
    // Value types — all take new(instance, name)
    // -----------------------------------------------------------------------

    /// Add an Integer Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_integer_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = IntegerValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Positive Integer Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_positive_integer_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = PositiveIntegerValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Large Analog Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_large_analog_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = LargeAnalogValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Character String Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_character_string_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = CharacterStringValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add an Octet String Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_octet_string_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = OctetStringValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Bit String Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_bit_string_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = BitStringValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Date Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_date_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = DateValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Time Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_time_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = TimeValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a DateTime Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_date_time_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = DateTimeValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Date Pattern Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_date_pattern_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = DatePatternValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Time Pattern Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_time_pattern_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = TimePatternValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a DateTime Pattern Value object to the server (before starting).
    #[pyo3(signature = (instance, name))]
    fn add_date_time_pattern_value(&self, instance: u32, name: &str) -> PyResult<()> {
        let obj = DateTimePatternValueObject::new(instance, name).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    // -----------------------------------------------------------------------
    // Pattern B: new(instance, name, extra_param) — three-param constructors
    // -----------------------------------------------------------------------

    /// Add an Accumulator object to the server (before starting). `scale`
    /// sets Scale: a float for a float scale, an int for a power-of-ten
    /// scale. `prescale`, a `(multiplier, modulo_divide)` pair, serves the
    /// optional Prescale (#1487); a `modulo_divide` of 0 raises ValueError.
    #[pyo3(signature = (instance, name, units=62, *, scale=None, prescale=None))]
    fn add_accumulator(
        &self,
        instance: u32,
        name: &str,
        units: u32,
        scale: Option<&Bound<'_, PyAny>>,
        prescale: Option<(u32, u32)>,
    ) -> PyResult<()> {
        let mut obj = AccumulatorObject::new(instance, name, EngineeringUnits::from_raw(units))
            .map_err(to_py_err)?;
        if let Some(scale) = scale {
            obj.set_scale(crate::types::scale_from_py(scale)?);
        }
        if let Some((multiplier, modulo_divide)) = prescale {
            // It fits the type, but a divisor of 0 converts no pulse.
            if modulo_divide == 0 {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "prescale's modulo_divide must be at least 1",
                ));
            }
            obj.set_prescale(bacnet_types::constructed::BACnetPrescale {
                multiplier,
                modulo_divide,
            });
        }
        self.push_pending(Box::new(obj))
    }

    /// Add a Pulse Converter object to the server (before starting).
    #[pyo3(signature = (instance, name, units=62))]
    fn add_pulse_converter(&self, instance: u32, name: &str, units: u32) -> PyResult<()> {
        let obj = PulseConverterObject::new(instance, name, EngineeringUnits::from_raw(units))
            .map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a File object to the server (before starting).
    #[pyo3(signature = (instance, name, file_type="application/octet-stream"))]
    fn add_file(&self, instance: u32, name: &str, file_type: &str) -> PyResult<()> {
        let obj = FileObject::new(instance, name, file_type).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add an Event Enrollment object to the server (before starting).
    ///
    /// `event_type` defaults to `EventType.CHANGE_OF_BITSTRING`. Event_Type
    /// follows Event_Parameters; this type applies only while the legacy
    /// octet-string parameters, which name no algorithm, are held (#1868).
    ///
    /// `storage_path` and `clear_written_reporting` keep the reporting
    /// settings and Description a peer writes in that file, as on
    /// `add_analog_input` (#2331, #2364). The file keeps a written
    /// Event_Parameters, Fault_Parameters and Time_Delay_Normal too, and
    /// the restarted enrollment is evaluated with them: Event_Type and
    /// Fault_Type follow the restored parameters. Time_Delay is a member
    /// of Event_Parameters and is kept with them. With `storage_path`,
    /// Event_Parameters or Fault_Parameters whose encoding is past 64 KiB
    /// are refused with NO_SPACE_TO_WRITE_PROPERTY; without it the
    /// enrollment takes them as before.
    ///
    /// `object_property_reference` names the property the enrollment
    /// monitors, as an `(object, property)` or `(object, property,
    /// array_index)` tuple or a `DeviceObjectPropertyReference` mapping,
    /// the forms `add_trend_log` takes for `reference`. Peers can't write
    /// it, so it applies at every start and is never saved; without it the
    /// enrollment monitors nothing.
    ///
    /// The parameter keywords configure those three (#2426):
    /// `event_parameters` and `fault_parameters`, each a `PropertyValue`
    /// in the form `write_property_local` takes for the property (the
    /// encoding through `PropertyValue.application_data`, or a value a read
    /// of the property returned), and `time_delay_normal` (seconds). None
    /// leaves the enrollment's default. Each value is checked as a write
    /// of the property is, and one the enrollment refuses raises
    /// BacnetProtocolError, such as octets that aren't one whole parameter
    /// value. A negative delay raises OverflowError. A keyword value is
    /// not held to the 64 KiB cap, which only a saved write meets.
    /// The keywords apply before storage attaches, so they are never saved:
    /// a value a peer wrote and the file holds is served over its keyword,
    /// and the keyword applies again on a start that passes
    /// `clear_written_reporting=True`. A `write_property_local` of a
    /// parameter after the builder call is kept like a peer's write.
    #[pyo3(signature = (
        instance,
        name,
        event_type=PyEventType { inner: EventType::CHANGE_OF_BITSTRING },
        *,
        object_property_reference=None,
        event_parameters=None,
        fault_parameters=None,
        time_delay_normal=None,
        storage_path=None,
        clear_written_reporting=false
    ))]
    #[allow(clippy::too_many_arguments)]
    fn add_event_enrollment(
        &self,
        instance: u32,
        name: &str,
        event_type: PyEventType,
        object_property_reference: Option<&Bound<'_, PyAny>>,
        event_parameters: Option<PyPropertyValue>,
        fault_parameters: Option<PyPropertyValue>,
        time_delay_normal: Option<u32>,
        storage_path: Option<&str>,
        clear_written_reporting: bool,
    ) -> PyResult<()> {
        let parameters = crate::algorithm_keywords::AlgorithmKeywords::enrollment(
            event_parameters.as_ref().map(|value| &value.inner),
            fault_parameters.as_ref().map(|value| &value.inner),
            time_delay_normal,
        )
        .map_err(to_py_err)?;
        let reference = object_property_reference
            .map(|value| {
                let mut reference = vec![crate::types::property_reference_from_py(
                    value,
                    "object_property_reference",
                )?];
                crate::types::localize(
                    &mut reference,
                    crate::types::local_device(self.device_instance),
                );
                PyResult::Ok(reference.remove(0))
            })
            .transpose()?;
        self.precheck_pending(ObjectType::EVENT_ENROLLMENT, instance, name)?;
        let obj = crate::object_options::keep_reporting(
            || {
                let mut ee = EventEnrollmentObject::new(instance, name, event_type.to_rust())?;
                if reference.is_some() {
                    ee.set_object_property_reference(reference.clone())?;
                }
                parameters.apply(&mut ee)?;
                Ok(ee)
            },
            storage_path,
            clear_written_reporting,
            EventEnrollmentObject::with_reporting_persistence,
            EventEnrollmentObject::clear_written_reporting,
        )?;
        self.push_pending(Box::new(obj))
    }

    /// Add an explicitly configured local-target Staging object before starting.
    #[pyo3(signature = (
        instance,
        name,
        present_value,
        min_present_value,
        units,
        priority_for_writing,
        stages,
        target_references,
        stage_names=None
    ))]
    fn add_staging(
        &self,
        instance: u32,
        name: &str,
        present_value: f32,
        min_present_value: f32,
        units: u32,
        priority_for_writing: u8,
        stages: Vec<(f32, Vec<bool>, f32)>,
        target_references: Vec<PyObjectIdentifier>,
        stage_names: Option<Vec<String>>,
    ) -> PyResult<()> {
        let config = staging_config(
            present_value,
            min_present_value,
            units,
            priority_for_writing,
            stages,
            target_references,
            stage_names,
        );
        let obj = StagingObject::new(instance, name, config).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add a Lift object to the server (before starting).
    #[pyo3(signature = (instance, name, num_floors))]
    fn add_lift(&self, instance: u32, name: &str, num_floors: usize) -> PyResult<()> {
        let obj = LiftObject::new(instance, name, num_floors).map_err(to_py_err)?;
        self.push_pending(Box::new(obj))
    }

    /// Add an Event Log object to the server (before starting). With
    /// `log_received_notifications` it also records the event notifications
    /// the server receives, a few per source each second.
    /// `total_record_count` seeds Total_Record_Count, as on `add_trend_log`.
    /// With `storage_path` (a `str`) the log is kept in files beside that
    /// path, as on `add_trend_log_multiple`: a log reopened from them keeps
    /// its saved records
    /// and settings, ignores `total_record_count`, and appends a
    /// LOG_INTERRUPTED record (#1541); `buffer_size` wins over the saved
    /// Buffer_Size. The settings include the reporting settings a write set
    /// (#1952); `clear_written_reporting` drops those first, as on
    /// `add_trend_log`. `log_received_notifications` isn't saved and applies
    /// on every start.
    #[pyo3(signature = (
        instance,
        name,
        buffer_size=100,
        log_received_notifications=false,
        *,
        storage_path=None,
        clear_written_reporting=false,
        total_record_count=0
    ))]
    fn add_event_log(
        &self,
        instance: u32,
        name: &str,
        buffer_size: u32,
        log_received_notifications: bool,
        storage_path: Option<&str>,
        clear_written_reporting: bool,
        total_record_count: u32,
    ) -> PyResult<()> {
        self.precheck_pending(ObjectType::EVENT_LOG, instance, name)?;
        let mut obj = match storage_path {
            Some(path) => {
                let storage = bacnet_objects::log_persistence::FileLogStorage::new(
                    path,
                    bacnet_objects::log_persistence::LockPolicy::WarnIfUnsupported,
                )
                .map_err(to_py_err)?;
                EventLogObject::with_storage(instance, name, buffer_size, Arc::new(storage))
            }
            None => EventLogObject::new(instance, name, buffer_size),
        }
        .map_err(to_py_err)?;
        if clear_written_reporting {
            obj.clear_written_reporting().map_err(to_py_err)?;
        }
        obj.set_log_received_notifications(log_received_notifications);
        if !obj.reopened() {
            obj.restore_log_buffer(total_record_count, [])
                .map_err(to_py_err)?;
        }
        self.push_pending(Box::new(obj))
    }
}

fn staging_config(
    present_value: f32,
    min_present_value: f32,
    units: u32,
    priority_for_writing: u8,
    stages: Vec<(f32, Vec<bool>, f32)>,
    target_references: Vec<PyObjectIdentifier>,
    stage_names: Option<Vec<String>>,
) -> StagingConfig {
    StagingConfig {
        present_value,
        min_present_value,
        units: EngineeringUnits::from_raw(units),
        priority_for_writing,
        stages: stages
            .into_iter()
            .map(|(limit, values, deadband)| BACnetStageLimitValue {
                limit,
                values,
                deadband,
            })
            .collect(),
        target_references: target_references
            .into_iter()
            .map(|reference| BACnetDeviceObjectReference {
                device_identifier: None,
                object_identifier: reference.to_rust(),
            })
            .collect(),
        stage_names,
    }
}

/// Build an Elevator Group, applying the optional Machine_Room_ID through the
/// object's own validating setter.
fn elevator_group(
    instance: u32,
    name: &str,
    machine_room_id: Option<bacnet_types::primitives::ObjectIdentifier>,
) -> Result<ElevatorGroupObject, bacnet_types::error::Error> {
    let mut obj = ElevatorGroupObject::new(instance, name)?;
    if let Some(oid) = machine_room_id {
        obj.set_machine_room_id(oid)?;
    }
    Ok(obj)
}

/// Build a Schedule, applying the optional Weekly_Schedule, Exception_Schedule
/// and Effective_Period through the object's own validating setters.
fn schedule(
    instance: u32,
    name: &str,
    week: Option<Vec<Vec<bacnet_types::constructed::BACnetTimeValue>>>,
    exceptions: Vec<bacnet_types::constructed::BACnetSpecialEvent>,
    period: Option<bacnet_types::constructed::BACnetDateRange>,
) -> Result<ScheduleObject, bacnet_types::error::Error> {
    let mut sched = ScheduleObject::new(instance, name, PropertyValue::Null)?;
    for (day, entries) in week.into_iter().flatten().enumerate() {
        sched.set_weekly_schedule(day, entries)?;
    }
    for event in exceptions {
        sched.add_exception(event)?;
    }
    if let Some(period) = period {
        sched.set_effective_period(period)?;
    }
    Ok(sched)
}

/// Build a Command, applying the optional Action lists and Action_Text through
/// the object's own validating setters, Action first.
fn command(
    instance: u32,
    name: &str,
    action: Option<Vec<bacnet_types::constructed::BACnetActionList>>,
    action_text: Option<Vec<String>>,
) -> Result<CommandObject, bacnet_types::error::Error> {
    let mut obj = CommandObject::new(instance, name)?;
    if let Some(action) = action {
        obj.set_action(action)?;
    }
    if let Some(texts) = action_text {
        obj.set_action_text(texts)?;
    }
    Ok(obj)
}

#[cfg(test)]
#[path = "registration_tests.rs"]
mod tests;

/// A Timer kept in the file at `path`. With `clear`, what the file holds is
/// dropped first, and the Timer opened again on the cleared file, so it
/// serves what a new Timer does until the keywords configure it: a cleared
/// object keeps serving the written values, and `add_timer` has no keyword
/// for Default_Timeout to set it back.
fn timer_on_storage(
    instance: u32,
    name: &str,
    path: &str,
    clear: bool,
) -> Result<TimerObject, bacnet_types::error::Error> {
    let storage = Arc::new(bacnet_objects::write_config::FileWriteConfigPersistence::new(path)?);
    let open = || TimerObject::with_persistence(instance, name, storage.clone());
    let mut obj = open()?;
    if clear {
        obj.clear_written_config()?;
        // Dropping it waits for its saves.
        drop(obj);
        obj = open()?;
    }
    Ok(obj)
}

/// The seven State_Change_Values entries `add_timer` takes; all `no-value`
/// when omitted.
fn timer_values(
    values: Option<Vec<Option<crate::types::PyPropertyValue>>>,
) -> PyResult<bacnet_objects::timer::StateChangeValues> {
    use bacnet_types::constructed::BACnetTimerStateChangeValue as V;
    let Some(values) = values else {
        return Ok(core::array::from_fn(|_| V::NoValue));
    };
    let values: Vec<V> = values
        .into_iter()
        .map(|value| match value {
            None => Ok(V::NoValue),
            Some(value) if value.inner.is_primitive() => Ok(V::Primitive(value.inner)),
            Some(_) => Err(pyo3::exceptions::PyTypeError::new_err(
                "state_change_values entries must be None or a primitive PropertyValue",
            )),
        })
        .collect::<PyResult<_>>()?;
    values.try_into().map_err(|values: Vec<V>| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "state_change_values needs 7 entries, one per transition, not {}",
            values.len()
        ))
    })
}
