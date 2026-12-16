use crossterm::event::KeyEvent;

use super::*;

/// A key press as reedline hands it to an edit mode.
fn key(modifiers: KeyModifiers, code: KeyCode) -> ReedlineRawEvent {
    ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).unwrap()
}

fn esc() -> ReedlineRawEvent {
    key(KeyModifiers::NONE, KeyCode::Esc)
}

fn typed(c: char) -> ReedlineRawEvent {
    key(KeyModifiers::NONE, KeyCode::Char(c))
}

/// The reply's vi mode, which starts in insert mode.
fn vi_reply() -> ViReply {
    ViReply::new(Vi::new(
        default_vi_insert_keybindings(),
        default_vi_normal_keybindings(),
    ))
}

#[test]
fn emacs_keymap_binds_editor_escape() {
    let mut keybindings = default_emacs_keybindings();
    add_custom_bindings(&mut keybindings, true);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
        Some(ReedlineEvent::ExecuteHostCommand(
            OPEN_EDITOR_SENTINEL.to_owned()
        ))
    );
}

#[test]
fn emacs_keymap_binds_newline_keys() {
    let mut keybindings = default_emacs_keybindings();
    add_custom_bindings(&mut keybindings, true);

    let newline = Some(ReedlineEvent::Edit(vec![EditCommand::InsertNewline]));
    assert_eq!(
        keybindings.find_binding(KeyModifiers::SHIFT, KeyCode::Enter),
        newline
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Enter),
        newline
    );
}

#[test]
fn emacs_keymap_binds_esc_to_back() {
    let mut keybindings = default_emacs_keybindings();
    add_back_binding(&mut keybindings);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::NONE, KeyCode::Esc),
        Some(ReedlineEvent::ExecuteHostCommand(BACK_SENTINEL.to_owned()))
    );
}

#[test]
fn vi_esc_in_insert_mode_switches_to_normal_mode() {
    let mut vi = vi_reply();

    let parsed = vi.parse_event(esc());

    assert_ne!(parsed, back_event());
    assert_eq!(vi.edit_mode(), PromptEditMode::Vi(PromptViMode::Normal));
}

#[test]
fn vi_esc_in_normal_mode_backs_out() {
    let mut vi = vi_reply();
    vi.parse_event(esc());

    assert_eq!(vi.parse_event(esc()), back_event());
}

#[test]
fn vi_esc_drops_a_half_typed_command_before_it_backs_out() {
    let mut vi = vi_reply();
    vi.parse_event(esc());

    // `d` waits for a motion, so the first `Esc` belongs to it.
    assert_eq!(vi.parse_event(typed('d')), ReedlineEvent::None);
    assert_ne!(vi.parse_event(esc()), back_event());
    assert_eq!(vi.edit_mode(), PromptEditMode::Vi(PromptViMode::Normal));

    assert_eq!(vi.parse_event(esc()), back_event());
}

#[test]
fn vi_esc_backs_out_after_a_completed_command() {
    let mut vi = vi_reply();
    vi.parse_event(esc());

    // `dw` is a whole command, so nothing is left for `Esc` to drop.
    vi.parse_event(typed('d'));
    assert_ne!(vi.parse_event(typed('w')), ReedlineEvent::None);

    assert_eq!(vi.parse_event(esc()), back_event());
}

#[test]
fn vi_esc_in_visual_mode_returns_to_normal_mode() {
    let mut vi = vi_reply();
    vi.parse_event(esc());
    vi.parse_event(typed('v'));
    assert_eq!(vi.edit_mode(), PromptEditMode::Vi(PromptViMode::Visual));

    assert_ne!(vi.parse_event(esc()), back_event());
    assert_eq!(vi.edit_mode(), PromptEditMode::Vi(PromptViMode::Normal));

    assert_eq!(vi.parse_event(esc()), back_event());
}

#[test]
fn vi_esc_backs_out_after_returning_from_insert_mode() {
    let mut vi = vi_reply();
    vi.parse_event(esc());

    // `i` re-enters insert mode, where typed characters are text and leave
    // nothing pending.
    vi.parse_event(typed('i'));
    vi.parse_event(typed('d'));
    assert_ne!(vi.parse_event(esc()), back_event());

    assert_eq!(vi.parse_event(esc()), back_event());
}

#[test]
fn vi_mode_registers_bindings_into_insert_keymap() {
    // The editor escape is registered into the insert keymap (where typing
    // happens).
    let mut insert = default_vi_insert_keybindings();
    add_custom_bindings(&mut insert, true);

    assert_eq!(
        insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
        Some(ReedlineEvent::ExecuteHostCommand(
            OPEN_EDITOR_SENTINEL.to_owned()
        ))
    );
}

#[test]
fn vi_mode_registers_bindings_into_normal_keymap() {
    // The escape must also work after `Esc` into normal mode, so the custom
    // bindings are registered into the normal keymap too.
    let mut normal = default_vi_normal_keybindings();
    add_custom_bindings(&mut normal, true);

    assert_eq!(
        normal.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
        Some(ReedlineEvent::ExecuteHostCommand(
            OPEN_EDITOR_SENTINEL.to_owned()
        ))
    );
}

