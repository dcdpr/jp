use jp_review_api::{AnchorView, Reply, Role, Status};
use pretty_assertions::assert_eq;

use super::*;
use crate::client::Method;

const BOUND: bool = true;
const UNBOUND: bool = false;

fn range() -> Target {
    Target::Range {
        path: "docs/a.md".to_owned(),
        version: 2,
        bytes: [4, 13],
        excerpt: "is **bold**".to_owned(),
    }
}

fn comment(range: Option<&str>, suggestion: Option<&str>, draft_reply: Option<&str>) -> Comment {
    Comment {
        id: "R-1h4k2m9#3".to_owned(),
        status: Status::Draft,
        role: Role::Reviewer,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        anchor: AnchorView {
            version: 2,
            path: Some("docs/a.md".to_owned()),
            range: range.map(ToOwned::to_owned),
            projected: None,
            outdated: false,
            resolved: None,
            replaced: None,
        },
        excerpt: range.map(|_| "is **bold**".to_owned()),
        body: "Name it.".to_owned(),
        body_html: "<p>Name it.</p>\n".to_owned(),
        suggestion: suggestion.map(ToOwned::to_owned),
        question: false,
        replies: vec![],
        moves: vec![],
        draft_reply: draft_reply.map(|body| Reply {
            role: Role::Reviewer,
            author: "Jane".to_owned(),
            created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
            body: body.to_owned(),
            body_html: String::new(),
            verdict: None,
            pass: None,
            change: None,
            suggestion: None,
            reference: None,
            proposal: None,
        }),
        resolved_at: None,
        proposal: None,
        reply_to: None,
    }
}

/// A delegated review's message goes to the profile the composer was opened
/// for, and may be empty.
#[test]
fn a_delegated_review_starts_under_its_profile() {
    let draft = Draft::delegate("rfd".to_owned(), "RFD review".to_owned(), None);

    assert_eq!(draft.kind.title(), "Review with RFD review");
    assert_eq!(draft.save(), "Start");
    assert_eq!(draft.automation, None);
    assert_eq!(problem(&draft), None);
    assert_eq!(
        call("R-1h4k2m9", &draft),
        Call::post(
            "/api/reviews/R-1h4k2m9/delegations".to_owned(),
            &DelegationRequest {
                profile: Some("rfd".to_owned()),
                message: None,
            }
        )
    );
}

/// What an automated review runs with unless the draft says otherwise.
const DEFAULTS: AutomateDefaults = AutomateDefaults {
    max_rounds: 10,
    escalate: true,
};

/// A delegated review's draft, on a server that runs automated reviews, with
/// the box that starts one checked or not.
fn delegating(automated: bool) -> Draft {
    let mut draft = Draft::delegate("rfd".to_owned(), "RFD review".to_owned(), Some(DEFAULTS));
    if let Some(settings) = &mut draft.automation {
        settings.automated = automated;
    }

    draft
}

/// On a server that runs automated reviews the draft holds their defaults, and
/// still starts one delegated review until the reviewer says otherwise.
#[test]
fn a_delegated_review_starts_alone_unless_it_is_automated() {
    let draft = delegating(false);

    assert_eq!(
        draft.automation,
        Some(Settings {
            automated: false,
            max_rounds: 10,
            escalate: true,
        })
    );
    assert!(!draft.automated());
    assert_eq!(draft.save(), "Start");
    assert_eq!(call("R-1h4k2m9", &draft), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/delegations".to_owned(),
        body: Some(r#"{"profile":"rfd"}"#.to_owned()),
    });
}

/// Checking the box makes the same draft start an automated review under its
/// profile, with the settings it holds and the message to the delegate.
#[test]
fn an_automated_review_starts_under_the_profile_with_its_settings() {
    let opened = delegating(true);
    let changed = Draft {
        body: " Look at the flags. ".to_owned(),
        automation: Some(Settings {
            automated: true,
            max_rounds: 3,
            escalate: false,
        }),
        ..opened.clone()
    };

    assert!(opened.automated());
    assert_eq!(opened.kind.title(), "Review with RFD review");
    assert_eq!(opened.save(), "Start automated review");
    assert_eq!(problem(&opened), None);
    assert_eq!(call("R-1h4k2m9", &opened), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/automations".to_owned(),
        body: Some(r#"{"profile":"rfd","max_rounds":10,"escalate":true}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &changed), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/automations".to_owned(),
        body: Some(
            r#"{"profile":"rfd","max_rounds":3,"escalate":false,"message":" Look at the flags. "}"#
                .to_owned()
        ),
    });
}

