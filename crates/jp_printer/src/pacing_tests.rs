use super::*;

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn pacing(max_latency: Duration, max_block_duration: Duration) -> Pacing {
    let mut pacing = Pacing::default();
    pacing.set_limits(PacingLimits {
        max_latency,
        max_block_duration,
    });
    pacing
}

#[test]
fn without_limits_every_task_types_at_its_own_pace() {
    let now = Instant::now();
    let mut pacing = Pacing::default();
    pacing.enqueue(now, ms(60_000));

    let head = pacing.head(now, ms(60_000));

    assert_eq!(pacing.speed(now, &head), 1.0);
}

#[test]
fn a_line_reaching_an_idle_printer_types_at_its_own_pace() {
    // An 80-column line at the default 3ms: 240ms, over `max_latency` but
    // with nothing waiting behind it.
    let now = Instant::now();
    let pacing = pacing(ms(200), ms(1000));

    let head = pacing.head(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 1.0);
}

#[test]
fn a_task_that_starts_within_max_latency_does_not_speed_up_the_one_ahead() {
    let now = Instant::now();
    let mut pacing = pacing(ms(200), ms(1000));
    let head = pacing.head(now, ms(100));
    pacing.enqueue(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 1.0);
}

#[test]
fn a_task_queued_behind_more_than_max_latency_speeds_up_the_one_ahead() {
    let now = Instant::now();
    let mut pacing = pacing(ms(250), ms(1000));
    let head = pacing.head(now, ms(750));
    pacing.enqueue(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 3.0);
}

#[test]
fn the_task_furthest_behind_sets_the_speed() {
    // The first queued task starts in time at the nominal pace; the second,
    // behind 1000ms of work with 250ms to start in, does not.
    let now = Instant::now();
    let mut pacing = pacing(ms(250), Duration::ZERO);
    let head = pacing.head(now, ms(125));
    pacing.enqueue(now, ms(875));
    pacing.enqueue(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 4.0);
}

#[test]
fn limits_past_what_the_clock_can_represent_bound_nothing() {
    let now = Instant::now();
    let mut pacing = pacing(Duration::MAX, Duration::MAX);
    let head = pacing.head(now, ms(1000));
    pacing.enqueue(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 1.0);
}

#[test]
fn a_task_queued_earlier_has_less_time_left_to_start() {
    let now = Instant::now();
    let mut pacing = pacing(ms(250), Duration::ZERO);
    pacing.enqueue(now, ms(240));

    let later = now + ms(125);
    let head = pacing.head(later, ms(500));

    assert_eq!(pacing.speed(later, &head), 4.0);
}

#[test]
fn a_task_already_past_its_start_deadline_types_everything_ahead_of_it_at_once() {
    let now = Instant::now();
    let mut pacing = pacing(ms(200), Duration::ZERO);
    pacing.enqueue(now, ms(240));

    let later = now + ms(300);
    let head = pacing.head(later, ms(100));

    assert_eq!(pacing.speed(later, &head), f64::INFINITY);
}

#[test]
fn a_started_task_does_not_hold_back_the_tasks_behind_it() {
    let now = Instant::now();
    let mut pacing = pacing(ms(250), Duration::ZERO);
    let started = pacing.enqueue(now, ms(750));
    pacing.enqueue(now, ms(240));
    pacing.dequeue(started);

    // The second task waits only behind what is left of the first.
    let head = pacing.head(now, ms(125));

    assert_eq!(pacing.speed(now, &head), 1.0);
}

#[test]
fn a_block_longer_than_max_block_duration_is_compressed_to_fit() {
    // A 2000-character table at 3ms, with nothing behind it.
    let now = Instant::now();
    let pacing = pacing(ms(200), ms(1000));

    let head = pacing.head(now, ms(6000));

    assert_eq!(pacing.speed(now, &head), 6.0);
}

#[test]
fn a_block_that_fell_behind_its_deadline_speeds_up_to_finish_on_time() {
    let now = Instant::now();
    let pacing = pacing(Duration::ZERO, ms(1000));
    let mut head = pacing.head(now, ms(1000));

    // Half the time gone at the nominal pace, with only a quarter typed.
    head.advance(ms(250));

    assert_eq!(pacing.speed(now + ms(500), &head), 1.5);
}

#[test]
fn holding_the_speed_keeps_it_constant_as_the_queue_drains() {
    // The property that keeps the pace from slowing back down as a backlog
    // empties: typing at the returned speed shrinks the work ahead of each
    // queued task in proportion to the time it has left.
    let now = Instant::now();
    let mut pacing = pacing(ms(500), Duration::ZERO);
    let mut head = pacing.head(now, ms(1500));
    pacing.enqueue(now, ms(240));

    assert_eq!(pacing.speed(now, &head), 3.0);

    // 250ms later, typed at 3x: 750ms of nominal work done.
    head.advance(ms(750));

    assert_eq!(pacing.speed(now + ms(250), &head), 3.0);
}

#[test]
fn scaled_divides_the_delay_by_the_speed() {
    assert_eq!(scaled(ms(3), 1.0), ms(3));
    assert_eq!(scaled(Duration::from_secs(2), 4.0), ms(500));
    assert_eq!(scaled(ms(3), f64::INFINITY), Duration::ZERO);
}
