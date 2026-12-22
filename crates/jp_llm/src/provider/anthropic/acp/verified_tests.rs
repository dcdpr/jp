use std::{
    future,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::*;

/// A check that counts its runs and fails while `failing` is set.
struct Check {
    runs: AtomicUsize,
    failing: bool,
}

impl Check {
    fn new(failing: bool) -> Self {
        Self {
            runs: AtomicUsize::new(0),
            failing,
        }
    }

    fn run(&self, _: Option<Utf8PathBuf>) -> impl Future<Output = Result<(), &'static str>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        future::ready(if self.failing {
            Err("signed out")
        } else {
            Ok(())
        })
    }

    fn run_with_notice(
        &self,
        _: Option<Utf8PathBuf>,
    ) -> impl Future<Output = Result<Vec<String>, &'static str>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        future::ready(Ok(vec!["unsupported version".to_owned()]))
    }

    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

fn directory(name: &str) -> Utf8PathBuf {
    Utf8PathBuf::from(format!("/logins/{name}"))
}

#[tokio::test]
async fn a_passed_check_is_not_run_again_within_the_ttl() {
    let logins = VerifiedLogins::new(VERIFIED_FOR);
    let check = Check::new(false);

    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();
    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();
    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();

    assert_eq!(check.runs(), 1);
}

/// A cached check answers with what the check returned, so a caller that hits
/// the cache still learns about an unsupported runtime.
#[tokio::test]
async fn a_cached_check_returns_the_original_result() {
    let logins = VerifiedLogins::new(VERIFIED_FOR);
    let check = Check::new(false);

    let first = logins
        .verify(Some(directory("sub")), |d| check.run_with_notice(d))
        .await
        .unwrap();
    let cached = logins
        .verify(Some(directory("sub")), |d| check.run_with_notice(d))
        .await
        .unwrap();

    assert_eq!(check.runs(), 1);
    assert_eq!(first, ["unsupported version"]);
    assert_eq!(cached, ["unsupported version"]);
}

#[tokio::test]
async fn each_login_is_checked_on_its_own() {
    let logins = VerifiedLogins::new(VERIFIED_FOR);
    let check = Check::new(false);

    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();
    logins
        .verify(Some(directory("sub2")), |d| check.run(d))
        .await
        .unwrap();
    logins.verify(None, |d| check.run(d)).await.unwrap();

    assert_eq!(check.runs(), 3);
}

#[tokio::test]
async fn a_failed_check_is_run_again() {
    let logins = VerifiedLogins::new(VERIFIED_FOR);
    let failing = Check::new(true);
    let passing = Check::new(false);

    let error = logins
        .verify(Some(directory("sub")), |d| failing.run(d))
        .await
        .unwrap_err();
    logins
        .verify(Some(directory("sub")), |d| passing.run(d))
        .await
        .unwrap();

    assert_eq!(error, "signed out");
    assert_eq!((failing.runs(), passing.runs()), (1, 1));
}

#[tokio::test]
async fn an_expired_check_is_run_again() {
    let logins = VerifiedLogins::new(Duration::ZERO);
    let check = Check::new(false);

    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();
    logins
        .verify(Some(directory("sub")), |d| check.run(d))
        .await
        .unwrap();

    assert_eq!(check.runs(), 2);
}

#[tokio::test]
async fn concurrent_calls_share_one_check() {
    let logins = VerifiedLogins::new(VERIFIED_FOR);
    let check = Check::new(false);
    let (release, released) = tokio::sync::oneshot::channel::<()>();

    let first = logins.verify(Some(directory("sub")), |d| async {
        // Hold the first check open until the second call is waiting on it.
        released.await.unwrap();
        check.run(d).await
    });
    let second = async {
        tokio::task::yield_now().await;
        release.send(()).unwrap();
        logins
            .verify(Some(directory("sub")), |d| check.run(d))
            .await
    };

    let (first, second) = tokio::join!(first, second);

    first.unwrap();
    second.unwrap();
    assert_eq!(check.runs(), 1);
}
