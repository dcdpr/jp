use super::*;

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

#[test]
fn a_row_without_a_delay_is_shown_at_once() {
    let now = Instant::now();
    let mut reveal = Reveal::default();

    reveal.push(now, Duration::ZERO);

    assert_eq!(reveal.pending(), 0);
}

#[test]
fn a_row_is_revealed_over_its_duration() {
    let now = Instant::now();
    let mut reveal = Reveal::default();
    reveal.push(now, ms(100));

    assert_eq!(reveal.advance(now + ms(40), 3, |_| ms(100)), Some(ms(40)));
    assert_eq!(reveal.advance(now + ms(100), 3, |_| ms(100)), None);
    assert_eq!(reveal.pending(), 0);
}

#[test]
fn a_row_starts_once_the_row_ahead_of_it_is_revealed() {
    let now = Instant::now();
    let mut reveal = Reveal::default();
    reveal.push(now, ms(100));
    reveal.push(now, ms(50));

    // 1-based offset from the end: 2 is the first row, 1 is the second.
    let durations = |back| if back == 2 { ms(100) } else { ms(50) };

    assert_eq!(reveal.advance(now + ms(130), 3, durations), Some(ms(30)));
    assert_eq!(reveal.pending(), 1);
}

#[test]
fn a_late_redraw_catches_up_rather_than_slowing_the_reveal() {
    // Advancing after both rows' durations have elapsed finishes the reveal
    // immediately because progress tracks elapsed time, not call count.
    let now = Instant::now();
    let mut reveal = Reveal::default();
    reveal.push(now, ms(100));
    reveal.push(now, ms(100));

    let durations = |_| ms(100);
    assert_eq!(reveal.advance(now + ms(150), 3, durations), Some(ms(50)));
    assert_eq!(reveal.pending(), 1);
    assert_eq!(reveal.advance(now + ms(500), 3, durations), None);
}

#[test]
fn rows_beyond_the_backlog_are_shown_whole() {
    let now = Instant::now();
    let mut reveal = Reveal::default();
    for _ in 0..5 {
        reveal.push(now, ms(100));
    }

    // Cap pending rows at 2; the oldest remaining row restarts its reveal at
    // `later`.
    let later = now + ms(10);
    assert_eq!(reveal.advance(later, 2, |_| ms(100)), Some(Duration::ZERO));
    assert_eq!(reveal.pending(), 2);
}

#[test]
fn rows_already_revealed_by_the_clock_are_not_restarted_by_the_backlog() {
    // Three 30ms rows pushed together finish revealing by 90ms. Advancing at
    // 300ms (for example, after the region's initial display delay) must
    // complete all three instead of clamping and restarting one.
    let now = Instant::now();
    let mut reveal = Reveal::default();
    for _ in 0..3 {
        reveal.push(now, ms(30));
    }

    assert_eq!(reveal.advance(now + ms(300), 2, |_| ms(30)), None);
    assert_eq!(reveal.pending(), 0);
}

#[test]
fn a_row_without_a_delay_waits_behind_one_being_revealed() {
    let now = Instant::now();
    let mut reveal = Reveal::default();
    reveal.push(now, ms(100));
    reveal.push(now, Duration::ZERO);

    assert_eq!(reveal.pending(), 2);
}

#[test]
fn evicted_rows_leave_the_pending_count() {
    let now = Instant::now();
    let mut reveal = Reveal::default();
    reveal.push(now, ms(100));
    reveal.push(now, ms(100));

    reveal.clamp(1);

    assert_eq!(reveal.pending(), 1);
}
