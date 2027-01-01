use jp_review_api::{
    AnchorRequest, AnchorView, AutomationEnded, Move, Placed, Reason, Replaced, Reply, ReplySite,
    Role,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::composer::{Kind, Target};

fn comment(path: Option<&str>, range: Option<&str>, bytes: Option<[usize; 2]>) -> Comment {
    comment_with(Status::Open, path, range, bytes)
}

fn comment_with(
    status: Status,
    path: Option<&str>,
    range: Option<&str>,
    bytes: Option<[usize; 2]>,
) -> Comment {
    let outdated = range.is_some() && bytes.is_none();
    Comment {
        id: "R-1h4k2m9#1".to_owned(),
        status,
        role: Role::Reviewer,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        anchor: AnchorView {
            version: 1,
            path: path.map(ToOwned::to_owned),
            range: range.map(ToOwned::to_owned),
            projected: (!outdated).then_some(Placed {
                version: 2,
                path: None,
                range: range.map(ToOwned::to_owned),
                bytes,
            }),
            outdated,
            resolved: None,
            replaced: None,
        },
        excerpt: None,
        body: "Body.".to_owned(),
        body_html: "<p>Body.</p>\n".to_owned(),
        suggestion: None,
        question: false,
        replies: vec![],
        moves: vec![],
        draft_reply: None,
        resolved_at: None,
        proposal: None,
        reply_to: None,
    }
}

/// A proposal is drawn in a highlight of its own, and a delegated review's
/// composer sits under the top bar's buttons, as a pass's does.
#[test]
fn a_proposal_has_its_own_highlight() {
    let comments = [comment_with(
        Status::Proposed,
        Some("a.md"),
        Some("1"),
        Some([0, 3]),
    )];
    let delegate = Kind::Delegate {
        profile: "rfd".to_owned(),
        label: "RFD review".to_owned(),
    };

    assert_eq!(highlights(&comments, "a.md", false), [
        (PROPOSED, [0, 3]),
        (UNANSWERED, [0, 3])
    ]);
    assert_eq!(site(&delegate, false, true), Site::Send);
    assert_eq!(site(&delegate, false, false), Site::Sheet);
}

/// Keeping or discarding them all acts on the proposals the page lists: those
/// on the file shown or the review, and no other file's.
#[test]
fn settling_them_all_names_the_proposals_listed() {
    let comments = [
        numbered(
            1,
            comment_with(Status::Proposed, Some("a.md"), Some("2"), Some([4, 6])),
        ),
        numbered(
            2,
            comment_with(Status::Draft, Some("a.md"), Some("1"), Some([0, 3])),
        ),
        numbered(3, comment_with(Status::Proposed, None, None, None)),
        numbered(
            4,
            comment_with(Status::Proposed, Some("b.md"), Some("1"), Some([0, 1])),
        ),
    ];

    assert_eq!(proposals(&comments, "a.md"), [3, 1]);
    assert_eq!(proposals(&comments, "b.md"), [3, 4]);
}

/// `comment`, numbered `number` in its review.
fn numbered(number: u32, comment: Comment) -> Comment {
    Comment {
        id: format!("R-1h4k2m9#{number}"),
        ..comment
    }
}

#[test]
fn the_panel_lists_general_comments_as_written_and_then_ranges_as_they_start() {
    let comments = [
        comment(Some("a.md"), Some("3"), Some([20, 30])),
        comment(None, None, None),
        comment(Some("a.md"), Some("1:3-1:5"), Some([5, 9])),
        comment(Some("a.md"), None, None),
        // On text that changed since.
        comment(Some("a.md"), Some("1"), None),
        comment(Some("b.md"), Some("1"), Some([0, 3])),
    ];

    assert_eq!(order(&comments, "a.md", false), [1, 3, 4, 2, 0]);
}

#[test]
fn two_ranges_starting_together_are_listed_as_written() {
    let comments = [
        comment(Some("a.md"), Some("1"), Some([5, 30])),
        comment(Some("a.md"), Some("1:1-1:3"), Some([5, 8])),
    ];

    assert_eq!(order(&comments, "a.md", false), [0, 1]);
}

#[test]
fn resolved_comments_are_listed_only_when_asked_for() {
    let comments = [
        comment_with(Status::Resolved, Some("a.md"), Some("1"), Some([0, 3])),
        comment_with(Status::Open, Some("a.md"), Some("2"), Some([4, 6])),
        comment_with(Status::Resolved, None, None, None),
        comment_with(Status::Resolved, Some("b.md"), None, None),
    ];

    assert_eq!(order(&comments, "a.md", false), [1]);
    assert_eq!(order(&comments, "a.md", true), [2, 0, 1]);
    assert_eq!(resolved(&comments, "a.md"), 2);
}

#[test]
fn a_passage_is_the_range_of_the_file_a_comment_stands_on() {
    let ranged = comment(Some("a.md"), Some("1:3-1:5"), Some([2, 4]));

    assert_eq!(passage(&ranged, "a.md"), Some([2, 4]));
    assert_eq!(passage(&ranged, "b.md"), None, "another file's");
    assert_eq!(passage(&comment(Some("a.md"), None, None), "a.md"), None);
    assert_eq!(
        passage(&comment(Some("a.md"), Some("1"), None), "a.md"),
        None,
        "the text changed since"
    );
    assert_eq!(passage(&comment(None, None, None), "a.md"), None);
}

#[test]
fn the_passages_of_a_file_are_those_highlighted_in_it() {
    let comments = [
        numbered(1, comment(Some("a.md"), Some("1"), Some([0, 3]))),
        numbered(2, comment(None, None, None)),
        numbered(
            3,
            comment_with(Status::Resolved, Some("a.md"), Some("3"), Some([7, 9])),
        ),
        numbered(4, comment(Some("b.md"), Some("1"), Some([0, 1]))),
    ];

    assert_eq!(passages(&comments, "a.md", false), [(1, [0, 3])]);
    assert_eq!(passages(&comments, "a.md", true), [
        (1, [0, 3]),
        (3, [7, 9])
    ]);
}

/// A comment on text that changed since, the lines that took its place being
/// `bytes`, or none for text removed.
fn replaced(status: Status, bytes: Option<[usize; 2]>) -> Comment {
    let mut comment = comment_with(status, Some("a.md"), Some("2"), None);
    comment.anchor.replaced = Some(Replaced {
        version: 2,
        pass: Some(1),
        range: bytes.map(|_| "4-5".to_owned()),
        bytes: bytes.unwrap_or([30, 30]),
        text: bytes.map(|_| "New.".to_owned()),
        was: Some("Old.".to_owned()),
    });

    comment
}

/// The lines that replaced a comment's text are where it sits: its card is
/// listed there, picking either brings out the other, and they are highlighted
/// apart from text a comment still stands on.
#[test]
fn a_comment_on_changed_text_sits_on_the_lines_that_replaced_it() {
    let comments = [
        numbered(1, comment(Some("a.md"), Some("6"), Some([40, 45]))),
        numbered(2, replaced(Status::Open, Some([20, 28]))),
        numbered(3, replaced(Status::Open, None)),
        numbered(4, replaced(Status::Resolved, Some([0, 5]))),
    ];

    assert_eq!(passage(&comments[1], "a.md"), Some([20, 28]));
    assert_eq!(passage(&comments[2], "a.md"), None, "removed");
    assert_eq!(order(&comments, "a.md", false), [2, 1, 0]);
    assert_eq!(passages(&comments, "a.md", false), [
        (1, [40, 45]),
        (2, [20, 28])
    ]);
    assert_eq!(highlights(&comments, "a.md", false), [
        (OPEN, [40, 45]),
        (REPLACED, [20, 28])
    ]);
    assert_eq!(
        highlights(&comments, "a.md", true).last(),
        Some(&(REPLACED, [0, 5]))
    );
}

/// The card compares the lines the change replaced with the lines that replaced
/// them, whatever the reply to the comment points at, which can cover less of
/// the change, or more.
#[test]
fn the_change_to_a_comments_text_is_both_sides_of_one_change() {
    let rewritten = pointing(replaced(Status::Open, Some([20, 28])), Some([22, 24]));
    let removed = replaced(Status::Open, None);
    let current = comment(Some("a.md"), Some("6"), Some([40, 45]));

    assert_eq!(change(&rewritten), Some(("Old.", "New.")));
    assert_eq!(change(&removed), Some(("Old.", "")));
    assert_eq!(change(&current), None);
}

/// A proposal on text that changed since is tinted as changed text is, and
/// still underlined as waiting for the reviewer's answer.
#[test]
fn a_proposal_on_changed_text_shows_both() {
    let proposal = replaced(Status::Proposed, Some([20, 28]));

    assert_eq!(highlights(&[proposal], "a.md", false), [
        (REPLACED, [20, 28]),
        (UNANSWERED, [20, 28])
    ]);
}

/// Moving a comment onto the lines that replaced its text anchors it to those
/// whole lines, in the version the comments are placed in.
#[test]
fn a_comment_on_changed_text_moves_onto_the_lines_that_replaced_it() {
    let rewritten = replaced(Status::Open, Some([20, 28]));
    let removed = replaced(Status::Open, None);
    let current = comment(Some("a.md"), Some("6"), Some([40, 45]));

    assert_eq!(
        onto_change(&rewritten, 3),
        Some(AnchorRequest {
            version: Some(3),
            path: Some("a.md".to_owned()),
            range: Some("4-5".to_owned()),
            bytes: None,
        })
    );
    assert_eq!(onto_change(&removed, 3), None);
    assert_eq!(onto_change(&current, 3), None);
}

/// `comment`, answered by a reply that points at `bytes` of `a.md`, or at text
/// that changed since when `None`.
fn pointing(mut comment: Comment, bytes: Option<[usize; 2]>) -> Comment {
    comment.replies.push(Reply {
        role: Role::Assistant,
        author: "jp".to_owned(),
        created_at: "2026-11-17T10:04:00Z".parse().unwrap(),
        body: "Done.".to_owned(),
        body_html: String::new(),
        verdict: None,
        pass: Some(1),
        change: Some(ReplySite {
            anchor: AnchorView {
                version: 2,
                path: Some("a.md".to_owned()),
                range: Some("4:3-4:7".to_owned()),
                projected: bytes.map(|bytes| Placed {
                    version: 2,
                    path: None,
                    range: Some("4:3-4:7".to_owned()),
                    bytes: Some(bytes),
                }),
                outdated: bytes.is_none(),
                resolved: None,
                replaced: None,
            },
            excerpt: Some("word".to_owned()),
        }),
        suggestion: None,
        reference: None,
        proposal: None,
    });

    comment
}

/// The three words a reply points at stand for the comment, not the whole table
/// the diff rewrote, until those words change too.
#[test]
fn a_comment_on_changed_text_sits_where_its_reply_points() {
    let precise = pointing(replaced(Status::Open, Some([20, 80])), Some([22, 26]));
    let stale = pointing(replaced(Status::Open, Some([20, 80])), None);

    assert_eq!(passage(&precise, "a.md"), Some([22, 26]));
    assert_eq!(reply_change(&precise, "a.md"), Some(([22, 26], "word")));
    assert_eq!(reply_change(&precise, "b.md"), None, "another file's");
    assert_eq!(highlights(&[precise], "a.md", false), [(REPLACED, [
        22, 26
    ])]);
    assert_eq!(passage(&stale, "a.md"), Some([20, 80]));
}

/// The assistant answered with a change in one paragraph, the reviewer then
/// moved the comment to another, which a later pass rewrote: the comment sits
/// on what replaced the paragraph it is on now, not on the change made before
/// the move.
#[test]
fn a_change_made_before_the_comment_moved_is_not_its_passage() {
    let answered = pointing(replaced(Status::Open, Some([40, 60])), Some([22, 26]));
    let moved = Comment {
        moves: vec![Move {
            path: "a.md".to_owned(),
            range: "2".to_owned(),
            version: 1,
            role: Role::Reviewer,
            author: "Jane".to_owned(),
            created_at: "2026-11-17T10:05:00Z".parse().unwrap(),
            after: 1,
        }],
        ..answered.clone()
    };

    assert_eq!(passage(&answered, "a.md"), Some([22, 26]));
    assert_eq!(reply_change(&moved, "a.md"), None);
    assert_eq!(passage(&moved, "a.md"), Some([40, 60]));
    // A change the assistant made after the move counts again.
    let changed_since = pointing(moved, Some([44, 48]));
    assert_eq!(passage(&changed_since, "a.md"), Some([44, 48]));
}

/// A file drawing text for bytes 20 to 40 and 60 to 80: a code block whose
/// fence lines, bytes 14 to 20 and 80 to 84, draw nothing.
const DRAWN: [[usize; 2]; 2] = [[20, 40], [60, 80]];

fn drawn() -> Shown<'static> {
    Shown {
        path: "a.md",
        drawn: Some(&DRAWN),
    }
}

