//! `write`'s and `writem`'s arguments, read with the one-shot parsers:
//! each write's object, property, value and priority, and the value's text
//! as typed without its `@P`, which the planner reads again (#2979).

use bacnet_ops::{Priority, parse};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;

/// One property write inside a WritePropertyMultiple object entry:
/// property, array index, value, priority, and the value's text without
/// its priority ([`without_priority`]).
pub(crate) type PropertyWrite = (
    PropertyIdentifier,
    Option<u32>,
    PropertyValue,
    Option<Priority>,
    String,
);

/// All property writes for one object: object type, instance and its property writes.
pub(crate) type ObjectWrites = (ObjectType, u32, Vec<PropertyWrite>);

/// `value`'s text without the `@P` the value grammar read a `priority`
/// from, as the TUI's command bar keeps it: the planner parses the value
/// again from this text, without a priority (#2979).
pub(crate) fn without_priority(value: &str, priority: Option<Priority>) -> &str {
    match priority {
        Some(_) => value.rsplit_once('@').map_or(value, |(text, _)| text),
        None => value,
    }
}

/// Parse `writem`'s specs: each object specifier is followed by its
/// `property=value[@priority]` writes, which a comma separates (see
/// [`split_writes`] for which commas do).
pub(crate) fn parse_write_multiple(specs: &[String]) -> Result<Vec<ObjectWrites>, String> {
    let mut words = specs.iter();
    let mut objects = Vec::new();
    while let Some(object) = words.next() {
        let (object_type, instance) = parse::parse_object_specifier(object)?;
        let writes = words
            .next()
            .ok_or_else(|| format!("expected property=value after {object}"))?;
        let props = split_writes(writes)
            .into_iter()
            .map(|pair| {
                let pair = pair.trim();
                let (property, value) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("expected 'property=value', got '{pair}'"))?;
                let (property, index) = parse::parse_property(property)?;
                let (parsed, priority) =
                    parse::parse_value_for_with_priority(object_type, property, index, value)?;
                let text = without_priority(value, priority).to_string();
                Ok((property, index, parsed, priority, text))
            })
            .collect::<Result<_, String>>()?;
        objects.push((object_type, instance, props));
    }
    Ok(objects)
}

/// Cut one object's writes word into its `property=value[@priority]`
/// pieces. A comma ends a write only when the text after it reads as a
/// property (a name or number with an optional `[index]`, as
/// `parse::parse_property` takes it) and then an `=`; any other comma
/// belongs to the value, so `object:ai,1` and `in-alarm,fault` stay whole.
/// A value that opens with a double quote runs to its closing quote, as the
/// value grammar reads it (an escaped `\"` doesn't close it), and a comma
/// inside it never ends a write, whatever follows it; that applies when the
/// closing quote ends the write or is followed by `,` or `@`, so a stray
/// quote elsewhere is plain text, as it was.
fn split_writes(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut scan = value_start(text, 0);
    while let Some(found) = text[scan..].find(',') {
        let comma = scan + found;
        if starts_write(&text[comma + 1..]) {
            pieces.push(&text[start..comma]);
            start = comma + 1;
            scan = value_start(text, start);
        } else {
            scan = comma + 1;
        }
    }
    pieces.push(&text[start..]);
    pieces
}

/// Where the commas of the write that begins at `start` may end it: past
/// its `=`, and past a quoted value's closing quote.
fn value_start(text: &str, start: usize) -> usize {
    let Some(eq) = text[start..].find('=') else {
        return start;
    };
    let value = start + eq + 1;
    let quoted = text[value..].trim_start();
    if !quoted.starts_with('"') {
        return value;
    }
    // Its closing quote as the value grammar reads it: an escaped quote
    // doesn't close it, and a bad escape stays in the value, for the
    // grammar to name.
    let Some(close) = bacnet_ops::quoted::end(quoted) else {
        return value;
    };
    let after = &quoted[close..];
    if after.is_empty() || after.starts_with([',', '@']) {
        text.len() - after.len()
    } else {
        value
    }
}

