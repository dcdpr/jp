use super::*;

#[test]
fn parses_unlimited_in_any_case() {
    assert_eq!(
        "unlimited".parse::<SizeThreshold>().unwrap(),
        SizeThreshold::Unlimited
    );
    assert_eq!(
        " Unlimited ".parse::<SizeThreshold>().unwrap(),
        SizeThreshold::Unlimited
    );
}

#[test]
fn parses_sizes() {
    assert_eq!(
        "256KB".parse::<SizeThreshold>().unwrap(),
        SizeThreshold::Bytes(ByteSize::from_bytes(262_144))
    );
    assert_eq!(
        "2048".parse::<SizeThreshold>().unwrap(),
        SizeThreshold::Bytes(ByteSize::from_bytes(2048))
    );
}

#[test]
fn parse_error_names_unlimited() {
    let error = "lots".parse::<SizeThreshold>().unwrap_err().to_string();

    assert_eq!(
        error,
        "invalid size `lots`: expected a leading byte count, or `unlimited`"
    );
}

#[test]
fn display_round_trips() {
    for threshold in [
        SizeThreshold::Unlimited,
        SizeThreshold::DEFAULT,
        SizeThreshold::Bytes(ByteSize::from_bytes(1500)),
    ] {
        let parsed: SizeThreshold = threshold.to_string().parse().unwrap();
        assert_eq!(parsed, threshold);
    }
}

#[test]
fn deserializes_strings_and_integers() {
    let from_string: SizeThreshold = serde_json::from_value(serde_json::json!("1MB")).unwrap();
    let from_integer: SizeThreshold = serde_json::from_value(serde_json::json!(1024)).unwrap();
    let unlimited: SizeThreshold = serde_json::from_value(serde_json::json!("unlimited")).unwrap();

    assert_eq!(
        from_string,
        SizeThreshold::Bytes(ByteSize::from_bytes(1_048_576))
    );
    assert_eq!(
        from_integer,
        SizeThreshold::Bytes(ByteSize::from_bytes(1024))
    );
    assert_eq!(unlimited, SizeThreshold::Unlimited);
}

#[test]
fn serializes_as_a_string() {
    assert_eq!(
        serde_json::to_value(SizeThreshold::DEFAULT).unwrap(),
        serde_json::json!("256KB")
    );
    assert_eq!(
        serde_json::to_value(SizeThreshold::Unlimited).unwrap(),
        serde_json::json!("unlimited")
    );
}