/// The pass changed only a fence line of the commented code block, and its
/// reply points there: the comment sits on the lines the diff puts in the
/// block's place, which the page draws, rather than on the fence line.
#[test]
fn a_reply_pointing_at_text_that_draws_nothing_gives_way_to_the_diff() {
    let fence = pointing(replaced(Status::Open, Some([14, 84])), Some([14, 19]));
    let words = pointing(replaced(Status::Open, Some([14, 84])), Some([22, 26]));

    assert_eq!(passage(&fence, drawn()), Some([14, 84]));
    assert_eq!(passage(&words, drawn()), Some([22, 26]));
    // Until the file is drawn, the reply's range stands.
    assert_eq!(passage(&fence, "a.md"), Some([14, 19]));
}

/// A comment whose range covers only text that draws nothing has no passage: it
/// is listed with the comments on the whole file, and its thread and any reply
/// to it are written beside the file, where its card shows all of it.
#[test]
fn a_comment_on_text_that_draws_nothing_is_kept_beside_the_file() {
    let comments = [
        numbered(1, comment(Some("a.md"), Some("2"), Some([22, 30]))),
        numbered(2, comment(Some("a.md"), Some("1"), Some([14, 19]))),
    ];
    let reply = Kind::Reply { number: 2 };

    assert_eq!(passage(&comments[1], drawn()), None);
    assert_eq!(order(&comments, drawn(), false), [1, 0]);
    assert_eq!(highlights(&comments, drawn(), false), [(OPEN, [22, 30])]);
    assert_eq!(inline(None, Some(2), &comments, drawn(), [2, 2]), None);
    assert_eq!(
        inline(Some(&reply), Some(2), &comments, drawn(), [2, 2]),
        None
    );
    assert_eq!(
        site(&reply, false, true),
        Site::Comments,
        "the reply's composer"
    );
}

