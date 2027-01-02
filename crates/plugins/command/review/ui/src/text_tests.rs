use std::collections::BTreeMap;

use jp_review_api::{AnchorView, AutomationEnded, AutomationRun, Outcome, Reason};
use pretty_assertions::assert_eq;

use super::*;

fn recorded(number: u32, label: Option<&str>) -> Version {
    Version {
        number,
        label: label.map(ToOwned::to_owned),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        base: None,
        files: BTreeMap::new(),
    }
}

#[test]
fn each_diff_line_says_what_it_is() {
    let diff = "@@ -1,2 +1,2 @@\n a\n-b\n+B\n\\ No newline at end of file\n";

    assert_eq!(diff_lines(diff), [
        (Line::Hunk, "@@ -1,2 +1,2 @@"),
        (Line::Context, " a"),
        (Line::Removed, "-b"),
        (Line::Added, "+B"),
        (Line::Note, "\\ No newline at end of file"),
    ]);
}

#[test]
fn a_suggestion_removes_its_range_and_adds_its_replacement() {
    assert_eq!(suggestion("is **Abandoned", "is abandoned\nfor now"), [
        (Line::Removed, "-is **Abandoned".to_owned()),
        (Line::Added, "+is abandoned".to_owned()),
        (Line::Added, "+for now".to_owned()),
    ]);
    assert_eq!(suggestion("gone", ""), [(
        Line::Removed,
        "-gone".to_owned()
    )]);
}

#[test]
fn a_suggestion_says_when_it_changes_line_endings() {
    let unchanged = [
        (Line::Removed, "-return Ok(())".to_owned()),
        (Line::Added, "+return Ok(())".to_owned()),
    ];
    let noted = |note: &str| {
        let mut lines = unchanged.to_vec();
        lines.push((Line::Note, note.to_owned()));
        lines
    };

    assert_eq!(suggestion("return Ok(())", "return Ok(())"), unchanged);
    assert_eq!(
        suggestion("return Ok(())", "return Ok(())\n"),
        noted("\\ Adds a trailing line ending")
    );
    assert_eq!(suggestion("a\nb", "a\r\nb\r\n"), [
        (Line::Removed, "-a".to_owned()),
        (Line::Removed, "-b".to_owned()),
        (Line::Added, "+a".to_owned()),
        (Line::Added, "+b".to_owned()),
        (Line::Note, "\\ Adds a trailing line ending".to_owned()),
        (
            Line::Note,
            "\\ Changes line endings from LF to CRLF".to_owned()
        ),
    ]);
}

#[test]
fn comment_counts_name_each_status_there_is() {
    assert_eq!(
        counts(&Counts {
            proposed: 0,
            draft: 1,
            open: 0,
            resolved: 2,
            dismissed: 0,
        }),
        "1 draft, 2 resolved"
    );
    assert_eq!(
        counts(&Counts {
            proposed: 3,
            ..Counts::default()
        }),
        "3 proposed"
    );
    assert_eq!(counts(&Counts::default()), "no comments");
}

#[test]
fn the_change_to_an_outdated_comments_text_says_when_and_how() {
    let rewritten = Replaced {
        version: 3,
        pass: Some(2),
        range: Some("5-6".to_owned()),
        bytes: [28, 57],
        text: Some("New.".to_owned()),
        was: Some("Old.".to_owned()),
    };
    let removed = Replaced {
        range: None,
        text: None,
        bytes: [21, 21],
        ..rewritten.clone()
    };
    let edited = Replaced {
        pass: None,
        ..rewritten.clone()
    };

    assert_eq!(changed(&rewritten), "Changed in pass 2");
    assert_eq!(changed(&removed), "Removed in pass 2");
    assert_eq!(changed(&edited), "Changed in version 3");
}

#[test]
fn a_change_in_another_file_says_where() {
    assert_eq!(
        change_at("docs/b.md", Some("3:21-3:29")),
        "Changed in docs/b.md, line 3"
    );
    assert_eq!(
        change_at("docs/b.md", Some("3")),
        "Changed in docs/b.md, line 3"
    );
    assert_eq!(
        change_at("docs/b.md", Some("3-5")),
        "Changed in docs/b.md, lines 3-5"
    );
    assert_eq!(
        change_at("docs/b.md", Some("3:2-5:4")),
        "Changed in docs/b.md, lines 3-5"
    );
    assert_eq!(change_at("docs/b.md", None), "Changed in docs/b.md");
}

