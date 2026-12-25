//! In-memory transport for tests: exact URL routes, call recording, and
//! optional default response. Cloning shares state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::rsnews::error::Result;

use super::{Method, Request, Response, Transport};

#[derive(Clone, Default)]
pub struct MockTransport {
    inner: Arc<MockInner>,
}

#[derive(Default)]
struct MockInner {
    routes: Mutex<HashMap<(Method, String), (u16, String, Vec<(String, String)>)>>,
    requests: Mutex<Vec<Request>>,
    default: Mutex<Option<(u16, String)>>,
    fail: Mutex<Option<String>>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_get(&self, url: &str, status: u16, body: &str) -> &Self {
        self.on(Method::Get, url, status, body, Vec::new())
    }

    pub fn on_get_with_headers(
        &self,
        url: &str,
        status: u16,
        body: &str,
        headers: Vec<(String, String)>,
    ) -> &Self {
        self.on(Method::Get, url, status, body, headers)
    }

    pub fn on_post(&self, url: &str, status: u16, body: &str) -> &Self {
        self.on(Method::Post, url, status, body, Vec::new())
    }

    pub fn on(
        &self,
        method: Method,
        url: &str,
        status: u16,
        body: &str,
        headers: Vec<(String, String)>,
    ) -> &Self {
        self.inner
            .routes
            .lock()
            .unwrap()
            .insert((method, url.to_string()), (status, body.to_string(), headers));
        self
    }

    pub fn always(&self, status: u16, body: &str) {
        *self.inner.default.lock().unwrap() = Some((status, body.to_string()));
    }

    /// Make every call fail with a transport-level error.
    pub fn fail_with(&self, message: &str) {
        *self.inner.fail.lock().unwrap() = Some(message.to_string());
    }

    pub fn requests(&self) -> Vec<Request> {
        self.inner.requests.lock().unwrap().clone()
    }

    pub fn request_count(&self) -> usize {
        self.inner.requests.lock().unwrap().len()
    }

    pub fn called(&self, method: Method, url: &str) -> bool {
        self.inner
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.method == method && r.url == url)
    }
}

impl Transport for MockTransport {
    fn send(&self, request: &Request) -> Result<Response> {
        self.inner.requests.lock().unwrap().push(request.clone());
        if let Some(message) = self.inner.fail.lock().unwrap().clone() {
            return Err(crate::rsnews::error::Error::transport(message));
        }
        let route = self
            .inner
            .routes
            .lock()
            .unwrap()
            .get(&(request.method, request.url.clone()))
            .cloned();
        if let Some((status, body, headers)) = route {
            return Ok(Response {
                status,
                url: request.url.clone(),
                headers,
                body: body.into_bytes(),
            });
        }
        if let Some((status, body)) = self.inner.default.lock().unwrap().clone() {
            return Ok(Response {
                status,
                url: request.url.clone(),
                headers: Vec::new(),
                body: body.into_bytes(),
            });
        }
        Ok(Response {
            status: 404,
            url: request.url.clone(),
            headers: Vec::new(),
            body: b"no mock route".to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_routes() {
        let mock = MockTransport::new();
        mock.on_get("https://a/1", 200, "one");
        let resp = mock.send(&Request::get("https://a/1")).unwrap();
        assert_eq!(resp.text(), "one");
        assert!(mock.called(Method::Get, "https://a/1"));
        assert_eq!(mock.request_count(), 1);
    }

    #[test]
    fn default_route_and_404() {
        let mock = MockTransport::new();
        let resp = mock.send(&Request::get("https://missing")).unwrap();
        assert_eq!(resp.status, 404);
        mock.always(200, "fallback");
        let resp = mock.send(&Request::get("https://anything")).unwrap();
        assert_eq!(resp.text(), "fallback");
    }

    #[test]
    fn fail_mode_returns_transport_error() {
        let mock = MockTransport::new();
        mock.fail_with("boom");
        let err = mock.send(&Request::get("https://x")).unwrap_err();
        assert!(err.is_retryable());
    }

    #[test]
    fn method_is_part_of_the_route() {
        let mock = MockTransport::new();
        mock.on_get("https://x", 200, "get");
        mock.on_post("https://x", 201, "post");
        assert_eq!(mock.send(&Request::get("https://x")).unwrap().status, 200);
        assert_eq!(mock.send(&Request::post("https://x", vec![])).unwrap().status, 201);
    }
}
