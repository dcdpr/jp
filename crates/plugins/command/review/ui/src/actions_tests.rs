use jp_review_api::{AnchorView, Proposal, Reply, Suggested};
use pretty_assertions::assert_eq;

use super::*;

fn comment(status: Status, role: Role, replies: &[Role], draft_reply: bool) -> Comment {
    let reply = |role: Role| Reply {
        role,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        body: "Reply.".to_owned(),
        body_html: "<p>Reply.</p>\n".to_owned(),
        verdict: None,
        pass: None,
        change: None,
        suggestion: None,
        reference: None,
        proposal: None,
    };

    Comment {
        id: "R-1h4k2m9#3".to_owned(),
        status,
        role,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        anchor: AnchorView {
            version: 1,
            path: None,
            range: None,
            projected: None,
            outdated: false,
            resolved: None,
            replaced: None,
        },
        excerpt: None,
        body: "Body.".to_owned(),
        body_html: "<p>Body.</p>\n".to_owned(),
        suggestion: None,
        question: false,
        replies: replies.iter().copied().map(reply).collect(),
        moves: vec![],
        draft_reply: draft_reply.then(|| reply(Role::Reviewer)),
        resolved_at: None,
        proposal: None,
        reply_to: None,
    }
}

/// A proposal is endorsed, referred, or dismissed, and holds the next pass back
/// rather than going with it; answered, its text stays as the delegate wrote
/// it, and a dismissal can be reopened.
#[test]
fn a_proposal_is_answered_and_holds_the_pass_back() {
    let proposal = comment(Status::Proposed, Role::Reviewer, &[], false);
    let draft = comment(Status::Draft, Role::Reviewer, &[], false);
    let delegated = |status| Comment {
        proposal: Some(Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: None,
            referred_at: None,
            dismissed_at: None,
            shared: false,
        }),
        ..comment(status, Role::Reviewer, &[], false)
    };

    assert_eq!(actions(&proposal), [
        Action::Endorse,
        Action::Refer,
        Action::Dismiss
    ]);
    assert_eq!(actions(&delegated(Status::Draft)), []);
    assert_eq!(actions(&delegated(Status::Dismissed)), [Action::Reopen]);
    assert!(!awaits_assistant(&proposal));
    assert!(!awaits_assistant(&delegated(Status::Dismissed)));
    assert_eq!(pending(&[proposal.clone(), draft.clone()]), 1);
    assert_eq!(proposals(&[proposal, draft]), 1);
}

#[test]
fn a_card_offers_what_its_comment_allows() {
    let draft = comment(Status::Draft, Role::Reviewer, &[], false);
    let open = comment(Status::Open, Role::Reviewer, &[Role::Assistant], false);
    let replying = comment(Status::Open, Role::Reviewer, &[Role::Assistant], true);
    let resolved = comment(Status::Resolved, Role::Reviewer, &[], false);

    assert_eq!(actions(&draft), [Action::Edit, Action::Withdraw]);
    assert_eq!(actions(&open), [Action::Reply, Action::Resolve]);
    assert_eq!(actions(&replying), [
        Action::EditReply,
        Action::WithdrawReply,
        Action::Resolve
    ]);
    assert_eq!(actions(&resolved), [Action::Reopen]);
}

/// A comment whose thread holds a suggestion the reviewer can answer offers to
/// apply or reject it, before replying; a draft reply holds both back, since
/// either resolves the comment, and a suggestion already answered or replaced
/// offers neither.
#[test]
fn a_pending_suggestion_is_applied_or_rejected() {
    let suggesting = |pending: bool, draft_reply: bool| {
        let mut comment = comment(
            Status::Open,
            Role::Reviewer,
            &[Role::Assistant],
            draft_reply,
        );
        comment.replies[0].suggestion = Some(Suggested {
            anchor: comment.anchor.clone(),
            excerpt: Some("every interface".to_owned()),
            replacement: "loopback".to_owned(),
            applied_at: None,
            rejected_at: None,
            pending,
        });
        comment
    };

    assert_eq!(actions(&suggesting(true, false)), [
        Action::Apply,
        Action::Reject,
        Action::Reply,
        Action::Resolve
    ]);
    assert_eq!(actions(&suggesting(true, true)), [
        Action::EditReply,
        Action::WithdrawReply,
        Action::Resolve
    ]);
    assert_eq!(actions(&suggesting(false, false)), [
        Action::Reply,
        Action::Resolve
    ]);
    assert_eq!(Action::Apply.label(), "Apply");
    assert_eq!(Action::Reject.label(), "Reject");
}

