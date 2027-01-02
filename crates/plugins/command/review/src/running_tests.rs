use std::{
    fs,
    io::{self, BufReader},
};

use camino_tempfile::Utf8TempDir;
use doc::lock as file_lock;
use jp_plugin::message::{
    ErrorResponse, InterruptAction, InterruptRequest, QueryCompleteResponse, QueryOutcome,
    QueryRequest,
};
use jp_review_api::{NewCommentRequest, NewReview};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::*;
use crate::{
    anchor::{Anchor, Target as On},
    automate,
    automation::{Automation, AutomationRun},
    model::{Content, NewComment, Reply as Answered, Review, Role, Verdict},
    options::Options,
    pass::{Ended, Outcome, Pass},
    store::{Store, now},
    tests::test_support::{CONVERSATION, Host, ROOT_KEY, Written, eventually, within},
};

/// A review of `docs/a.md` with one draft comment, and the passes of a server
/// whose host the test plays.
struct Fixture {
    _root: Utf8TempDir,
    id: ReviewId,
    store: Store,
    workspace: Arc<Workspace>,
    passes: Arc<Passes>,
    written: Written,
    host: Host,
    _shutdown: watch::Receiver<bool>,
}

fn fixture() -> Fixture {
    fixture_with(Options::default())
}

/// [`fixture`], for a server configured with `options`.
fn fixture_with(options: Options) -> Fixture {
    let root = Utf8TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("docs")).unwrap();
    fs::write(root.path().join("docs/a.md"), "# Title\n\nFirst line.\n").unwrap();
    let workspace = Arc::new(Workspace {
        root: root.path().to_owned(),
        root_key: ROOT_KEY.to_owned(),
        config: json!({ "user": { "name": "Jane Doe <jane@example.com>" } }),
        options,
        store: Store::new(root.path().join(".user/review")),
    });

    let reply = api::create(&workspace.context(), &NewReview {
        files: vec!["docs/a.md".to_owned()],
        title: None,
    })
    .unwrap();
    let id: ReviewId = serde_json::from_str::<Value>(&reply.json).unwrap()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let draft: NewCommentRequest = serde_json::from_value(json!({ "body": "Too long." })).unwrap();
    api::comment(&workspace.context(), id, draft).unwrap();

    let written = Written::default();
    let (reader, host) = io::pipe().unwrap();
    let client = Client::new(Arc::new(Mutex::new(Box::new(written.clone()))));
    let shutdown = client.listen(BufReader::new(reader)).unwrap();

    Fixture {
        _root: root,
        id,
        store: workspace.store.clone(),
        workspace,
        passes: Arc::new(Passes::new(client)),
        written,
        host: Host(Some(host)),
        _shutdown: shutdown,
    }
}

impl Fixture {
    /// Start a pass, in `conversation` when given, as a task of its own.
    fn start(&self, conversation: Option<&str>) -> task::JoinHandle<Result<Reply, ApiError>> {
        let passes = Arc::clone(&self.passes);
        let workspace = Arc::clone(&self.workspace);
        let request = Request::new(
            self.id,
            vec![],
            None,
            conversation.map(|conversation| conversation.parse().unwrap()),
            vec![],
        );

        tokio::spawn(async move { passes.start(workspace, request).await })
    }

    /// How pass 1 ended, once its outcome is recorded.
    async fn ended(&self) -> Ended {
        let store = self.store.clone();
        let id = self.id;
        eventually(move || {
            store.peek(id).is_ok_and(|review| {
                review
                    .passes
                    .get(1)
                    .is_some_and(|pass| pass.ended.is_some())
            })
        })
        .await;

        self.store
            .peek(self.id)
            .unwrap()
            .passes
            .get(1)
            .unwrap()
            .ended
            .clone()
            .unwrap()
    }
}

fn body(reply: &Reply) -> Value {
    serde_json::from_str(&reply.json).unwrap()
}

