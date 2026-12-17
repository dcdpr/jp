use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
struct Secs {
    #[serde(default, deserialize_with = "deserialize_secs")]
    value: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct Millis {
    #[serde(default, deserialize_with = "deserialize_millis")]
    value: Option<u32>,
}

#[test]
fn a_bare_integer_counts_the_unit() {
    assert_eq!(DurationUnit::Seconds.parse::<u32>("1440").unwrap(), 1440);
    assert_eq!(DurationUnit::Milliseconds.parse::<u32>("250").unwrap(), 250);
}

#[test]
fn a_duration_string_converts_to_the_unit() {
    assert_eq!(DurationUnit::Seconds.parse::<u32>("24h").unwrap(), 86_400);
    assert_eq!(DurationUnit::Seconds.parse::<u32>("1h 30m").unwrap(), 5_400);
    assert_eq!(DurationUnit::Seconds.parse::<u32>("1m30s").unwrap(), 90);
    assert_eq!(
        DurationUnit::Milliseconds.parse::<u32>("2s").unwrap(),
        2_000
    );
    assert_eq!(
        DurationUnit::Milliseconds.parse::<u32>("1500ms").unwrap(),
        1_500
    );
    assert_eq!(DurationUnit::Seconds.parse::<u32>("0s").unwrap(), 0);
}

#[test]
fn a_duration_with_a_remainder_below_the_unit_is_rejected() {
    let error = DurationUnit::Seconds.parse::<u32>("1500ms").unwrap_err();

    assert_eq!(
        error.to_string(),
        "`1500ms` is not a whole number of seconds"
    );
}

#[test]
fn a_duration_too_large_for_the_setting_is_rejected() {
    let error = DurationUnit::Seconds.parse::<u16>("24h").unwrap_err();

    assert_eq!(
        error.to_string(),
        "`24h` is too large for a setting in seconds"
    );
}

#[test]
fn an_unknown_unit_is_rejected() {
    let error = DurationUnit::Seconds.parse::<u32>("5 parsecs").unwrap_err();

    assert_eq!(
        error.to_string(),
        "`5 parsecs` is not a number of seconds or a duration such as `90s`, `5m`, or `24h`: \
         unknown time unit \"parsecs\", supported units: ns, us/µs, ms, sec, min, hours, days, \
         weeks, months, years (and few variations)"
    );
}

#[test]
fn deserializes_an_integer_or_a_duration_string() {
    let parsed: Secs = toml::from_str("value = 90").unwrap();
    assert_eq!(parsed.value, Some(90));

    let parsed: Secs = toml::from_str(r#"value = "1m30s""#).unwrap();
    assert_eq!(parsed.value, Some(90));

    let parsed: Millis = serde_json::from_str(r#"{"value":"2s"}"#).unwrap();
    assert_eq!(parsed.value, Some(2_000));

    let parsed: Millis = serde_json::from_str(r#"{"value":null}"#).unwrap();
    assert_eq!(parsed.value, None);

    let parsed: Millis = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed.value, None);
}

#[test]
fn deserializing_rejects_negative_and_out_of_range_integers() {
    let error = toml::from_str::<Secs>("value = -1").unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: integer `-1`, expected a number of seconds or a duration string such as \
         \"5m\""
    );

    let error = toml::from_str::<Secs>("value = 70000").unwrap_err();
    assert_eq!(
        error.message(),
        "`70000` is too large for a setting in seconds"
    );
}