/// A click on a card picks its comment wherever on the card it lands, a link in
/// it included; a click on a control elsewhere leaves the comment picked; and a
/// click on nothing puts it away.
#[test]
fn a_click_outside_the_file_picks_by_card_and_keeps_by_control() {
    let (text, link, card, column, page) = (
        (None, false),
        (None, true),
        (Some(8), true),
        (None, false),
        (None, false),
    );

    assert_eq!(outside([text, card, column, page]), Outside::Pick(8));
    assert_eq!(outside([link, card, column, page]), Outside::Pick(8));
    assert_eq!(outside([link, column, page]), Outside::Keep);
    assert_eq!(outside([column, page]), Outside::Drop);
}

/// A change in the comment's own file is drawn in place, and one in another
/// file, where the comment's page can't draw it, is named on the card.
#[test]
fn a_change_in_another_file_is_named_on_the_card() {
    let here = pointing(comment(Some("a.md"), Some("2"), None), Some([22, 26]));
    let there = pointing(comment(Some("b.md"), Some("2"), None), Some([22, 26]));
    let review = pointing(comment(None, None, None), None);
    let change = |comment: &Comment| comment.replies[0].change.clone().unwrap();

    assert_eq!(changed_elsewhere(&here, &change(&here)), None);
    assert_eq!(changed_elsewhere(&there, &change(&there)), Some("a.md"));
    assert_eq!(changed_elsewhere(&review, &change(&review)), Some("a.md"));
}