/// The whole of a first pass: the host creates the conversation, the assistant
/// replies through its tool while the turn runs, and the turn ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_pass_starts_a_conversation_and_records_how_it_ended() {
    let mut f = fixture();
    let starting = f.start(None);
    let query = f.written.first_query().await;
    assert!(query.new);
    assert_eq!(query.title, Some(format!("Review {}: docs/a.md", f.id)));

    f.host.created(&query);
    let reply = within(starting).await.unwrap().unwrap();

    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert_eq!(body(&reply)["number"], 1);
    assert_eq!(body(&reply)["conversation"], CONVERSATION);
    assert_eq!(f.passes.running(f.id), Some(Run::Pass(1)));

    f.store
        .update(f.id, Actor::Run, |review, _| {
            review
                .answer(1, Answered {
                    role: Role::Assistant,
                    author: "jp".to_owned(),
                    created_at: now(),
                    body: "Shortened.".to_owned(),
                    verdict: Some(Verdict::Accept),
                    pass: None,
                    change: None,
                    reference: None,
                    proposed: None,
                    suggestion: None,
                })
                .map_err(|refusal| refusal.message(f.id))
        })
        .unwrap();
    f.host.completed(&query, QueryOutcome::Finished);

    let ended = within(f.ended()).await;
    assert_eq!((ended.outcome, ended.error), (Outcome::Completed, None));
    let review = f.store.peek(f.id).unwrap();
    assert_eq!(review.passes.conversation.as_deref(), Some(CONVERSATION));
    assert_eq!(review.comments[0].replies[0].pass, Some(1));
    eventually(|| f.passes.running(f.id).is_none()).await;
    assert!(
        f.store.lock_pass(f.id).unwrap().is_some(),
        ".pass is let go"
    );
}

/// A pass in a conversation the review has gets no `created`, so it returns
/// once the host has the request, and can be stopped at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_in_a_known_conversation_is_stopped_where_it_runs() {
    let mut f = fixture();
    let reply = within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();
    let query = f.written.first_query().await;
    assert!(!query.new);
    assert_eq!(query.conversation, CONVERSATION);
    assert_eq!(body(&reply)["conversation"], CONVERSATION);

    assert_eq!(f.passes.stop(f.id, None), Ok(Stop::Stopping(Run::Pass(1))));
    let interrupts = f.written.interrupts();
    assert_eq!(
        (interrupts[0].conversation.as_str(), interrupts[0].action),
        (CONVERSATION, InterruptAction::Stop)
    );

    f.host.completed(&query, QueryOutcome::Stopped);
    assert_eq!(within(f.ended()).await.outcome, Outcome::Stopped);
}