#[test]
fn a_passage_a_reply_refers_to_says_where() {
    assert_eq!(
        refers_to("docs/b.md", Some("3:2-5:4")),
        "Refers to docs/b.md, lines 3-5"
    );
    assert_eq!(refers_to("docs/b.md", None), "Refers to docs/b.md");
}

#[test]
fn the_conversation_a_review_is_bound_to_is_named() {
    assert_eq!(
        conversation("jp-c17629384710"),
        "Passes run in jp-c17629384710"
    );
}

/// A folded card shows the opening of its body, its whitespace collapsed, and
/// how many replies it holds.
#[test]
fn a_folded_card_shows_its_opening() {
    assert_eq!(opening("Short.", 10), "Short.");
    assert_eq!(
        opening("One two\n\nthree", 13),
        "One two three",
        "whitespace counts once"
    );
    assert_eq!(opening("One two\n\nthree four five", 10), "One two th…");
    assert_eq!(
        opening("One two   three", 8),
        "One two…",
        "no space before the ellipsis"
    );
    assert_eq!(replies(1), "1 reply");
    assert_eq!(replies(3), "3 replies");
    assert_eq!(waiting(1), "1 proposal waiting");
    assert_eq!(waiting(3), "3 proposals waiting");
}

#[test]
fn a_delegated_review_says_it_runs_and_what_it_proposed() {
    let delegating = Running {
        kind: RunKind::Delegation,
        number: 1,
        conversation: None,
        stoppable: true,
    };
    let at = "2026-12-08T10:00:00Z".parse().unwrap();
    let waiting = Proposal {
        delegation: 1,
        profile: "rfd".to_owned(),
        endorsed_at: None,
        referred_at: None,
        dismissed_at: None,
        shared: false,
        edit: false,
        automation: None,
    };
    let endorsed = Proposal {
        endorsed_at: Some(at),
        ..waiting.clone()
    };
    let referred = Proposal {
        referred_at: Some(at),
        ..waiting.clone()
    };
    let dismissed = Proposal {
        dismissed_at: Some(at),
        ..waiting.clone()
    };
    let shared = Proposal {
        shared: true,
        ..dismissed.clone()
    };
    let edited = Proposal {
        edit: true,
        ..referred.clone()
    };
    let unread = Proposal {
        automation: Some(2),
        ..edited.clone()
    };

    assert_eq!(running(&delegating), "Delegated review 1 running");
    assert_eq!(
        proposals_waiting(3),
        ("3 proposals to answer".to_owned(), "3 to answer".to_owned())
    );
    assert_eq!(proposals_waiting(1).0, "1 proposal to answer");
    assert_eq!(
        proposed(&waiting, None),
        "From delegated review 1, waiting for your answer"
    );
    assert_eq!(
        proposed(&waiting, Some(4)),
        "Reply in #4 from delegated review 1, waiting for your answer"
    );
    assert_eq!(
        proposed(&endorsed, None),
        "From delegated review 1, endorsed by you"
    );
    assert_eq!(
        proposed(&referred, None),
        "From delegated review 1, referred by you to the assistant"
    );
    assert_eq!(
        proposed(&edited, None),
        "From delegated review 1, referred by you to the assistant, with edits allowed"
    );
    assert_eq!(
        proposed(&unread, None),
        "From delegated review 1, referred by automated review 2 to the assistant, unanswered by \
         you"
    );
    assert_eq!(
        proposed(&dismissed, None),
        "From delegated review 1, dismissed by you"
    );
    assert_eq!(
        proposed(&shared, None),
        "From delegated review 1, dismissed by you and shown to the assistant"
    );
}