/// The message box under Send, or a composer in the comments or a sheet, leaves
/// the file's text to select and comment on.
#[test]
fn only_a_composer_in_the_file_takes_away_the_selection_offer() {
    assert!(offers_selection(None));
    assert!(offers_selection(Some(Site::Send)));
    assert!(offers_selection(Some(Site::Comments)));
    assert!(offers_selection(Some(Site::Sheet)));
    assert!(!offers_selection(Some(Site::File)));
}

/// A comment on a word inside a commented paragraph is reached through the
/// word.
#[test]
fn a_point_in_two_passages_brings_out_the_shorter_one() {
    assert_eq!(next(&[(1, [0, 40]), (2, [10, 14])], None), Some(2));
    assert_eq!(next(&[(1, [0, 4]), (2, [0, 4])], None), Some(1));
    assert_eq!(next(&[], None), None);
    // The comment picked is on other text.
    assert_eq!(next(&[(1, [0, 40]), (2, [10, 14])], Some(7)), Some(2));
}

/// Comments 2 and 3 are on the same word, inside the paragraph comment 1 is on:
/// each click on the word brings out the next of them, and the click after the
/// last puts it away.
#[test]
fn a_point_picked_again_brings_out_each_comment_on_it_then_none() {
    let hits = [(1, [0, 40]), (2, [10, 14]), (3, [10, 14])];

    assert_eq!(next(&hits, Some(2)), Some(3));
    assert_eq!(next(&hits, Some(3)), Some(1));
    assert_eq!(next(&hits, Some(1)), None);
    assert_eq!(next(&hits, None), Some(2), "and around again");
    assert_eq!(next(&[(4, [0, 4])], Some(4)), None, "the only one closes");
}