#[test]
fn editor_escape_disabled_leaves_ctrl_x_unbound_but_keeps_newlines() {
    // `compose_in_editor = "never"`: the `Ctrl+X` escape must not be wired, but
    // the multi-line newline bindings still apply.
    let mut keybindings = default_emacs_keybindings();
    add_custom_bindings(&mut keybindings, false);

    assert_eq!(
        keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
        None
    );
    assert_eq!(
        keybindings.find_binding(KeyModifiers::ALT, KeyCode::Enter),
        Some(ReedlineEvent::Edit(vec![EditCommand::InsertNewline]))
    );
}

#[test]
fn submit_signal_maps_to_submit() {
    assert_eq!(
        outcome_from_signal(Signal::Success("hello".into()), ""),
        ReplyOutcome::Submit("hello".into())
    );
}

#[test]
fn empty_submit_still_maps_to_submit() {
    // Empty-vs-non-empty is the caller's policy; the widget always submits.
    assert_eq!(
        outcome_from_signal(Signal::Success(String::new()), ""),
        ReplyOutcome::Submit(String::new())
    );
}

#[test]
fn ctrl_c_maps_to_cancelled() {
    assert_eq!(
        outcome_from_signal(Signal::CtrlC, "draft"),
        ReplyOutcome::Cancelled
    );
}

#[test]
fn a_break_maps_to_cancelled() {
    assert_eq!(
        outcome_from_signal(Signal::ExternalBreak("draft".into()), "draft"),
        ReplyOutcome::Cancelled
    );
}

#[test]
fn back_sentinel_maps_to_back_with_buffer() {
    let outcome = outcome_from_signal(Signal::HostCommand(BACK_SENTINEL.to_owned()), "half a");

    assert_eq!(outcome, ReplyOutcome::Back {
        current_text: "half a".into(),
    });
}

#[test]
fn only_a_back_or_a_break_leaves_the_cursor_in_the_buffer() {
    assert!(leaves_cursor_in_buffer(&Signal::HostCommand(
        BACK_SENTINEL.to_owned()
    )));
    assert!(leaves_cursor_in_buffer(&Signal::ExternalBreak(
        String::new()
    )));
    assert!(!leaves_cursor_in_buffer(&Signal::HostCommand(
        OPEN_EDITOR_SENTINEL.to_owned()
    )));
    assert!(!leaves_cursor_in_buffer(&Signal::CtrlC));
    assert!(!leaves_cursor_in_buffer(&Signal::Success(String::new())));
}

#[test]
fn editor_sentinel_maps_to_open_editor_with_buffer() {
    let outcome = outcome_from_signal(
        Signal::HostCommand(OPEN_EDITOR_SENTINEL.to_owned()),
        "partial reply",
    );

    assert_eq!(outcome, ReplyOutcome::OpenEditor {
        current_text: "partial reply".into(),
    });
}

#[test]
fn the_buffer_shows_control_characters_as_question_marks() {
    // A tool result seeded into the buffer can carry escape sequences, and
    // reedline writes what the highlighter returns to the terminal as it is.
    // Line breaks and tabs are part of the text being edited.
    let shown = PlainBuffer.highlight("a\x1b[2Jb\tc\nd\r", 0);

    assert_eq!(shown.buffer, [
        (text_style(), "a".to_owned()),
        (marker_style(), "?".to_owned()),
        (text_style(), "[2Jb\tc\nd".to_owned()),
        (marker_style(), "?".to_owned()),
    ]);
}

#[test]
fn a_stand_in_takes_the_bytes_of_the_character_it_replaces() {
    // reedline cuts what it paints at the cursor's byte offset into the buffer,
    // so the two have to line up at every place the cursor can be. U+009B is
    // two bytes long.
    let line = "\u{e9}\u{9b}x\x7f\u{65e5}";
    let shown = PlainBuffer.highlight(line, 0);
    let expected = "\u{e9}??x?\u{65e5}";
    assert_eq!(shown.raw_string(), expected);

    let prompt = ReplyPrompt {
        message: String::new(),
        help: String::new(),
    };
    let cursors = line.char_indices().map(|(at, _)| at).chain([line.len()]);
    for at in cursors {
        let painted = shown.render_around_insertion_point(at, &prompt, false, None);

        assert_eq!(
            painted,
            (expected[..at].to_owned(), expected[at..].to_owned()),
            "cursor at byte {at}"
        );
    }
}

#[test]
fn builders_set_fields() {
    let reply = InlineReply::new("Reply:")
        .with_initial_text("seed")
        .with_help_message("Alt+Enter for newline")
        .with_edit_mode(ReplyEditMode::Vi)
        .with_editor_escape(false);

    assert_eq!(reply.message, "Reply:");
    assert_eq!(reply.initial_text, "seed");
    assert_eq!(reply.help_message.as_deref(), Some("Alt+Enter for newline"));
    assert_eq!(reply.edit_mode, ReplyEditMode::Vi);
    assert!(!reply.editor_escape);
}