/// The conversation a stop has to name doesn't exist yet, so the stop waits for
/// the host to create it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_conversation_exists_waits_for_it() {
    let mut f = fixture();
    let starting = f.start(None);
    let query = f.written.first_query().await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Run(Run::Pass(1)))),
        Ok(Stop::Stopping(Run::Pass(1)))
    );
    assert_eq!(f.written.interrupts(), [] as [InterruptRequest; 0]);

    f.host.created(&query);
    within(starting).await.unwrap().unwrap();
    let written = f.written.clone();
    eventually(move || !written.interrupts().is_empty()).await;
    assert_eq!(f.written.interrupts()[0].conversation, CONVERSATION);

    f.host.completed(&query, QueryOutcome::Stopped);
    assert_eq!(within(f.ended()).await.outcome, Outcome::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_the_host_refuses_fails() {
    let mut f = fixture();
    let starting = f.start(None);
    let query = f.written.first_query().await;

    f.host.answer(&HostToPlugin::Error(ErrorResponse {
        id: query.id.clone(),
        request: Some("query".to_owned()),
        message: "unknown configuration `skill/review`".to_owned(),
    }));

    let refused = within(starting).await.unwrap().unwrap_err();
    assert_eq!(
        refused,
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!(
                "Pass 1 of {} failed: unknown configuration `skill/review`",
                f.id
            )
        )
    );
    let ended = within(f.ended()).await;
    assert_eq!(ended.outcome, Outcome::Failed);
    assert_eq!(
        ended.error.as_deref(),
        Some("unknown configuration `skill/review`")
    );
    assert_eq!(f.store.peek(f.id).unwrap().passes.conversation, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_runs_one_pass_at_a_time() {
    let f = fixture();
    within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();

    let second = within(f.start(Some(CONVERSATION))).await.unwrap();

    assert_eq!(
        second,
        Err(ApiError::conflict(format!(
            "A pass or delegated review of {} is running; wait for it to end, or stop it where it \
             runs.",
            f.id
        )))
    );
}

/// Nothing waits on the assistant, and no message was given.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_with_nothing_to_send_is_refused_and_leaves_no_lock() {
    let f = fixture();
    f.store
        .update(f.id, Actor::Run, |review, _| {
            review
                .withdraw(1, None)
                .map_err(|refusal| refusal.message(f.id))
        })
        .unwrap();

    let refused = within(f.start(None)).await.unwrap();

    assert_eq!(refused.unwrap_err().status, StatusCode::CONFLICT);
    assert!(f.store.lock_pass(f.id).unwrap().is_some());
}

/// The server is shutting down: every pass is stopped, and each records how it
/// ended before the server exits.
#[tokio::test(flavor = "multi_thread")]
async fn shutting_down_stops_every_pass_and_waits_for_each() {
    let mut f = fixture();
    within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();
    let query = f.written.first_query().await;

    f.passes.stop_all();
    let finishing = tokio::spawn({
        let passes = Arc::clone(&f.passes);
        async move { passes.wait().await }
    });
    let written = f.written.clone();
    eventually(move || !written.interrupts().is_empty()).await;
    assert!(!finishing.is_finished(), "it waits for the pass to end");

    f.host.completed(&query, QueryOutcome::Stopped);
    within(finishing).await.unwrap();

    assert_eq!(
        f.store
            .peek(f.id)
            .unwrap()
            .passes
            .get(1)
            .unwrap()
            .ended
            .as_ref()
            .map(|ended| ended.outcome),
        Some(Outcome::Stopped)
    );
}

/// A pass started then would be stopped as soon as it began, its provider
/// request spent for nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_submitted_while_shutting_down_is_refused() {
    let f = fixture();
    f.passes.stop_all();

    let refused = within(f.start(None)).await.unwrap();

    assert_eq!(
        refused,
        Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The server is shutting down, and starts no more passes or delegated reviews."
        ))
    );
    assert_eq!(f.written.queries(), [] as [QueryRequest; 0]);
    assert_eq!(f.store.peek(f.id).unwrap().passes.list, [] as [Pass; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_whose_host_goes_away_is_interrupted() {
    let mut f = fixture();
    within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();

    f.host.leave();

    let ended = within(f.ended()).await;
    assert_eq!(ended.outcome, Outcome::Interrupted);
    assert_eq!(
        ended.error.as_deref(),
        Some("the connection to the host closed")
    );
}

#[test]
fn a_review_without_a_pass_here_has_none_to_stop() {
    let f = fixture();

    assert_eq!(f.passes.stop(f.id, None), Ok(Stop::None));
    assert_eq!(f.passes.running(f.id), None);
}

/// A page that missed the end of pass 1 asks to stop it, while pass 2 runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_naming_another_pass_stops_nothing() {
    let mut f = fixture();
    within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();
    let query = f.written.first_query().await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Run(Run::Pass(2)))),
        Ok(Stop::Other {
            running: Target::Run(Run::Pass(1)),
            asked: Target::Run(Run::Pass(2)),
        })
    );
    assert_eq!(f.written.interrupts(), [] as [InterruptRequest; 0]);

    f.host.completed(&query, QueryOutcome::Finished);
    assert_eq!(within(f.ended()).await.outcome, Outcome::Completed);
}

