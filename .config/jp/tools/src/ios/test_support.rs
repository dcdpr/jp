use std::{cell::RefCell, collections::VecDeque};

use serde_json::Value;

use crate::ios::appium::{Appium, Method};

/// Expected request and canned response for [`MockAppium`].
pub(crate) struct Reply {
    pub method: Method,
    /// Substring that the request path must contain.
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

/// Mock [`Appium`] client that verifies requests in order and records every
/// call.
pub(crate) struct MockAppium {
    replies: RefCell<VecDeque<Reply>>,
    pub calls: RefCell<Vec<(Method, String, Option<Value>)>>,
}

impl MockAppium {
    pub(crate) fn new(replies: Vec<Reply>) -> Self {
        Self {
            replies: RefCell::new(replies.into()),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl Appium for MockAppium {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Appium::call is async to support the HTTP client"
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