/// A rounds field that holds no number reads as no rounds, which an automated
/// review can't start with; a delegated review doesn't read the field.
#[test]
fn an_automated_review_needs_a_round() {
    let no_rounds = |automated| Draft {
        automation: Some(Settings {
            automated,
            max_rounds: 0,
            escalate: true,
        }),
        ..delegating(automated)
    };

    assert_eq!(problem(&no_rounds(true)), Some("Run at least one round."));
    assert_eq!(problem(&no_rounds(false)), None);
}

/// The settings survive a reload of the tab with the rest of the draft.
#[test]
fn an_automated_review_draft_round_trips_through_storage() {
    let draft = Draft {
        body: "Look.".to_owned(),
        ..delegating(true)
    };
    let stored = encode(&draft);

    assert_eq!(
        stored,
        r#"{"kind":{"delegate":{"profile":"rfd","label":"RFD review"}},"body":"Look.","automation":{"automated":true,"max_rounds":10,"escalate":true}}"#
    );
    assert_eq!(decode(&stored), Some(draft));
}

/// A suggestion starts from the raw source the range covers, Markdown syntax
/// included.
#[test]
fn a_suggestion_starts_from_the_source_of_its_range() {
    assert_eq!(
        Draft::suggestion(range()).replacement.as_deref(),
        Some("is **bold**")
    );
    assert_eq!(Draft::suggestion(Target::Review).replacement, None);
    assert_eq!(Draft::comment(range()).replacement, None);
}

#[test]
fn a_comment_on_a_range_names_its_version_and_bytes() {
    let draft = Draft {
        body: "Name it.".to_owned(),
        ..Draft::suggestion(range())
    };

    assert_eq!(call("R-1h4k2m9", &draft), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments".to_owned(),
        body: Some(
            r#"{"anchor":{"version":2,"path":"docs/a.md","bytes":[4,13]},"body":"Name it.","suggestion":"is **bold**"}"#
                .to_owned()
        ),
    });
}