/// Comment 1 is on bytes 10 to 20 of `a.md`, comment 2 on the whole file, and
/// comment 3 on text of it that changed since.
fn threads() -> [Comment; 3] {
    [
        numbered(1, comment(Some("a.md"), Some("2"), Some([10, 20]))),
        numbered(2, comment(Some("a.md"), None, None)),
        numbered(3, comment(Some("a.md"), Some("4"), None)),
    ]
}

fn range(path: &str, version: u32) -> Kind {
    Kind::Comment {
        on: Target::Range {
            path: path.to_owned(),
            version,
            bytes: [30, 40],
            excerpt: "selected".to_owned(),
        },
    }
}

#[test]
fn a_new_comment_on_a_range_is_written_under_the_range() {
    let draft = range("a.md", 2);

    assert_eq!(
        inline(Some(&draft), None, &threads(), "a.md", [2, 2]),
        Some(Inline::Composer([30, 40]))
    );
}

/// The range was captured in another file, or in another version than the one
/// shown, whose bytes lie elsewhere.
#[test]
fn a_new_comment_on_a_range_not_shown_is_written_beside_the_file() {
    assert_eq!(
        inline(Some(&range("b.md", 2)), None, &threads(), "a.md", [2, 2]),
        None
    );
    assert_eq!(
        inline(Some(&range("a.md", 1)), None, &threads(), "a.md", [2, 2]),
        None
    );
}

#[test]
fn an_edit_is_written_under_the_passage_of_the_comment_it_changes() {
    let edit = Kind::Edit {
        number: 1,
        excerpt: None,
    };

    assert_eq!(
        inline(Some(&edit), None, &threads(), "a.md", [2, 2]),
        Some(Inline::Composer([10, 20]))
    );
}

