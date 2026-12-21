use std::{cell::RefCell, collections::VecDeque};

use serde_json::Value;

use crate::ios::appium::{Appium, Method};

/// One request a [`Fake`] expects, and its answer.
pub(crate) struct Reply {
    pub method: Method,
    /// A part of the path the request must hold.
    pub path: &'static str,
    pub answer: Result<Value, String>,
}

pub(crate) fn reply(method: Method, path: &'static str, answer: Result<Value, String>) -> Reply {
    Reply {
        method,
        path,
        answer,
    }
}

/// An Appium that answers the requests it expects, in order, and records every
/// request it was sent.
pub(crate) struct Fake {
    replies: RefCell<VecDeque<Reply>>,
    pub calls: RefCell<Vec<(Method, String, Option<Value>)>>,
}

impl Fake {
    pub(crate) fn new(replies: Vec<Reply>) -> Self {
        Self {
            replies: RefCell::new(replies.into()),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl Appium for Fake {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the trait's method is async, as the HTTP client's is"
    )]
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        self.calls
            .borrow_mut()
            .push((method, path.to_owned(), body));
        let reply = self
            .replies
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected request {method:?} {path}"));
        assert!(
            reply.method == method && path.contains(reply.path),
            "expected {:?} {}, got {method:?} {path}",
            reply.method,
            reply.path
        );

        reply.answer
    }
}