/// Whether `text`, the rest of the word after a comma, begins another
/// write: a property specifier up to the next `=`.
fn starts_write(text: &str) -> bool {
    text.split_once('=')
        .is_some_and(|(property, _)| parse::parse_property(property).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn writem_specs_are_objects_each_with_its_writes() {
        let specs = parse_write_multiple(&words("av:1 pv=72.5@8,ol[2]=3 bv:2 pv=active")).unwrap();
        assert_eq!(specs.len(), 2);
        let (object_type, instance, writes) = &specs[0];
        assert_eq!((*object_type, *instance), (ObjectType::ANALOG_VALUE, 1));
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0].0, PropertyIdentifier::PRESENT_VALUE);
        assert_eq!(writes[0].3, Some(Priority::MANUAL_OPERATOR));
        assert_eq!(writes[1].1, Some(2));
        assert_eq!(specs[1].0, ObjectType::BINARY_VALUE);
    }

    /// An object word in the coming BACnet RDF encoding's `type,instance`
    /// form names the same object, and so does a value: the comma ends a
    /// write only before a property and an `=` (#2482).
    #[test]
    fn writem_objects_take_the_comma_form_and_values_keep_their_commas() {
        // What each spelling writes; the texts kept differ as typed.
        let read = |text: &str| {
            let writes = |props: Vec<PropertyWrite>| -> Vec<_> {
                props
                    .into_iter()
                    .map(|(p, i, v, pri, _)| (p, i, v, pri))
                    .collect()
            };
            parse_write_multiple(&words(text)).map(|objects| {
                let objects = objects.into_iter();
                objects
                    .map(|(t, n, props)| (t, n, writes(props)))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            read("analog-value,1 pv=72.5@8,ol[2]=3 bv,2 pv=active"),
            read("av:1 pv=72.5@8,ol[2]=3 bv:2 pv=active")
        );
        assert_eq!(read("nc:1 pv=object:ai,1"), read("nc:1 pv=object:ai:1"));
        assert_eq!(
            read("nc:1 pv=object:ai,1,desc=x"),
            read("nc:1 pv=object:ai:1,desc=x")
        );
    }

    fn pieces(text: &str) -> Vec<&str> {
        split_writes(text)
    }

    #[test]
    fn a_comma_ends_a_write_only_before_a_property_and_an_equals_sign() {
        assert_eq!(pieces("pv=1,desc=x"), ["pv=1", "desc=x"]);
        assert_eq!(pieces("pv=72.5@8,ol[2]=3"), ["pv=72.5@8", "ol[2]=3"]);
        assert_eq!(pieces("pv=1, 85=2"), ["pv=1", " 85=2"]);
        // A comma inside a value: an object, bits, an enumeration list, a
        // date form.
        for whole in [
            "pv=object:ai,1",
            "pv=object:128,5",
            "ef=in-alarm,fault",
            "ee=to-offnormal,to-normal",
            "pv=2026-10-19,Mon",
            "st=*,*,1",
            "desc=a,b,c",
            "desc=a,",
            "desc=,x",
        ] {
            assert_eq!(pieces(whole), [whole], "{whole}");
        }
        // `fan` is no property, so the text after it stays in the value.
        assert!(parse::parse_property("fan").is_err());
        assert_eq!(pieces("desc=heat, fan=auto"), ["desc=heat, fan=auto"]);
        // `mode` is one, so the same sentence splits there.
        assert!(parse::parse_property("mode").is_ok());
        assert_eq!(pieces("desc=heat, mode=auto"), ["desc=heat", " mode=auto"]);
    }

    #[test]
    fn a_quoted_value_is_never_split() {
        assert_eq!(
            pieces("desc=\"heat, mode=auto\",pv=1"),
            ["desc=\"heat, mode=auto\"", "pv=1"]
        );
        assert_eq!(pieces("desc=\"a, pv=1\"@8"), ["desc=\"a, pv=1\"@8"]);
        assert_eq!(
            pieces("on=\"x,y\", desc=\"p,q\""),
            ["on=\"x,y\"", " desc=\"p,q\""]
        );
        // An unbalanced or mid-value quote is plain text, as before.
        assert_eq!(pieces("desc=\"a,on=\"b\""), ["desc=\"a", "on=\"b\""]);
        assert_eq!(pieces("desc=\"a, mode=auto"), ["desc=\"a", " mode=auto"]);
        let (_, _, writes) =
            &parse_write_multiple(&words("ai:1 desc=\"heat,mode=auto\"")).unwrap()[0];
        assert_eq!(
            writes[0].2,
            PropertyValue::CharacterString("heat,mode=auto".into())
        );
        // An escaped quote doesn't close the value (#2993), so a shown
        // value pastes back whole.
        assert_eq!(
            pieces(r#"desc="a\", pv=1",pv=2"#),
            [r#"desc="a\", pv=1""#, "pv=2"]
        );
        // The shell gave these two words.
        let specs = ["ai:1", r#"desc="x\" -> \"safe",on="C:\\temp"@8"#].map(str::to_owned);
        let (_, _, writes) = &parse_write_multiple(&specs).unwrap()[0];
        assert_eq!(
            writes[0].2,
            PropertyValue::CharacterString(r#"x" -> "safe"#.into())
        );
        assert_eq!(
            writes[1].2,
            PropertyValue::CharacterString(r"C:\temp".into())
        );
        assert_eq!(writes[1].3.map(Priority::get), Some(8));
        // A bad escape keeps the value whole, so the grammar names it,
        // even when a property name follows a comma inside it.
        assert_eq!(
            pieces(r#"desc="C:\temp, pv=1",pv=2"#),
            [r#"desc="C:\temp, pv=1""#, "pv=2"]
        );
        let specs = ["ai:1", r#"desc="C:\temp, pv=1""#].map(str::to_owned);
        let error = parse_write_multiple(&specs).unwrap_err();
        assert!(
            error.contains(r"unknown escape \t at character 4"),
            "{error}"
        );
    }

    /// The splitter this replaced: every comma ended a write.
    fn split_at_every_comma(specs: &[String]) -> Result<Vec<ObjectWrites>, String> {
        let mut words = specs.iter();
        let mut objects = Vec::new();
        while let Some(object) = words.next() {
            let (object_type, instance) = parse::parse_object_specifier(object)?;
            let writes = words.next().ok_or("missing writes")?;
            let props = writes
                .split(',')
                .map(|pair| {
                    let (property, value) = pair.trim().split_once('=').ok_or("no =")?;
                    let (property, index) = parse::parse_property(property)?;
                    let (parsed, priority) =
                        parse::parse_value_for_with_priority(object_type, property, index, value)?;
                    Ok((
                        property,
                        index,
                        parsed,
                        priority,
                        without_priority(value, priority).into(),
                    ))
                })
                .collect::<Result<_, String>>()?;
            objects.push((object_type, instance, props));
        }
        Ok(objects)
    }

    use proptest::prelude::*;

    proptest! {
        /// Whatever the old splitter read, the new one reads the same.
        #[test]
        fn every_writem_valid_before_splits_into_the_same_writes(
            pairs in proptest::collection::vec(
                prop_oneof![
                    Just("pv=72.5".to_string()),
                    Just("pv=10@8".to_string()),
                    Just("ol[2]=3".to_string()),
                    Just("desc=\"Zone 3\"".to_string()),
                    Just("description=Zone".to_string()),
                    Just("85=4.5@16".to_string()),
                    Just("oos=true".to_string()),
                    "[a-z0-9\\[\\]=@ .\":-]{0,12}",
                ],
                1..5,
            ),
            join in prop_oneof![Just(","), Just(", "), Just(" ,")],
        ) {
            let specs = vec!["av:1".to_string(), pairs.join(join)];
            let before = split_at_every_comma(&specs);
            if before.is_ok() {
                prop_assert_eq!(parse_write_multiple(&specs), before);
            }
        }
    }

    /// The text the planner reads again parses to the value the whole
    /// word did, and names no priority: a value's own `@` stays (#2979).
    #[test]
    fn the_value_text_kept_is_the_value_without_its_priority() {
        let (object, property) = (ObjectType::ANALOG_VALUE, PropertyIdentifier::PRESENT_VALUE);
        let name = PropertyIdentifier::DESCRIPTION;
        for (property, word, kept) in [
            (property, "72.5@8", "72.5"),
            (property, "72.5", "72.5"),
            (property, "null@16", "null"),
            (name, "\"a@b\"@8", "\"a@b\""),
            (name, "\"a@8\"", "\"a@8\""),
        ] {
            let (value, priority) =
                parse::parse_value_for_with_priority(object, property, None, word).unwrap();
            let text = without_priority(word, priority);
            assert_eq!(text, kept, "{word}");
            let again = parse::parse_value_for_with_priority(object, property, None, text);
            assert_eq!(again, Ok((value, None)), "{word}");
        }
        let specs = parse_write_multiple(&words("av:1 pv=72.5@8,desc=\"a@b\"")).unwrap();
        let texts: Vec<&str> = specs[0].2.iter().map(|w| w.4.as_str()).collect();
        assert_eq!(texts, ["72.5", "\"a@b\""]);
    }

    #[test]
    fn a_malformed_writem_spec_is_refused() {
        for (text, error) in [
            ("av:1", "expected property=value after av:1"),
            ("av:1 pv", "expected 'property=value', got 'pv'"),
            ("nope:1 pv=1", ""),
        ] {
            let refused = parse_write_multiple(&words(text)).unwrap_err();
            assert!(refused.contains(error), "{text}: {refused}");
        }
    }
}