fn automating(delay_secs: u32) -> Options {
    let options = json!({
        "delegate": { "profiles": { "rfd": { "cfg": ["review/delegate"] } } },
        "automate": { "delay_secs": delay_secs }
    });

    Options::read(options.as_object().unwrap()).unwrap()
}

impl Fixture {
    async fn automate(&self) -> Result<Reply, ApiError> {
        let workspace = Arc::clone(&self.workspace);

        within(
            self.passes
                .automate(workspace, self.id, automate::Request::default()),
        )
        .await
    }

    async fn query(&self, index: usize) -> QueryRequest {
        let written = self.written.clone();
        eventually(move || written.queries().len() > index).await;

        self.written.queries().remove(index)
    }

    async fn until(&self, holds: impl Fn(&Review) -> bool) {
        let (store, id) = (self.store.clone(), self.id);
        eventually(move || store.peek(id).is_ok_and(|review| holds(&review))).await;
    }

    fn automation(&self) -> Automation {
        let review = self.store.peek(self.id).unwrap();

        review.automations.get(1).unwrap().clone()
    }

    async fn propose(&self) {
        self.until(|review| review.delegations.proposing(CONVERSATION).is_some())
            .await;
        self.store
            .update(self.id, Actor::Run, |review, _| {
                let delegation = review.delegations.running().map_or(0, |found| found.number);
                review
                    .propose(delegation, NewComment {
                        role: Role::Reviewer,
                        author: "rfd".to_owned(),
                        created_at: now(),
                        content: Content {
                            anchor: Anchor {
                                version: 1,
                                target: On::Review,
                            },
                            body: "Name it.".to_owned(),
                            suggestion: None,
                            question: false,
                        },
                    })
                    .map_err(|refusal| refusal.message(self.id))
            })
            .unwrap();
    }

    async fn accept(&self, number: u32) {
        self.until(|review| review.passes.admits(CONVERSATION))
            .await;
        self.store
            .update(self.id, Actor::Run, |review, _| {
                review
                    .answer(number, Answered {
                        role: Role::Assistant,
                        author: "jp".to_owned(),
                        created_at: now(),
                        body: "Done.".to_owned(),
                        verdict: Some(Verdict::Accept),
                        pass: None,
                        change: None,
                        reference: None,
                        proposed: None,
                        suggestion: None,
                    })
                    .map_err(|refusal| refusal.message(self.id))
            })
            .unwrap();
    }

    /// Start an automated review, run round 1's delegated review with one
    /// proposal, and wait until the pass countdown is scheduled.
    async fn automate_until_it_waits(&mut self) {
        self.automate().await.unwrap();
        let delegation = self.query(0).await;
        self.host.created(&delegation);
        self.propose().await;
        self.host.completed(&delegation, QueryOutcome::Finished);
        self.until(|review| {
            review
                .automations
                .get(1)
                .is_some_and(|found| found.next.is_some())
        })
        .await;
    }

