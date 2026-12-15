use bacnet_types::primitives::{BACnetTimeStamp, Date, Time};

use super::*;
use crate::log_persistence::store::delta::Pending;

/// Mutable, object-owned receiver for one authorized Audit notification batch.
///
/// Implementations must commit the complete prospective state before exposing
/// any in-memory change. The server uses this type-erased channel instead of
/// downcasting an Audit Log object or taking ownership of its persistence.
pub trait AuditLogNotificationSink: Send + Sync {
    /// Whether this sink currently accepts Audit notifications.
    fn notification_logging_enabled(&self) -> bool;

    /// Merge or create every notification in wire order as one durable batch.
    ///
    /// `apdu_timeout_ms` is the local Device object's configured APDU_Timeout.
    /// It supplies the Clause 12.64 complementary timestamp window.
    fn store_notifications(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<(), Error>;

    /// Store a batch and report whether retained record content changed.
    /// Custom sinks must opt in to change reporting before they can forward.
    fn store_notifications_with_change(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<bool, Error> {
        self.store_notifications(notifications, apdu_timeout_ms)?;
        Ok(false)
    }

    /// Store records and receipt atomically, reporting record changes separately
    /// from receipt-only commits. A duplicate must always report `false`.
    fn store_confirmed_notifications_with_change(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: CompletedAuditReceipt,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        self.store_confirmed_notifications(notifications, apdu_timeout_ms, receipt)
            .map(|outcome| (outcome, false))
    }

    /// Check the durable completed confirmed receipts without mutating them.
    fn has_completed_confirmed_receipt(
        &self,
        _key: &[u8],
        _now_unix_millis: u64,
    ) -> Result<bool, Error> {
        Ok(false)
    }

    /// Atomically merge one confirmed batch and retain its completed receipt.
    fn store_confirmed_notifications(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        _receipt: CompletedAuditReceipt,
    ) -> Result<ConfirmedAuditNotificationOutcome, Error> {
        self.store_notifications(notifications, apdu_timeout_ms)?;
        Ok(ConfirmedAuditNotificationOutcome::Stored)
    }

    /// Stage a batch whose commit the caller awaits without the database
    /// guard (#1270): with `receipt` as
    /// [`store_confirmed_notifications_with_change`](Self::store_confirmed_notifications_with_change)
    /// stores it, without as
    /// [`store_notifications_with_change`](Self::store_notifications_with_change)
    /// does. Nothing changes in memory until
    /// [`finish_notification_batch`](Self::finish_notification_batch) takes
    /// the committed batch. The notifications come shared, so a sink can
    /// keep them past the call (to hold an unconfirmed batch whose commit
    /// fails, #3088) without copying them under the guard.
    ///
    /// The default stores the batch at once and returns
    /// [`AuditBatchStage::Done`], so a sink that does not stage keeps its
    /// commit where it was.
    fn stage_notification_batch(
        &mut self,
        notifications: Arc<[BACnetAuditNotification]>,
        apdu_timeout_ms: u32,
        receipt: Option<CompletedAuditReceipt>,
    ) -> Result<AuditBatchStage, Error> {
        let notifications = &*notifications;
        match receipt {
            Some(receipt) => self
                .store_confirmed_notifications_with_change(notifications, apdu_timeout_ms, receipt)
                .map(|(outcome, changed)| AuditBatchStage::Done(outcome, changed)),
            None => self
                .store_notifications_with_change(notifications, apdu_timeout_ms)
                .map(|changed| {
                    AuditBatchStage::Done(ConfirmedAuditNotificationOutcome::Stored, changed)
                }),
        }
    }

    /// Take a batch [`stage_notification_batch`](Self::stage_notification_batch)
    /// staged, once its commit has run: the batch's outcome and whether its
    /// retained records changed, or the commit's error with memory unchanged.
    ///
    /// The default fails with DEVICE / OPERATIONAL_PROBLEM, since the default
    /// stage never stages.
    fn finish_notification_batch(
        &mut self,
        staged: StagedAuditBatch,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        let _ = staged;
        Err(Error::protocol(
            ErrorClass::DEVICE,
            ErrorCode::OPERATIONAL_PROBLEM,
        ))
    }
}

/// Which record a notification merges into: one the log holds, by its
/// index, or one this batch adds, by its place among them.
#[derive(Clone, Copy)]
enum Target {
    Held(usize),
    Added(usize),
}

impl AuditLogObject {
    fn store_notification_batch(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<bool, Error> {
        self.settle_staged();
        let Some((changes, changed)) =
            self.notification_changes(notifications, apdu_timeout_ms, None)?
        else {
            return Ok(false);
        };
        if changed {
            self.commit_in_place(changes)?;
        }
        Ok(changed && self.buffer_size != 0)
    }

    fn store_confirmed_notification_batch(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: CompletedAuditReceipt,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        self.settle_staged();
        let Some((changes, changed)) =
            self.notification_changes(notifications, apdu_timeout_ms, Some(&receipt))?
        else {
            return Ok((ConfirmedAuditNotificationOutcome::Duplicate, false));
        };
        self.commit_in_place(changes)?;
        Ok((
            ConfirmedAuditNotificationOutcome::Stored,
            changed && self.buffer_size != 0,
        ))
    }

    /// The transaction a batch makes: each notification merged into the
    /// newest record it matches, among the records the log will still
    /// hold when it comes, or added as a new record, in wire order, and
    /// then `receipt`. Returns it, and whether a record changed; `None`
    /// for a confirmed batch whose receipt the log holds, which changes
    /// nothing. Nothing in the log changes here.
    pub(super) fn notification_changes(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: Option<&CompletedAuditReceipt>,
    ) -> Result<Option<(Pending, bool)>, Error> {
        if !self.log_enable {
            return Err(Error::protocol(
                ErrorClass::SERVICES,
                ErrorCode::SERVICE_REQUEST_DENIED,
            ));
        }
        if notifications.is_empty() {
            return Err(Error::invalid_argument(
                "Audit notification batch must not be empty",
            ));
        }
        if let Some(receipt) = receipt
            && receipt::contains(
                &self.completed_receipts,
                receipt.key(),
                receipt.completed_at_unix_millis(),
            )?
        {
            return Ok(None);
        }
        let window_ms = u64::from(apdu_timeout_ms) * 2;
        let capacity = self.buffer_size as usize;
        let held = self.buffer.len();
        // The records the batch adds, and the held ones it merges into,
        // each by its index, as they will then be.
        let mut added: Vec<BACnetAuditLogRecord> = Vec::new();
        let mut merged: Vec<(usize, BACnetAuditLogRecord)> = Vec::new();
        let mut changed = false;
        for notification in notifications {
            // What the log will hold when this one comes: the newest of
            // the records the batch added so far, and the held records
            // those have not pushed out.
            let (first_held, first_added) = if capacity == 0 {
                (held, added.len())
            } else {
                (
                    (held + added.len()).saturating_sub(capacity).min(held),
                    added.len().saturating_sub(capacity),
                )
            };
            let matches =
                |record: &BACnetAuditLogRecord| matching_record(record, notification, window_ms);
            let target = (first_added..added.len())
                .rev()
                .find(|&index| matches(&added[index]))
                .map(Target::Added)
                .or_else(|| {
                    (first_held..held).rev().find_map(|index| {
                        let current = merged
                            .iter()
                            .find(|(at, _)| *at == index)
                            .map_or(&self.buffer[index].record, |(_, record)| record);
                        matches(current).then_some(Target::Held(index))
                    })
                });
            let record = match target {
                Some(Target::Added(index)) => &mut added[index],
                Some(Target::Held(index)) => {
                    let at = match merged.iter().position(|(at, _)| *at == index) {
                        Some(at) => at,
                        None => {
                            merged.push((index, self.buffer[index].record.clone()));
                            merged.len() - 1
                        }
                    };
                    &mut merged[at].1
                }
                None => {
                    let record = BACnetAuditLogRecord {
                        timestamp: self.valid_timestamp()?,
                        datum: BACnetAuditLogDatum::AuditNotification(notification.clone()),
                    };
                    validate_record(&record)?;
                    added.push(record);
                    changed = true;
                    continue;
                }
            };
            let BACnetAuditLogDatum::AuditNotification(stored) = &mut record.datum else {
                unreachable!("matching_record only matches Audit notifications");
            };
            if stored.source_timestamp.is_some() && stored.target_timestamp.is_some() {
                continue;
            }
            merge_notification(stored, notification);
            validate_record(record)?;
            changed = true;
        }
        let mut changes = Pending::default();
        let mut building = changes.transaction();
        // The merges first: every record they name is still held there.
        for (index, record) in &merged {
            persistence::codec::record_len(record, &mut self.scratch)?;
            building.replace(self.buffer[*index].sequence_number, &self.scratch);
        }
        let mut prospect = self.prospect();
        for record in &added {
            prospect.append(&mut building, record, &mut self.scratch)?;
        }
        if let Some(receipt) = receipt {
            building.receipt(receipt.completed_at_unix_millis(), receipt.key());
        }
        if !changed && receipt.is_none() {
            return Ok(Some((Pending::default(), false)));
        }
        building.end().map_err(super::buffer::not_queued)?;
        Ok(Some((changes, changed)))
    }
}

impl AuditLogNotificationSink for AuditLogObject {
    fn notification_logging_enabled(&self) -> bool {
        self.log_enable
    }

    fn store_notifications(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<(), Error> {
        self.store_notification_batch(notifications, apdu_timeout_ms)
            .map(|_| ())
    }

    fn store_notifications_with_change(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
    ) -> Result<bool, Error> {
        self.store_notification_batch(notifications, apdu_timeout_ms)
    }

    fn store_confirmed_notifications_with_change(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: CompletedAuditReceipt,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        self.store_confirmed_notification_batch(notifications, apdu_timeout_ms, receipt)
    }

    fn has_completed_confirmed_receipt(
        &self,
        key: &[u8],
        now_unix_millis: u64,
    ) -> Result<bool, Error> {
        receipt::contains(&self.completed_receipts, key, now_unix_millis)
    }

    fn store_confirmed_notifications(
        &mut self,
        notifications: &[BACnetAuditNotification],
        apdu_timeout_ms: u32,
        receipt: CompletedAuditReceipt,
    ) -> Result<ConfirmedAuditNotificationOutcome, Error> {
        self.store_confirmed_notification_batch(notifications, apdu_timeout_ms, receipt)
            .map(|(outcome, _)| outcome)
    }

    fn stage_notification_batch(
        &mut self,
        notifications: Arc<[BACnetAuditNotification]>,
        apdu_timeout_ms: u32,
        receipt: Option<CompletedAuditReceipt>,
    ) -> Result<AuditBatchStage, Error> {
        AuditLogObject::stage_shared(self, notifications, apdu_timeout_ms, receipt)
    }

    fn finish_notification_batch(
        &mut self,
        staged: StagedAuditBatch,
    ) -> Result<(ConfirmedAuditNotificationOutcome, bool), Error> {
        AuditLogObject::finish_notification_batch(self, staged)
    }
}

/// Whether `record` is the Audit notification `incoming` merges into.
fn matching_record(
    record: &BACnetAuditLogRecord,
    incoming: &BACnetAuditNotification,
    window_ms: u64,
) -> bool {
    let BACnetAuditLogDatum::AuditNotification(stored) = &record.datum else {
        return false;
    };
    notification_identity_matches(stored, incoming)
        && complementary_timestamps_match(stored, incoming, window_ms)
}

fn notification_identity_matches(
    stored: &BACnetAuditNotification,
    incoming: &BACnetAuditNotification,
) -> bool {
    // Clause 12.64 names the exact equality coordinates. Its
    // "operation-source" is the Clause 19.6 client actor represented by
    // Source Device; Source Object is optional extra information. Likewise,
    // Target Property is the BACnetPropertyReference parameter, distinct from
    // the separately defined Target Object parameter. Source Object and Target
    // Object are therefore merged when absent but are not match coordinates.
    stored.source_device == incoming.source_device
        && stored.operation == incoming.operation
        && stored.invoke_id == incoming.invoke_id
        && stored.target_device == incoming.target_device
        && stored.target_property == incoming.target_property
        && optional_agrees(&stored.source_user_id, &incoming.source_user_id)
        && optional_agrees(&stored.source_user_role, &incoming.source_user_role)
        && optional_agrees(&stored.target_value, &incoming.target_value)
}

fn optional_agrees<T: PartialEq>(left: &Option<T>, right: &Option<T>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left == right,
        _ => true,
    }
}

fn complementary_timestamps_match(
    stored: &BACnetAuditNotification,
    incoming: &BACnetAuditNotification,
    window_ms: u64,
) -> bool {
    match (
        stored.source_timestamp.as_ref(),
        incoming.target_timestamp.as_ref(),
    ) {
        (Some(left), Some(right)) if timestamps_within(left, right, window_ms) => true,
        _ => matches!(
            (
                stored.target_timestamp.as_ref(),
                incoming.source_timestamp.as_ref()
            ),
            (Some(left), Some(right)) if timestamps_within(left, right, window_ms)
        ),
    }
}

/// Compare like timestamp variants only. DateTime uses an absolute civil-time
/// distance, Time uses the shortest circular time-of-day distance (so reports
/// can straddle midnight), and SequenceNumber has no duration scale and must
/// therefore be equal. Mixed variants do not match.
fn timestamps_within(left: &BACnetTimeStamp, right: &BACnetTimeStamp, window_ms: u64) -> bool {
    let window_centiseconds = window_ms / 10;
    match (left, right) {
        (BACnetTimeStamp::Time(left), BACnetTimeStamp::Time(right)) => {
            let (Some(left), Some(right)) = (time_centiseconds(*left), time_centiseconds(*right))
            else {
                return false;
            };
            let distance = left.abs_diff(right);
            distance.min(8_640_000 - distance) <= window_centiseconds
        }
        (
            BACnetTimeStamp::DateTime {
                date: left_date,
                time: left_time,
            },
            BACnetTimeStamp::DateTime {
                date: right_date,
                time: right_time,
            },
        ) => {
            let (Some(left), Some(right)) = (
                datetime_centiseconds(*left_date, *left_time),
                datetime_centiseconds(*right_date, *right_time),
            ) else {
                return false;
            };
            left.abs_diff(right) <= window_centiseconds
        }
        (BACnetTimeStamp::SequenceNumber(left), BACnetTimeStamp::SequenceNumber(right)) => {
            left == right
        }
        _ => false,
    }
}

fn time_centiseconds(time: Time) -> Option<u64> {
    (time.hour <= 23 && time.minute <= 59 && time.second <= 59 && time.hundredths <= 99).then(
        || {
            (((u64::from(time.hour) * 60 + u64::from(time.minute)) * 60 + u64::from(time.second))
                * 100)
                + u64::from(time.hundredths)
        },
    )
}

fn datetime_centiseconds(date: Date, time: Time) -> Option<u64> {
    let year = date.actual_year()?;
    if !(1..=12).contains(&date.month) || !(1..=7).contains(&date.day_of_week) {
        return None;
    }
    let max_day = days_in_month(year, date.month);
    if date.day == 0 || date.day > max_day {
        return None;
    }
    let days = days_from_civil(i64::from(year), i64::from(date.month), i64::from(date.day));
    let expected_day_of_week = (days + 3).rem_euclid(7) as u8 + 1;
    if date.day_of_week != expected_day_of_week {
        return None;
    }
    let time = time_centiseconds(time)?;
    let shifted_days = days.checked_add(719_468)?;
    u64::try_from(shifted_days)
        .ok()?
        .checked_mul(8_640_000)?
        .checked_add(time)
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_prime = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn merge_notification(stored: &mut BACnetAuditNotification, incoming: &BACnetAuditNotification) {
    let incoming_is_target_report = incoming.target_timestamp.is_some();
    fill_missing(&mut stored.source_timestamp, &incoming.source_timestamp);
    fill_missing(&mut stored.target_timestamp, &incoming.target_timestamp);
    fill_missing(&mut stored.source_object, &incoming.source_object);
    fill_missing(&mut stored.source_comment, &incoming.source_comment);
    fill_missing(&mut stored.target_comment, &incoming.target_comment);
    fill_missing(&mut stored.source_user_id, &incoming.source_user_id);
    fill_missing(&mut stored.source_user_role, &incoming.source_user_role);
    fill_missing(&mut stored.target_object, &incoming.target_object);
    fill_missing(&mut stored.target_property, &incoming.target_property);
    fill_missing(&mut stored.target_priority, &incoming.target_priority);
    fill_missing(&mut stored.target_value, &incoming.target_value);
    fill_missing(&mut stored.result, &incoming.result);
    if incoming_is_target_report && incoming.current_value.is_some() {
        stored.current_value.clone_from(&incoming.current_value);
    } else {
        fill_missing(&mut stored.current_value, &incoming.current_value);
    }
}

fn fill_missing<T: Clone>(stored: &mut Option<T>, incoming: &Option<T>) {
    if stored.is_none() {
        stored.clone_from(incoming);
    }
}

#[cfg(test)]
mod timestamp_tests;