#[test]
fn a_reply_is_written_under_the_thread_it_joins() {
    let reply = Kind::Reply { number: 1 };

    assert_eq!(
        inline(Some(&reply), None, &threads(), "a.md", [2, 2]),
        Some(Inline::Thread {
            number: 1,
            bytes: [10, 20],
            replying: true,
        })
    );
}

#[test]
fn reply_keeps_inline_thread_when_another_comment_is_selected() {
    let comments = [
        numbered(1, comment(Some("a.md"), Some("2"), Some([10, 20]))),
        numbered(4, comment(Some("a.md"), Some("5"), Some([30, 40]))),
    ];
    let reply = Kind::Reply { number: 4 };

    assert_eq!(
        inline(Some(&reply), Some(1), &comments, "a.md", [2, 2]),
        Some(Inline::Thread {
            number: 4,
            bytes: [30, 40],
            replying: true,
        })
    );
}

/// A comment on the whole file, and one on text that changed since, have no
/// passage to sit under.
#[test]
fn what_is_about_no_passage_is_written_beside_the_file() {
    let whole = Kind::Edit {
        number: 2,
        excerpt: None,
    };
    let outdated = Kind::Reply { number: 3 };

    assert_eq!(inline(Some(&whole), None, &threads(), "a.md", [2, 2]), None);
    assert_eq!(
        inline(Some(&outdated), None, &threads(), "a.md", [2, 2]),
        None
    );
}

#[test]
fn the_comment_picked_shows_its_thread_under_its_passage() {
    let thread = Some(Inline::Thread {
        number: 1,
        bytes: [10, 20],
        replying: false,
    });

    assert_eq!(inline(None, Some(1), &threads(), "a.md", [2, 2]), thread);
    assert_eq!(
        inline(Some(&Kind::Pass), Some(1), &threads(), "a.md", [2, 2]),
        thread,
        "while a pass message is written beside the file"
    );
    assert_eq!(inline(None, Some(2), &threads(), "a.md", [2, 2]), None);
    assert_eq!(inline(None, Some(9), &threads(), "a.md", [2, 2]), None);
    assert_eq!(inline(None, None, &threads(), "a.md", [2, 2]), None);
}

/// The composer wins: one thing sits in the file at a time.
#[test]
fn what_is_being_written_takes_the_place_of_the_thread_picked() {
    assert_eq!(
        inline(Some(&range("a.md", 2)), Some(1), &threads(), "a.md", [2, 2]),
        Some(Inline::Composer([30, 40]))
    );
}

/// While another version loads, the file shown is not the one the comments'
/// passages are placed in.
#[test]
fn a_thread_waits_for_the_version_its_passage_is_placed_in() {
    assert_eq!(inline(None, Some(1), &threads(), "a.md", [1, 2]), None);
}

/// Approval `number`, made in version `version` of `path`, standing at `bytes`
/// in the version shown, or of text that changed since when `bytes` is `None`.
fn approval(number: u32, path: &str, version: u32, bytes: Option<[usize; 2]>) -> Approval {
    Approval {
        number,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        anchor: AnchorView {
            version,
            path: Some(path.to_owned()),
            range: Some("3".to_owned()),
            projected: bytes.map(|bytes| Placed {
                version: 2,
                path: None,
                range: Some("3".to_owned()),
                bytes: Some(bytes),
            }),
            outdated: bytes.is_none(),
            resolved: None,
            replaced: None,
        },
        excerpt: Some("Approved text.".to_owned()),
    }
}

#[test]
fn the_passages_approved_are_those_standing_in_the_file_shown() {
    let approvals = [
        approval(1, "a.md", 1, Some([10, 20])),
        approval(2, "b.md", 1, Some([0, 5])),
        approval(3, "a.md", 1, None),
        approval(4, "a.md", 2, Some([40, 60])),
    ];

    assert_eq!(approved(&approvals, "a.md"), [(1, [10, 20]), (4, [40, 60])]);
    assert_eq!(approved(&approvals, "c.md"), []);
}

