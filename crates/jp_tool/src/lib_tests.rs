use super::*;

#[test]
fn question_id_rejects_dot() {
    assert_eq!("has.dot".parse::<QuestionId>(), Err(InvalidQuestionId));
    assert_eq!(
        QuestionId::try_from("has.dot".to_owned()),
        Err(InvalidQuestionId)
    );
    assert_eq!(QuestionId::try_from("has.dot"), Err(InvalidQuestionId));
}

#[test]
fn question_id_rejects_empty() {
    assert_eq!("".parse::<QuestionId>(), Err(InvalidQuestionId));
    assert_eq!(QuestionId::try_from(String::new()), Err(InvalidQuestionId));
    assert_eq!(QuestionId::try_from(""), Err(InvalidQuestionId));

    // Rejected at the deserialization boundary too.
    assert!(serde_json::from_str::<QuestionId>("\"\"").is_err());

    // And through every constructor.
    assert!(Question::text("", "?").is_err());
    assert!(Question::boolean("", "?").is_err());
    assert!(Question::select("", "?").is_err());
    assert!(Question::secret("", "?").is_err());
}

#[test]
fn question_id_accepts_plain() {
    let id: QuestionId = "overwrite_file".parse().unwrap();
    assert_eq!(id, "overwrite_file");
    assert_eq!(id.as_str(), "overwrite_file");
    assert_eq!(id.to_string(), "overwrite_file");
}

#[test]
fn question_id_deserialize_validates() {
    let id: QuestionId = serde_json::from_str("\"confirm\"").unwrap();
    assert_eq!(id, "confirm");

    // A dotted id is rejected at the deserialization boundary.
    assert!(serde_json::from_str::<QuestionId>("\"a.b\"").is_err());
}

#[test]
fn question_id_serializes_transparently() {
    let id: QuestionId = "confirm".parse().unwrap();
    assert_eq!(serde_json::to_string(&id).unwrap(), "\"confirm\"");
}

#[test]
fn question_constructors_reject_dotted_id() {
    assert!(Question::boolean("a.b", "?").is_err());
    assert!(Question::text("a.b", "?").is_err());
    assert!(Question::select("a.b", "?").is_err());

    let q = Question::boolean("confirm", "Proceed?").unwrap();
    assert_eq!(q.id, "confirm");
}

#[test]
fn answer_type_serializes_with_internal_type_tag() {
    use serde_json::json;

    assert_eq!(
        serde_json::to_value(AnswerType::Boolean).unwrap(),
        json!({ "type": "boolean" })
    );
    assert_eq!(
        serde_json::to_value(AnswerType::Text).unwrap(),
        json!({ "type": "text" })
    );
    assert_eq!(
        serde_json::to_value(AnswerType::Secret).unwrap(),
        json!({ "type": "secret" })
    );
    assert_eq!(
        serde_json::to_value(AnswerType::Select {
            options: vec!["a".to_owned()]
        })
        .unwrap(),
        json!({ "type": "select", "options": ["a"] })
    );

    let secret: AnswerType = serde_json::from_value(json!({ "type": "secret" })).unwrap();
    assert_eq!(secret, AnswerType::Secret);
}

#[test]
fn answer_type_deserializes_internally_tagged_shape() {
    use serde_json::json;

    assert_eq!(
        serde_json::from_value::<AnswerType>(json!({ "type": "boolean" })).unwrap(),
        AnswerType::Boolean
    );
    assert_eq!(
        serde_json::from_value::<AnswerType>(json!({ "type": "text" })).unwrap(),
        AnswerType::Text
    );
    assert_eq!(
        serde_json::from_value::<AnswerType>(json!({ "type": "select", "options": ["a"] }))
            .unwrap(),
        AnswerType::Select {
            options: vec!["a".to_owned()]
        }
    );
}

#[test]
fn answer_type_deserializes_legacy_externally_tagged_shape() {
    use serde_json::json;

    // Tools that print the wire format by hand, such as shell scripts, emit
    // this shape and cannot be rebuilt against a newer `jp_tool`.
    assert_eq!(
        serde_json::from_value::<AnswerType>(json!("Boolean")).unwrap(),
        AnswerType::Boolean
    );
    assert_eq!(
        serde_json::from_value::<AnswerType>(json!("Text")).unwrap(),
        AnswerType::Text
    );
    assert_eq!(
        serde_json::from_value::<AnswerType>(json!({ "Select": { "options": ["a", "b"] } }))
            .unwrap(),
        AnswerType::Select {
            options: vec!["a".to_owned(), "b".to_owned()]
        }
    );
}

#[test]
fn answer_type_rejects_unknown_shape_in_current_format_terms() {
    use serde_json::json;

    // The error reaches tool authors through the malformed-inquiry message, so
    // it describes the current format rather than the legacy one.
    let error = serde_json::from_value::<AnswerType>(json!("Maybe")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid type: string \"Maybe\", expected internally tagged enum AnswerType"
    );

    // `Secret` postdates the legacy format, so its legacy spelling is not a
    // legacy shape.
    let error = serde_json::from_value::<AnswerType>(json!("Secret")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid type: string \"Secret\", expected internally tagged enum AnswerType"
    );

    let error = serde_json::from_value::<AnswerType>(json!({ "type": "maybe" })).unwrap_err();
    assert_eq!(
        error.to_string(),
        "unknown variant `maybe`, expected one of `boolean`, `select`, `text`, `secret`"
    );
}

#[test]
fn question_secret_constructor() {
    let q = Question::secret("passphrase", "Enter passphrase").unwrap();
    assert_eq!(q.id, "passphrase");
    assert_eq!(q.answer_type, AnswerType::Secret);
    assert!(Question::secret("a.b", "?").is_err());
}

fn error_outcome() -> Outcome {
    Outcome::Error {
        message: "boom".to_owned(),
        trace: vec![],
        transient: false,
    }
}

fn question_outcome() -> Outcome {
    Outcome::NeedsInput {
        question: Question::boolean("proceed", "Proceed?").unwrap(),
    }
}

#[test]
fn outcome_accessors_return_their_own_variant() {
    assert_eq!(
        Outcome::from("done").into_content().as_deref(),
        Some("done")
    );
    assert_eq!(Outcome::from("done").unwrap_content(), "done");
    assert_eq!(error_outcome().unwrap_error_message(), "boom");
    assert_eq!(
        question_outcome().unwrap_question(),
        Question::boolean("proceed", "Proceed?").unwrap()
    );
}

#[test]
fn into_content_is_none_for_other_variants() {
    assert_eq!(error_outcome().into_content(), None);
    assert_eq!(question_outcome().into_content(), None);
}

#[test]
#[should_panic(
    expected = r#"expected a success outcome, got Error { message: "boom", trace: [], transient: false }"#
)]
fn unwrap_content_panics_with_the_outcome_it_got() {
    error_outcome().unwrap_content();
}

#[test]
#[should_panic(expected = r#"expected an error outcome, got Success { content: "done" }"#)]
fn unwrap_error_message_panics_with_the_outcome_it_got() {
    Outcome::from("done").unwrap_error_message();
}

#[test]
#[should_panic(expected = r#"expected a needs_input outcome, got Success { content: "done" }"#)]
fn unwrap_question_panics_with_the_outcome_it_got() {
    Outcome::from("done").unwrap_question();
}