/// A comment on a range of a file moves while it is a draft or open, a
/// delegate's once endorsed; one on the review or a whole file, a resolved one,
/// and a proposal waiting for an answer don't.
#[test]
fn a_comment_on_a_range_moves_while_draft_or_open() {
    let on_range = |status| Comment {
        anchor: AnchorView {
            path: Some("a.md".to_owned()),
            range: Some("2".to_owned()),
            ..comment(status, Role::Reviewer, &[], false).anchor
        },
        ..comment(status, Role::Reviewer, &[Role::Assistant], false)
    };
    let endorsed = Comment {
        proposal: Some(Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: Some("2026-11-17T10:00:00Z".parse().unwrap()),
            referred_at: None,
            dismissed_at: None,
            shared: false,
        }),
        ..on_range(Status::Draft)
    };

    assert_eq!(actions(&on_range(Status::Draft)), [
        Action::Edit,
        Action::Withdraw,
        Action::Move
    ]);
    assert_eq!(actions(&on_range(Status::Open)), [
        Action::Reply,
        Action::Resolve,
        Action::Move
    ]);
    assert_eq!(actions(&on_range(Status::Resolved)), [Action::Reopen]);
    assert_eq!(actions(&endorsed), [Action::Move]);
    assert_eq!(actions(&on_range(Status::Proposed)), [
        Action::Endorse,
        Action::Refer,
        Action::Dismiss
    ]);
    let suggestion = Comment {
        suggestion: Some("Shorter.".to_owned()),
        ..on_range(Status::Open)
    };
    assert_eq!(
        actions(&suggestion),
        [Action::Reply, Action::Resolve],
        "a suggestion stays on its text"
    );
}

/// Moving a proposed reply moves the thread it replies in: its card offers Move
/// while the thread can move, and its move is the thread's.
#[test]
fn a_proposed_reply_moves_with_its_thread() {
    let on_range = |number: u32, suggestion: Option<&str>| Comment {
        id: format!("R-1h4k2m9#{number}"),
        anchor: AnchorView {
            path: Some("a.md".to_owned()),
            range: Some("2".to_owned()),
            ..comment(Status::Open, Role::Reviewer, &[], false).anchor
        },
        suggestion: suggestion.map(ToOwned::to_owned),
        ..comment(Status::Open, Role::Reviewer, &[Role::Assistant], false)
    };
    let reply_in = |number: u32, thread: u32| Comment {
        status: Status::Draft,
        reply_to: Some(thread),
        proposal: Some(Proposal {
            delegation: 1,
            profile: "rfd".to_owned(),
            endorsed_at: Some("2026-11-17T10:00:00Z".parse().unwrap()),
            referred_at: None,
            dismissed_at: None,
            shared: false,
        }),
        ..on_range(number, None)
    };
    let comments = [
        on_range(1, None),
        on_range(2, Some("Shorter.")),
        reply_in(3, 1),
        reply_in(4, 2),
    ];

    assert_eq!(move_target(&comments[2]), Some(1), "the thread moves");
    assert_eq!(move_target(&comments[0]), Some(1));
    assert_eq!(
        unmovable_replies(&comments),
        [4],
        "a reply in a suggestion's thread offers no Move"
    );
}

#[test]
fn a_comment_is_numbered_by_its_id() {
    let draft = comment(Status::Draft, Role::Reviewer, &[], false);

    assert_eq!(number(&draft), Some(3));
    assert_eq!(
        number(&Comment {
            id: "R-1h4k2m9".to_owned(),
            ..draft
        }),
        None
    );
}

/// The next pass sends drafts, draft replies, and comments the assistant hasn't
/// answered since the reviewer last wrote.
#[test]
fn the_next_pass_sends_what_awaits_the_assistant() {
    let comments = [
        comment(Status::Draft, Role::Reviewer, &[], false),
        comment(Status::Open, Role::Reviewer, &[], false),
        comment(Status::Open, Role::Reviewer, &[Role::Assistant], true),
        comment(Status::Open, Role::Reviewer, &[Role::Assistant], false),
        comment(Status::Open, Role::Assistant, &[], false),
        comment(Status::Resolved, Role::Reviewer, &[], true),
    ];

    let sent: Vec<bool> = comments.iter().map(awaits_assistant).collect();

    assert_eq!(sent, [true, true, true, false, false, false]);
    assert_eq!(pending(&comments), 3);
}
