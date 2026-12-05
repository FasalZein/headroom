//! Test doubles for the device-code flow: a transport that answers each URL from a queue and logs
//! every request with its simulated send time, and a clock whose sleep only advances time.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use headroom_core::http::Method;
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, TransportError, UnixTime};
use headroom_providers::device_code::Clock;

#[derive(Clone, Default)]
pub struct FakeClock(Arc<Mutex<i64>>);

impl FakeClock {
    pub fn at(t: i64) -> Self {
        Self(Arc::new(Mutex::new(t)))
    }
}

impl Clock for FakeClock {
    fn now(&self) -> UnixTime {
        UnixTime(*self.0.lock().unwrap())
    }

    fn sleep_until(&self, t: UnixTime) {
        let mut now = self.0.lock().unwrap();
        *now = (*now).max(t.0);
    }
}

#[derive(Clone, Debug)]
pub struct Sent {
    pub at: i64,
    pub method: Method,
    pub url: String,
    pub body: String,
    pub authorization: Option<String>,
}

/// Answers each URL from its queue (the last answer repeats); logs each request at the clock's time.
pub struct ScriptedTransport {
    clock: FakeClock,
    answers: Mutex<HashMap<String, VecDeque<HttpResponse>>>,
    pub log: Mutex<Vec<Sent>>,
}

impl ScriptedTransport {
    pub fn new(clock: FakeClock) -> Self {
        Self {
            clock,
            answers: Mutex::new(HashMap::new()),
            log: Mutex::new(Vec::new()),
        }
    }

    pub fn answer(self, url: &str, response: HttpResponse) -> Self {
        self.answers
            .lock()
            .unwrap()
            .entry(url.into())
            .or_default()
            .push_back(response);
        self
    }

    pub fn sent(&self) -> Vec<Sent> {
        self.log.lock().unwrap().clone()
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.log.lock().unwrap().push(Sent {
            at: self.clock.now().0,
            method: request.method.clone(),
            url: request.url.clone(),
            body: String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).into_owned(),
            authorization: request.bearer.as_ref().map(|s| s.expose().to_owned()),
        });
        let mut answers = self.answers.lock().unwrap();
        let queue = answers.get_mut(&request.url).ok_or_else(|| TransportError {
            url: request.url.clone(),
            reason: "no scripted answer".into(),
        })?;
        let answer = if queue.len() > 1 {
            queue.pop_front()
        } else {
            queue.front().cloned()
        };
        answer.ok_or_else(|| TransportError {
            url: request.url.clone(),
            reason: "no scripted answer".into(),
        })
    }
}