    /// Wait until the server stops driving the automated review and releases
    /// the `.automation` lock.
    async fn assert_released(&self) {
        let (passes, id) = (Arc::clone(&self.passes), self.id);
        eventually(move || passes.driving(id).is_none()).await;

        assert!(
            self.store.lock_automation(self.id).unwrap().is_some(),
            ".automation lock should be released"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_automated_review_is_driven_until_nothing_is_proposed() {
    let mut f = fixture_with(automating(0));

    let reply = f.automate().await.unwrap();
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert_eq!(body(&reply)["number"], 1);
    assert_eq!(body(&reply)["profile"], "rfd");
    assert_eq!(f.passes.driving(f.id), Some(1));

    let delegation = f.query(0).await;
    assert!(delegation.content.contains("\n## Automated review\n"));
    f.host.created(&delegation);
    f.propose().await;
    f.host.completed(&delegation, QueryOutcome::Finished);

    let pass = f.query(1).await;
    assert!(pass.content.contains("\n## Automated review\n"));
    f.host.created(&pass);
    f.accept(1).await;
    f.accept(2).await;
    f.host.completed(&pass, QueryOutcome::Finished);

    let second = f.query(2).await;
    assert_eq!(second.conversation, CONVERSATION);
    f.host.completed(&second, QueryOutcome::Finished);

    f.until(|review| review.automations.running().is_none())
        .await;
    let automation = f.automation();
    assert_eq!(
        automation.ended.as_ref().map(|ended| ended.reason),
        Some(Reason::NothingProposed)
    );
    assert_eq!(
        automation
            .runs
            .iter()
            .map(AutomationRun::name)
            .collect::<Vec<_>>(),
        ["delegated review 1", "pass 1", "delegated review 2"]
    );
    let review = f.store.peek(f.id).unwrap();
    assert_eq!(review.passes.get(1).unwrap().comments, [1, 2]);
    f.assert_released().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_waiting_automated_review_ends_it_as_cancelled() {
    let mut f = fixture_with(automating(60));
    f.automate_until_it_waits().await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Automation(1))),
        Ok(Stop::Ending(1))
    );
    let reply = within(f.passes.ended(&f.workspace, f.id, 1)).await.unwrap();

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(body(&reply)["ended"]["reason"], "cancelled");
    assert_eq!(body(&reply).get("next"), None);
    let review = f.store.peek(f.id).unwrap();
    assert_eq!(review.passes.list, [] as [Pass; 0]);
    assert_eq!(f.written.queries().len(), 1);
    f.assert_released().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_an_automated_review_stops_its_run_first() {
    let mut f = fixture_with(automating(0));
    f.automate().await.unwrap();
    let delegation = f.query(0).await;
    f.host.created(&delegation);
    f.until(|review| review.delegations.proposing(CONVERSATION).is_some())
        .await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Automation(1))),
        Ok(Stop::Stopping(Run::Delegation(1)))
    );
    let written = f.written.clone();
    eventually(move || !written.interrupts().is_empty()).await;
    assert_eq!(f.automation().ended, None, "it waits for the run to end");

    f.host.completed(&delegation, QueryOutcome::Stopped);
    f.until(|review| review.automations.running().is_none())
        .await;

    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::Cancelled)
    );
    let review = f.store.peek(f.id).unwrap();
    assert_eq!(
        review
            .delegations
            .get(1)
            .and_then(|found| found.ended.as_ref())
            .map(|ended| ended.outcome),
        Some(Outcome::Stopped)
    );
    assert_eq!(f.written.queries().len(), 1);
    f.assert_released().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_run_by_its_number_ends_its_automated_review() {
    let mut f = fixture_with(automating(0));
    f.automate().await.unwrap();
    let delegation = f.query(0).await;
    f.host.created(&delegation);
    f.until(|review| review.delegations.proposing(CONVERSATION).is_some())
        .await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Run(Run::Delegation(1)))),
        Ok(Stop::Stopping(Run::Delegation(1)))
    );
    f.host.completed(&delegation, QueryOutcome::Stopped);
    f.until(|review| review.automations.running().is_none())
        .await;

    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::Cancelled)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shutting_down_ends_a_driven_automated_review_as_interrupted() {
    let mut f = fixture_with(automating(60));
    f.automate_until_it_waits().await;

    f.passes.stop_all();
    within(f.passes.wait()).await;

    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::Interrupted)
    );
    assert_eq!(f.passes.driving(f.id), None);
    assert_eq!(
        f.automate().await,
        Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The server is shutting down, and starts no more passes or delegated reviews."
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delegated_review_started_during_a_wait_takes_over() {
    let mut f = fixture_with(automating(60));
    f.automate_until_it_waits().await;

    let workspace = Arc::clone(&f.workspace);
    within(
        f.passes
            .delegate(workspace, f.id, delegate::Request::new(None, None)),
    )
    .await
    .unwrap();

    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::TakenOver)
    );
    f.assert_released().await;
    assert_eq!(f.passes.running(f.id), Some(Run::Delegation(2)));
    assert_eq!(f.written.interrupts(), [] as [InterruptRequest; 0]);
    // The proposal the automated review referred waits for an answer again.
    assert_eq!(f.store.peek(f.id).unwrap().proposals(), [2]);
}