/// Approval 3 was made in version 3, of text version 2 doesn't hold yet.
#[test]
fn an_approval_whose_text_changed_is_listed_as_changed_since() {
    let approvals = [
        approval(1, "a.md", 1, Some([10, 20])),
        approval(2, "a.md", 1, None),
        approval(3, "a.md", 3, None),
        approval(4, "b.md", 1, None),
    ];

    let changed: Vec<u32> = changed_since(&approvals, "a.md", 2)
        .into_iter()
        .map(|approval| approval.number)
        .collect();

    assert_eq!(changed, [2]);
}

fn read(path: &str, bytes: Option<[usize; 2]>) -> ReadUntil {
    ReadUntil {
        path: path.to_owned(),
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        version: 1,
        line: 40,
        projected: bytes.map(|bytes| Placed {
            version: 2,
            path: None,
            range: Some("42".to_owned()),
            bytes: Some(bytes),
        }),
    }
}

#[test]
fn the_line_read_to_is_the_one_of_the_file_shown() {
    let read = [read("a.md", Some([900, 931])), read("b.md", None)];

    assert_eq!(
        read_line(&read, "a.md"),
        Some(ReadLine {
            line: "42".to_owned(),
            bytes: [900, 931],
        })
    );
    assert_eq!(read_line(&read, "b.md"), None, "none of it is left");
    assert_eq!(read_line(&read, "c.md"), None, "not said");
}

#[test]
fn the_composer_sits_in_the_file_when_it_writes_about_a_passage_shown() {
    let reply = Kind::Reply { number: 1 };

    assert_eq!(site(&range("a.md", 2), true, true), Site::File);
    assert_eq!(site(&reply, true, true), Site::File);
}

#[test]
fn a_wide_screen_opens_the_composer_under_the_button_that_asked_for_it() {
    let on_review = Kind::Comment { on: Target::Review };
    let on_file = Kind::Comment {
        on: Target::File {
            path: "a.md".to_owned(),
            version: 2,
        },
    };
    // On a comment with no passage in the file shown.
    let edit = Kind::Edit {
        number: 2,
        excerpt: None,
    };

    assert_eq!(site(&Kind::Pass, false, true), Site::Send);
    assert_eq!(site(&on_review, false, true), Site::Comments);
    assert_eq!(site(&on_file, false, true), Site::Comments);
    assert_eq!(site(&edit, false, true), Site::Comments);
    assert_eq!(
        site(&Kind::Reply { number: 3 }, false, true),
        Site::Comments
    );
    // A range of a file or a version that isn't the one shown.
    assert_eq!(site(&range("b.md", 2), false, true), Site::Comments);
}

/// An automated review numbered `number` that started at version 2 and ended
/// with `ended` the latest; one that runs when `ended` is `None`.
fn automation(number: u32, ended: Option<u32>) -> Automation {
    let at = "2026-12-08T10:00:00Z".parse().unwrap();

    Automation {
        number,
        author: "Jane".to_owned(),
        created_at: at,
        profile: "rfd".to_owned(),
        max_rounds: 5,
        escalate: true,
        version: 2,
        runs: vec![],
        next: None,
        ended: ended.map(|version| AutomationEnded {
            reason: Reason::NothingProposed,
            at,
            version: Some(version),
            comments: vec![],
            error: None,
        }),
    }
}

/// Only an automated review that ended with the files changed has changes to
/// show: one that runs may change them yet, and one that left them as they were
/// changed nothing.
#[test]
fn the_automated_reviews_that_changed_the_files_name_their_versions() {
    let automations = [
        automation(1, Some(2)),
        automation(2, Some(5)),
        automation(3, None),
    ];

    assert_eq!(automated(&automations), [(2, [2, 5])]);
    assert_eq!(automated(&[]), []);
}

#[test]
fn a_narrow_screen_keeps_the_composer_in_a_sheet() {
    assert_eq!(site(&Kind::Pass, false, false), Site::Sheet);
    assert_eq!(site(&range("a.md", 2), false, false), Site::Sheet);
    assert_eq!(
        site(&Kind::Comment { on: Target::Review }, false, false),
        Site::Sheet
    );
}

