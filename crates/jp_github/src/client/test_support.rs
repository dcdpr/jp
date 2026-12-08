//! Pointing a client at a local server.

use std::sync::Arc;

use crate::client::{Inner, Octocrab, build_http_client};

impl Octocrab {
    /// A client that sends REST requests to `base_url` and GraphQL requests to
    /// `{base_url}/graphql`, such as a mock server's.
    pub(crate) fn with_base_url(base_url: &str, token: Option<&str>) -> Self {
        let client = build_http_client(token).expect("test client to build");

        Self {
            inner: Arc::new(Inner {
                client,
                api_base: base_url.to_owned(),
                graphql_url: format!("{base_url}/graphql"),
            }),
        }
    }
}