/// A write by another process reaches the driver through the store alone: the
/// driver reads the review again while it waits, and lets go of the review.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_by_the_reviewer_elsewhere_ends_a_waiting_automated_review() {
    let mut f = fixture_with(automating(60));
    f.automate_until_it_waits().await;

    // Comment 1 is a draft, so resolving it is refused.
    let resolve = |by| {
        f.store.update(f.id, by, |review, _| {
            review
                .resolve(1, now())
                .map(drop)
                .map_err(|refusal| refusal.message(f.id))
        })
    };

    resolve(Actor::Run).unwrap_err();
    assert_eq!(f.automation().ended, None, "a run's refused write is none");

    // The reviewer acted, which ends it although the action is refused.
    resolve(Actor::Reviewer).unwrap_err();

    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::TakenOver)
    );
    assert_eq!(f.store.peek(f.id).unwrap().proposals(), [2]);
    f.assert_released().await;
    assert_eq!(f.written.queries().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_runs_one_automated_review_at_a_time() {
    let mut f = fixture_with(automating(60));
    f.automate_until_it_waits().await;

    assert_eq!(
        f.automate().await,
        Err(ApiError::conflict(format!(
            "An automated review of {} is running; stop it where it runs.",
            f.id
        )))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_the_host_refuses_ends_the_automated_review() {
    let mut f = fixture_with(automating(0));
    f.automate().await.unwrap();
    let delegation = f.query(0).await;

    f.host.answer(&HostToPlugin::Error(ErrorResponse {
        id: delegation.id.clone(),
        request: Some("query".to_owned()),
        message: "unknown configuration `review/delegate`".to_owned(),
    }));
    f.until(|review| review.automations.running().is_none())
        .await;

    let automation = f.automation();
    let ended = automation.ended.clone().unwrap();
    assert_eq!((ended.reason, ended.error), (Reason::RunFailed, None));
    assert_eq!(
        automation.summary().as_deref(),
        Some("Automated review 1 ended after 1 round: delegated review 1 did not complete.")
    );
    let review = f.store.peek(f.id).unwrap();
    assert_eq!(
        review
            .delegations
            .get(1)
            .and_then(|found| found.ended.as_ref())
            .and_then(|ended| ended.error.as_deref()),
        Some("unknown configuration `review/delegate`")
    );
    f.assert_released().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_cant_be_recorded_ends_the_automated_review() {
    let f = fixture_with(automating(0));
    let held = f.store.lock_pass(f.id).unwrap().unwrap();

    f.automate().await.unwrap();
    f.until(|review| review.automations.running().is_none())
        .await;

    let automation = f.automation();
    let ended = automation.ended.clone().unwrap();
    assert_eq!(ended.reason, Reason::RunFailed);
    assert_eq!(
        ended.error,
        Some(format!(
            "A pass or delegated review of {} is running; wait for it to end, or stop it where it \
             runs.",
            f.id
        ))
    );
    assert_eq!(automation.runs, []);
    assert_eq!(f.written.queries(), [] as [QueryRequest; 0]);
    drop(held);
    f.assert_released().await;
}

/// A stop that arrives while the scheduled pass is being recorded finds no
/// flight to interrupt, so the pass is not dispatched once it is recorded.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_the_next_run_is_recorded_keeps_its_query_from_the_host() {
    let mut f = fixture_with(automating(1));
    f.automate_until_it_waits().await;
    // Recording the pass waits for the review's lock, so the pass stays
    // unregistered for as long as the test holds the lock past the countdown.
    let lock_file = f.store.dir().join(f.id.as_str()).join(".lock");
    let writing = file_lock::exclusive(&lock_file).unwrap().unwrap();
    time::sleep(time::Duration::from_millis(1500)).await;

    assert_eq!(
        f.passes.stop(f.id, Some(Target::Automation(1))),
        Ok(Stop::Ending(1))
    );
    drop(writing);
    f.until(|review| review.automations.running().is_none())
        .await;

    let review = f.store.peek(f.id).unwrap();
    // The pass exists only when the stop arrived while it was being recorded.
    let ended = review.passes.get(1).unwrap().ended.clone().unwrap();
    assert_eq!(
        (ended.outcome, ended.error),
        (
            Outcome::Failed,
            Some(format!(
                "Automated review 1 of {} was stopped before pass 1 started.",
                f.id
            ))
        )
    );
    assert_eq!(
        f.automation().ended.map(|ended| ended.reason),
        Some(Reason::Cancelled)
    );
    assert_eq!(f.written.queries().len(), 1);
    f.assert_released().await;
}

#[test]
fn a_stop_finds_what_it_names_among_what_runs() {
    let pass = Run::Pass(3);
    let own = Some((pass, Some(1)));
    let reviewers = Some((pass, None));
    let run = |run| Some(Target::Run(run));
    let automation = |number| Some(Target::Automation(number));

    // Nothing runs.
    assert_eq!(resolve_stop(None, None, None), Stop::None);
    assert_eq!(resolve_stop(None, None, run(pass)), Stop::None);
    assert_eq!(resolve_stop(None, None, automation(1)), Stop::None);
    // A run the reviewer started.
    assert_eq!(resolve_stop(reviewers, None, None), Stop::Stopping(pass));
    assert_eq!(
        resolve_stop(reviewers, None, run(pass)),
        Stop::Stopping(pass)
    );
    assert_eq!(
        resolve_stop(reviewers, None, run(Run::Pass(2))),
        Stop::Other {
            running: Target::Run(pass),
            asked: Target::Run(Run::Pass(2)),
        }
    );
    assert_eq!(resolve_stop(reviewers, None, automation(1)), Stop::Other {
        running: Target::Run(pass),
        asked: Target::Automation(1),
    });
    // An automated review that waits.
    assert_eq!(resolve_stop(None, Some(1), None), Stop::Ending(1));
    assert_eq!(resolve_stop(None, Some(1), automation(1)), Stop::Ending(1));
    assert_eq!(resolve_stop(None, Some(1), automation(2)), Stop::Other {
        running: Target::Automation(1),
        asked: Target::Automation(2),
    });
    assert_eq!(resolve_stop(None, Some(1), run(pass)), Stop::Other {
        running: Target::Automation(1),
        asked: Target::Run(pass),
    });
    // An automated review whose run is in flight.
    assert_eq!(resolve_stop(own, Some(1), None), Stop::Stopping(pass));
    assert_eq!(resolve_stop(own, Some(1), run(pass)), Stop::Stopping(pass));
    assert_eq!(
        resolve_stop(own, Some(1), automation(1)),
        Stop::Stopping(pass)
    );
    // A run the reviewer started, which ended the automated review, before the
    // task driving it finishes:
    // ending the automated review leaves the run untouched.
    assert_eq!(
        resolve_stop(reviewers, Some(1), automation(1)),
        Stop::Ending(1)
    );
}

/// The host reports the last thing the assistant said, and the pass keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn a_pass_records_the_closing_message_of_its_turn() {
    let mut f = fixture();
    within(f.start(Some(CONVERSATION))).await.unwrap().unwrap();
    let query = f.written.first_query().await;

    f.host
        .answer(&HostToPlugin::QueryComplete(QueryCompleteResponse {
            id: query.id.clone(),
            conversation: CONVERSATION.to_owned(),
            outcome: QueryOutcome::Finished,
            data: None,
            answer: Some("Shortened the title.".to_owned()),
        }));

    let ended = within(f.ended()).await;
    assert_eq!(
        (ended.outcome, ended.answer.as_deref()),
        (Outcome::Completed, Some("Shortened the title."))
    );
}