/// Only a comment on a range can be a suggestion.
#[test]
fn comments_on_the_review_and_a_file_carry_no_suggestion() {
    let on_review = Draft {
        body: "Overall.".to_owned(),
        replacement: Some("stray".to_owned()),
        ..Draft::comment(Target::Review)
    };
    let on_file = Draft {
        body: "File.".to_owned(),
        ..Draft::comment(Target::File {
            path: "docs/a.md".to_owned(),
            version: 3,
        })
    };

    assert_eq!(
        call("R-1h4k2m9", &on_review).body.as_deref(),
        Some(r#"{"body":"Overall."}"#)
    );
    assert_eq!(
        call("R-1h4k2m9", &on_file).body.as_deref(),
        Some(r#"{"anchor":{"version":3,"path":"docs/a.md"},"body":"File."}"#)
    );
}

/// A question draft omits any stray `replacement` when serialized.
#[test]
fn a_question_on_a_range_suggests_nothing() {
    let draft = Draft {
        body: "Why bold?".to_owned(),
        replacement: Some("stray".to_owned()),
        ..Draft::question(range())
    };

    assert_eq!(call("R-1h4k2m9", &draft), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments".to_owned(),
        body: Some(
            r#"{"anchor":{"version":2,"path":"docs/a.md","bytes":[4,13]},"body":"Why bold?","question":true}"#
                .to_owned()
        ),
    });
}

/// Editing a draft always sends `question` so a question can be toggled back to
/// a regular comment.
#[test]
fn an_edit_keeps_or_changes_whether_it_is_a_question() {
    let question = Comment {
        question: true,
        ..comment(Some("4"), None, None)
    };
    let asked = Draft::edit(&question).unwrap();
    let unasked = Draft {
        question: false,
        ..asked.clone()
    };

    assert!(asked.question);
    assert_eq!(
        call("R-1h4k2m9", &asked).body.as_deref(),
        Some(r#"{"body":"Name it.","question":true,"draft":"comment"}"#)
    );
    assert_eq!(
        call("R-1h4k2m9", &unasked).body.as_deref(),
        Some(r#"{"body":"Name it.","question":false,"draft":"comment"}"#)
    );
}

#[test]
fn only_a_comment_suggesting_nothing_can_be_a_question() {
    assert!(Draft::comment(range()).can_ask());
    assert!(Draft::edit(&comment(None, None, None)).unwrap().can_ask());
    assert!(!Draft::suggestion(range()).can_ask());
    assert!(
        !Draft::edit(&comment(Some("4"), Some("is bold"), None))
            .unwrap()
            .can_ask()
    );
    assert!(!Draft::reply(&comment(None, None, None)).unwrap().can_ask());
}

#[test]
fn an_edit_patches_the_draft_comment() {
    let draft = Draft::edit(&comment(Some("4:1-4:9"), Some("is bold"), None)).unwrap();

    assert_eq!(draft.kind, Kind::Edit {
        number: 3,
        excerpt: Some("is **bold**".to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &draft), Call {
        method: Method::Patch,
        url: "/api/reviews/R-1h4k2m9/comments/3".to_owned(),
        body: Some(
            r#"{"body":"Name it.","suggestion":"is bold","question":false,"draft":"comment"}"#
                .to_owned()
        ),
    });
}

/// A comment on a whole file has no range a suggestion could replace.
#[test]
fn an_edit_of_a_comment_without_a_range_cannot_suggest() {
    let draft = Draft::edit(&comment(None, None, None)).unwrap();

    assert_eq!(draft.kind.excerpt(), None);
    assert_eq!(
        Draft::edit(&comment(Some("4"), None, None))
            .unwrap()
            .kind
            .excerpt(),
        Some("is **bold**")
    );
}

#[test]
fn a_reply_starts_from_the_draft_reply_and_replaces_it() {
    let draft = Draft::reply(&comment(None, None, Some("Still wrong."))).unwrap();

    assert_eq!(draft.body, "Still wrong.");
    assert_eq!(call("R-1h4k2m9", &draft), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/replies".to_owned(),
        body: Some(r#"{"body":"Still wrong."}"#.to_owned()),
    });
}

/// A pass sends every comment waiting on the assistant, and a message only when
/// there is one.
#[test]
fn a_pass_sends_everything_pending_with_an_optional_message() {
    let silent = Draft::pass(BOUND);
    let message = Draft {
        body: "Focus on the intro.".to_owned(),
        ..Draft::pass(BOUND)
    };

    assert_eq!(call("R-1h4k2m9", &silent), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/passes".to_owned(),
        body: Some("{}".to_owned()),
    });
    assert_eq!(
        call("R-1h4k2m9", &message).body.as_deref(),
        Some(r#"{"message":"Focus on the intro."}"#)
    );
}

#[test]
fn unbound_review_pass_draft_sends_trimmed_conversation_id() {
    let unnamed = Draft::pass(UNBOUND);
    let blank = Draft {
        conversation: Some("  ".to_owned()),
        ..Draft::pass(UNBOUND)
    };
    let named = Draft {
        body: "Focus on the intro.".to_owned(),
        conversation: Some(" jp-c17629384710\n".to_owned()),
        ..Draft::pass(UNBOUND)
    };

    assert_eq!(Draft::pass(BOUND).conversation, None);
    assert_eq!(unnamed.conversation.as_deref(), Some(""));
    assert_eq!(call("R-1h4k2m9", &unnamed).body.as_deref(), Some("{}"));
    assert_eq!(call("R-1h4k2m9", &blank).body.as_deref(), Some("{}"));
    assert_eq!(call("R-1h4k2m9", &named), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/passes".to_owned(),
        body: Some(
            r#"{"message":"Focus on the intro.","conversation":"jp-c17629384710"}"#.to_owned()
        ),
    });
}

#[test]
fn once_bound_removes_blank_conversation_field_and_keeps_typed_id() {
    let blank = Draft {
        body: "Focus on the intro.".to_owned(),
        conversation: Some("  ".to_owned()),
        ..Draft::pass(UNBOUND)
    };
    let named = Draft {
        conversation: Some("jp-c17629384710".to_owned()),
        ..Draft::pass(UNBOUND)
    };

    assert_eq!(
        blank.once_bound(),
        Some(Draft {
            body: "Focus on the intro.".to_owned(),
            ..Draft::pass(BOUND)
        })
    );
    assert_eq!(named.once_bound(), None);
    assert_eq!(Draft::pass(BOUND).once_bound(), None);
    assert_eq!(Draft::comment(range()).once_bound(), None);
}

#[test]
fn a_draft_needs_something_to_say_before_it_saves() {
    assert_eq!(
        problem(&Draft::comment(range())),
        Some("Write a comment, or suggest a change.")
    );
    assert_eq!(
        problem(&Draft::suggestion(range())),
        None,
        "a bare suggestion"
    );
    assert_eq!(
        problem(&Draft::question(range())),
        Some("Write a question.")
    );
    assert_eq!(
        problem(&Draft::reply(&comment(None, None, None)).unwrap()),
        Some("Write a reply.")
    );
    assert_eq!(problem(&Draft::pass(BOUND)), None);
    assert_eq!(problem(&Draft::pass(UNBOUND)), None);
}

#[test]
fn a_draft_round_trips_through_storage() {
    let draft = Draft {
        body: "Name it.".to_owned(),
        ..Draft::suggestion(range())
    };
    let stored = encode(&draft);

    assert_eq!(
        stored,
        r#"{"kind":{"comment":{"on":{"range":{"path":"docs/a.md","version":2,"bytes":[4,13],"excerpt":"is **bold**"}}}},"body":"Name it.","replacement":"is **bold**"}"#
    );
    assert_eq!(decode(&stored), Some(draft));
    assert_eq!(decode(r#"{"kind":"poem"}"#), None);

    let question = Draft {
        body: "Why?".to_owned(),
        ..Draft::question(Target::Review)
    };
    let stored = encode(&question);
    assert_eq!(
        stored,
        r#"{"kind":{"comment":{"on":"review"}},"body":"Why?","question":true}"#
    );
    assert_eq!(decode(&stored), Some(question));
    assert_eq!(key("R-1h4k2m9"), "jp-review:composer:R-1h4k2m9");
}

/// An answer to a proposal sends its note when there is one, and only a
/// dismissal can be shared: an endorsement or a referral goes with the next
/// pass anyway.
#[test]
fn an_answer_to_a_proposal_sends_its_note_and_shares_only_a_dismissal() {
    let proposal = comment(None, None, None);
    let dismissal = Draft {
        body: "  ".to_owned(),
        share: true,
        ..Draft::answer(&proposal, Answer::Dismiss).unwrap()
    };
    let endorsement = Draft {
        body: "And say why.".to_owned(),
        share: true,
        ..Draft::answer(&proposal, Answer::Endorse).unwrap()
    };
    let referral = Draft {
        body: "Is this right?".to_owned(),
        share: true,
        ..Draft::answer(&proposal, Answer::Refer).unwrap()
    };

    assert_eq!(problem(&dismissal), None, "a note may be empty");
    assert_eq!(call("R-1h4k2m9", &dismissal), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/dismiss".to_owned(),
        body: Some(r#"{"share":true}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &endorsement), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/endorse".to_owned(),
        body: Some(r#"{"note":"And say why."}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &referral), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/refer".to_owned(),
        body: Some(r#"{"note":"Is this right?"}"#.to_owned()),
    });
    assert_eq!(dismissal.kind.title(), "Dismiss #3");
    assert_eq!(endorsement.kind.save(), "Endorse");
    assert_eq!(referral.kind.title(), "Refer #3");
    assert_eq!(referral.kind.save(), "Refer");
    assert_eq!(
        referral.kind.hint(),
        "Optional note for the assistant, such as what to check (shown under the proposal)"
    );
    assert!(dismissal.kind.can_share());
    assert!(!referral.kind.can_share());
}

/// Only a referral can let the assistant edit files: one proposal or all of
/// them, and never an endorsement or a dismissal, whatever the draft holds.
#[test]
fn only_a_referral_lets_the_assistant_edit() {
    let proposal = comment(None, None, None);
    let referral = Draft {
        edit: true,
        ..Draft::answer(&proposal, Answer::Refer).unwrap()
    };
    let referrals = Draft {
        edit: true,
        ..Draft::settle(vec![6, 7], Answer::Refer)
    };
    let endorsement = Draft {
        edit: true,
        ..Draft::answer(&proposal, Answer::Endorse).unwrap()
    };
    let dismissals = Draft {
        edit: true,
        ..Draft::settle(vec![3], Answer::Dismiss)
    };

    assert_eq!(call("R-1h4k2m9", &referral), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/refer".to_owned(),
        body: Some(r#"{"edit":true}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &referrals), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/proposals/refer".to_owned(),
        body: Some(r#"{"comments":[6,7],"edit":true}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &endorsement), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/comments/3/endorse".to_owned(),
        body: Some("{}".to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &dismissals), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/proposals/dismiss".to_owned(),
        body: Some(r#"{"comments":[3]}"#.to_owned()),
    });
    assert!(referral.kind.can_edit());
    assert!(referrals.kind.can_edit());
    assert!(!endorsement.kind.can_edit());
    assert!(!dismissals.kind.can_edit());
}

/// Answering every listed proposal names them, with the note on each, and
/// shares only a dismissal.
#[test]
fn answering_listed_proposals_names_them_with_the_note() {
    let dismissal = Draft {
        body: "Out of scope.".to_owned(),
        share: true,
        ..Draft::settle(vec![3, 5], Answer::Dismiss)
    };
    let endorsement = Draft {
        share: true,
        ..Draft::settle(vec![4], Answer::Endorse)
    };
    let referral = Draft {
        share: true,
        ..Draft::settle(vec![6, 7], Answer::Refer)
    };

    assert_eq!(call("R-1h4k2m9", &dismissal), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/proposals/dismiss".to_owned(),
        body: Some(r#"{"comments":[3,5],"note":"Out of scope.","share":true}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &endorsement), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/proposals/endorse".to_owned(),
        body: Some(r#"{"comments":[4]}"#.to_owned()),
    });
    assert_eq!(call("R-1h4k2m9", &referral), Call {
        method: Method::Post,
        url: "/api/reviews/R-1h4k2m9/proposals/refer".to_owned(),
        body: Some(r#"{"comments":[6,7]}"#.to_owned()),
    });
    assert_eq!(dismissal.kind.title(), "Dismiss 2 proposals");
    assert_eq!(endorsement.kind.title(), "Endorse 1 proposal");
    assert_eq!(referral.kind.title(), "Refer 2 proposals");
    assert_eq!(dismissal.kind.save(), "Dismiss all");
    assert_eq!(referral.kind.save(), "Refer all");
}

/// A composer opened and left empty, as the Send button's is until the reviewer
/// types, is gone after a reload rather than open again.
#[test]
fn only_a_draft_something_was_written_in_is_kept() {
    let empty = Draft::pass(BOUND);
    let message = Draft {
        body: "Focus on the intro.".to_owned(),
        ..Draft::pass(BOUND)
    };
    let unnamed = Draft::pass(UNBOUND);
    let named = Draft {
        conversation: Some("jp-c17629384710".to_owned()),
        ..Draft::pass(UNBOUND)
    };
    let untouched = Draft::suggestion(range());
    let suggested = Draft {
        replacement: Some("is bold".to_owned()),
        ..Draft::suggestion(range())
    };

    assert_eq!(encode_edited(None), None);
    assert_eq!(encode_edited(Some(&empty)), None);
    assert_eq!(encode_edited(Some(&unnamed)), None);
    assert_eq!(
        encode_edited(Some(&named)).as_deref(),
        Some(r#"{"kind":"pass","body":"","conversation":"jp-c17629384710"}"#)
    );
    assert_eq!(
        encode_edited(Some(&untouched)),
        None,
        "the suggestion is its excerpt"
    );
    assert_eq!(encode_edited(Some(&message)), Some(encode(&message)));
    assert_eq!(encode_edited(Some(&suggested)), Some(encode(&suggested)));

    assert_eq!(
        decode_edited(&encode(&empty)),
        None,
        "stored by an older build"
    );
    assert_eq!(decode_edited(&encode(&message)), Some(message));
    assert_eq!(decode_edited(&encode(&named)), Some(named));
}

#[test]
fn the_composer_says_what_it_writes() {
    assert_eq!(
        Draft::comment(range()).title(),
        "Comment on a passage of docs/a.md, version 2"
    );
    assert_eq!(
        Draft::question(range()).title(),
        "Ask about a passage of docs/a.md, version 2"
    );
    assert_eq!(
        Draft::question(Target::Review).title(),
        "Ask about the review"
    );
    assert_eq!(Kind::Reply { number: 3 }.title(), "Reply to #3");
    assert_eq!(Kind::Pass.save(), "Send");
    assert!(Kind::Comment { on: range() }.can_unsuggest());
    assert!(
        !Kind::Edit {
            number: 3,
            excerpt: None,
        }
        .can_unsuggest()
    );
}