#[test]
fn a_pass_says_where_it_runs_and_how_it_ended() {
    let running_here = Running {
        kind: RunKind::Pass,
        number: 2,
        conversation: None,
        stoppable: true,
    };
    let elsewhere = Running {
        stoppable: false,
        ..running_here.clone()
    };
    let ended = Pass {
        number: 1,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:00:00Z".parse().unwrap(),
        version: 1,
        comments: vec![],
        message: None,
        conversation: None,
        ended: Some(Ended {
            outcome: Outcome::Stopped,
            at: "2026-11-17T10:04:00Z".parse().unwrap(),
            version: Some(2),
            error: None,
            answer: None,
        }),
    };

    assert_eq!(running(&running_here), "Pass 2 running");
    assert_eq!(running(&elsewhere), "Pass 2 running in another process");
    assert_eq!(pass(&ended), "Pass 1 stopped");
}

#[test]
fn a_version_is_listed_with_what_sets_it_apart() {
    assert_eq!(version(&recorded(2, None), false), "Version 2");
    assert_eq!(
        version(&recorded(1, Some("base")), false),
        "Version 1 (base)"
    );
    assert_eq!(version(&recorded(3, None), true), "Version 3 (latest)");
    assert_eq!(
        version(&recorded(1, Some("base")), true),
        "Version 1 (base, latest)"
    );
}

#[test]
fn the_header_names_what_the_page_shows_in_full_and_in_short() {
    assert_eq!(
        showing(Showing::Latest, 3),
        ("Version 3".to_owned(), "v3".to_owned())
    );
    assert_eq!(
        showing(Showing::Version(2), 3),
        ("Version 2".to_owned(), "v2".to_owned())
    );
    assert_eq!(
        showing(Showing::Pass(2), 3),
        ("Pass 2 changes".to_owned(), "Pass 2".to_owned())
    );
    assert_eq!(
        showing(Showing::Compare, 3),
        ("Compare versions".to_owned(), "Compare".to_owned())
    );
    assert_eq!(
        showing(
            Showing::Automation {
                number: 2,
                from: 1,
                to: 3
            },
            3
        ),
        ("Automated review 2 changes".to_owned(), "Auto 2".to_owned())
    );
}

fn automated(runs: Vec<AutomationRun>, ended: Option<Reason>) -> Automation {
    let at = "2026-12-08T10:00:00Z".parse().unwrap();

    Automation {
        number: 1,
        author: "Jane".to_owned(),
        created_at: at,
        profile: "rfd".to_owned(),
        max_rounds: 5,
        escalate: true,
        version: 1,
        runs,
        next: None,
        ending: None,
        ended: ended.map(|reason| AutomationEnded {
            reason,
            at,
            version: Some(2),
            comments: vec![4],
            error: None,
        }),
    }
}

#[test]
fn an_automated_review_says_where_it_stands_and_how_it_ended() {
    let run = |round, kind, number| AutomationRun {
        round,
        kind,
        number,
    };
    let runs = vec![
        run(1, RunKind::Delegation, 1),
        run(1, RunKind::Pass, 1),
        run(2, RunKind::Delegation, 2),
    ];

    assert_eq!(
        automation(&automated(vec![], None)),
        "Automated review 1 is starting."
    );
    assert_eq!(
        automation(&automated(runs.clone(), None)),
        "Automated review 1 is in round 2 of at most 5."
    );
    assert_eq!(
        automation(&Automation {
            ending: Some(Reason::TakenOver),
            ..automated(runs.clone(), None)
        }),
        "Automated review 1 will end when the current run finishes: you changed the review."
    );
    assert_eq!(
        automation(&automated(runs.clone(), Some(Reason::NothingProposed))),
        "Automated review 1 ended after 2 rounds: delegated review 2 proposed nothing."
    );
    assert_eq!(
        automation(&automated(runs, Some(Reason::Escalated))),
        "Automated review 1 ended after 2 rounds: the assistant escalated #4 to the reviewer."
    );
}

#[test]
fn an_automated_review_takes_the_proposals_that_wait() {
    assert_eq!(
        automation_includes_proposals(1),
        "The waiting proposal will also be referred."
    );
    assert_eq!(
        automation_includes_proposals(3),
        "All 3 waiting proposals will also be referred."
    );
}