fn heading(level: u8, anchor: &str) -> Heading {
    Heading {
        level,
        text: anchor.to_owned(),
        anchor: anchor.to_owned(),
    }
}

#[test]
fn outline_includes_h2_through_h4() {
    let headings = [
        heading(1, "title"),
        heading(2, "design"),
        heading(3, "layout"),
        heading(4, "detail"),
        heading(5, "aside"),
        heading(2, "risks"),
    ];

    let listed: Vec<&str> = outline(&headings)
        .into_iter()
        .map(|heading| heading.anchor.as_str())
        .collect();

    assert_eq!(listed, ["design", "layout", "detail", "risks"]);
}

#[test]
fn links_in_returns_unique_overlapping_links() {
    let spans = [
        (None, [0, 10]),
        (Some("a.md"), [10, 14]),
        (None, [14, 20]),
        (Some("https://example.com"), [20, 25]),
        (Some("https://example.com"), [25, 30]),
        (Some("b.md"), [30, 34]),
    ];

    assert_eq!(links_in(&spans, [12, 28]), ["a.md", "https://example.com"]);
    assert_eq!(
        links_in(&spans, [14, 20]),
        Vec::<String>::new(),
        "adjacent boundaries do not overlap"
    );
}

#[test]
fn the_heading_being_read_is_the_last_one_scrolled_past_the_line() {
    let tops = [-900.0, -40.0, 96.0, 700.0];

    assert_eq!(reading(&tops, 96.0), Some(2), "at the line");
    assert_eq!(reading(&tops, 95.0), Some(1));
    assert_eq!(reading(&[300.0, 700.0], 96.0), None, "above the first");
    assert_eq!(reading(&[], 96.0), None);
}

#[test]
#[expect(clippy::float_cmp, reason = "whole pixels subtract exactly")]
fn a_passage_that_shows_is_left_where_it_is() {
    assert_eq!(scroll_for([120.0, 160.0], [96.0, 800.0]), 0.0);
}

#[test]
#[expect(clippy::float_cmp, reason = "whole pixels subtract exactly")]
fn a_passage_out_of_sight_is_scrolled_to_the_top_of_the_band() {
    assert_eq!(scroll_for([1200.0, 1240.0], [96.0, 800.0]), 1104.0, "below");
    assert_eq!(scroll_for([-300.0, -260.0], [96.0, 800.0]), -396.0, "above");
}

/// The band ends where a sheet covers the bottom of a narrow screen.
#[test]
#[expect(clippy::float_cmp, reason = "whole pixels subtract exactly")]
fn a_passage_under_the_end_of_the_band_is_scrolled_up_into_it() {
    assert_eq!(scroll_for([400.0, 440.0], [96.0, 310.0]), 304.0);
    assert_eq!(scroll_for([280.0, 330.0], [96.0, 310.0]), 184.0, "half in");
}

#[test]
fn each_status_has_its_highlight_and_resolved_ones_show_when_asked() {
    let comments = [
        comment_with(Status::Draft, Some("a.md"), Some("1"), Some([0, 3])),
        comment_with(Status::Open, Some("a.md"), Some("2"), Some([4, 6])),
        comment_with(Status::Resolved, Some("a.md"), Some("3"), Some([7, 9])),
        comment_with(Status::Open, Some("a.md"), Some("4"), None),
        comment_with(Status::Open, Some("b.md"), Some("1"), Some([0, 1])),
    ];

    assert_eq!(highlights(&comments, "a.md", false), [
        (DRAFT, [0, 3]),
        (OPEN, [4, 6])
    ]);
    assert_eq!(highlights(&comments, "a.md", true), [
        (DRAFT, [0, 3]),
        (OPEN, [4, 6]),
        (RESOLVED, [7, 9])
    ]);
    assert_eq!(unresolved(&comments, "a.md"), 3);
}