#[test]
fn the_countdown_names_the_run_it_waits_for() {
    let pass = UpcomingRun {
        round: 1,
        kind: RunKind::Pass,
        number: 3,
        in_secs: 5,
    };
    let delegation = UpcomingRun {
        round: 2,
        kind: RunKind::Delegation,
        number: 2,
        in_secs: 0,
    };

    assert_eq!(
        upcoming(&pass),
        ("Pass 3 starts in 5s".to_owned(), "Pass 3 in 5s".to_owned())
    );
    assert_eq!(
        upcoming(&delegation),
        (
            "Delegated review 2 starts in 0s".to_owned(),
            "Review 2 in 0s".to_owned()
        )
    );
}

#[test]
fn the_send_button_says_what_it_sends() {
    assert_eq!(send(0), ("Send".to_owned(), "Send".to_owned()));
    assert_eq!(send(1), ("Send 1 comment".to_owned(), "Send 1".to_owned()));
    assert_eq!(send(2), ("Send 2 comments".to_owned(), "Send 2".to_owned()));
}

#[test]
fn a_file_is_listed_with_its_unresolved_comments() {
    assert_eq!(file("docs/a.md", 0), "docs/a.md");
    assert_eq!(file("docs/a.md", 2), "docs/a.md (2 unresolved)");
}

#[test]
fn the_resolved_switch_says_what_it_does_next() {
    assert_eq!(resolved(2, false), "Show 2 resolved");
    assert_eq!(resolved(2, true), "Hide resolved");
}

#[test]
fn a_move_says_where_the_comment_was() {
    let found = Move {
        path: "docs/a.md".to_owned(),
        range: "12:3-12:9".to_owned(),
        version: 4,
        role: Role::Reviewer,
        author: "Jane".to_owned(),
        created_at: "2026-11-17T10:04:00Z".parse().unwrap(),
        after: 1,
    };

    assert_eq!(
        moved(&found),
        "Moved here from docs/a.md:12:3-12:9 in version 4, 2026-11-17 10:04 UTC."
    );
    assert_eq!(
        moved(&Move {
            role: Role::Assistant,
            ..found
        }),
        "Moved here by the assistant from docs/a.md:12:3-12:9 in version 4, 2026-11-17 10:04 UTC."
    );
}

#[test]
fn a_suggestion_says_how_the_reviewer_answered_it() {
    let at = "2026-12-28T10:05:00Z".parse().unwrap();
    let pending = Suggestion {
        anchor: AnchorView {
            version: 2,
            path: Some("docs/a.md".to_owned()),
            range: Some("3:21-3:36".to_owned()),
            projected: None,
            outdated: false,
            resolved: None,
            replaced: None,
        },
        excerpt: Some("every interface".to_owned()),
        replacement: "loopback".to_owned(),
        applied_at: None,
        rejected_at: None,
        pending: true,
    };
    let replaced = Suggestion {
        pending: false,
        ..pending.clone()
    };
    let applied = Suggestion {
        applied_at: Some(at),
        ..replaced.clone()
    };
    let rejected = Suggestion {
        rejected_at: Some(at),
        ..replaced.clone()
    };

    assert_eq!(
        suggested(&pending),
        "Waiting for you to apply or reject it."
    );
    assert_eq!(suggested(&applied), "Applied 2026-12-28 10:05 UTC.");
    assert_eq!(suggested(&rejected), "Rejected 2026-12-28 10:05 UTC.");
    assert_eq!(suggested(&replaced), "No longer waiting for an answer.");
    assert_eq!(
        suggested_for("docs/a.md", Some("3:21-3:36")),
        "Suggested for docs/a.md, line 3"
    );
}

#[test]
fn a_time_is_shown_to_the_minute() {
    assert_eq!(
        time("2026-11-17T10:04:59Z".parse().unwrap()),
        "2026-11-17 10:04 UTC"
    );
}

#[test]
fn the_read_marker_names_its_line() {
    assert_eq!(read_until("42", false), "Read until line 42");
    assert_eq!(
        read_until("42", true),
        "Read until line 42, within the block above"
    );
}

#[test]
fn hidden_lines_are_counted_in_words() {
    assert_eq!(hidden(1), "1 changed line not shown");
    assert_eq!(hidden(2), "2 changed lines not shown");
}
