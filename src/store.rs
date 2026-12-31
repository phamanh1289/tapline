//! Captured traffic, bounded by count and memory.
//!
//! Flows are shared as `Arc` so the UI can hold a snapshot while the proxy keeps writing;
//! the lock is only held for the short moment of applying one event.

use crate::body::graphql_operation;
use crate::model::*;
use std::collections::VecDeque;
use std::sync::Arc;

const MAX_WS_MESSAGES: usize = 5000;
const MAX_CRASHES: usize = 100;
const MAX_WS_BYTES: usize = 16 * 1024 * 1024;

pub struct Store {
    flows: VecDeque<Arc<Flow>>,
    bytes: usize,
    pub max_flows: usize,
    pub max_bytes: usize,
    rev: u64,
    pub notices: Vec<Notice>,
    /// (source key, host) pairs whose client refused the certificate.
    pub rejected: Vec<(Arc<str>, String)>,
    /// Phones that opened the setup page.
    pub phones: Vec<Phone>,
    pub paused: Vec<Paused>,
    /// What apps sign in with at the moment.
    pub live: crate::api::live::Live,
    /// Picked up by the UI, which owns settings and the clipboard.
    pub rule_changes: Vec<crate::rules::RuleChange>,
    pub screenshot: Option<bytes::Bytes>,
    pub step_pictures: Vec<(u64, bytes::Bytes)>,
    pub recording: Option<std::path::PathBuf>,
    /// Newest last.
    pub crashes: Vec<Arc<crate::crash::Crash>>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            flows: VecDeque::new(),
            bytes: 0,
            max_flows: 5000,
            max_bytes: 256 << 20,
            rev: 1,
            notices: vec![],
            rejected: vec![],
            phones: vec![],
            paused: vec![],
            live: Default::default(),
            rule_changes: vec![],
            screenshot: None,
            step_pictures: vec![],
            recording: None,
            crashes: vec![],
        }
    }
}

impl Store {
    pub fn rev(&self) -> u64 {
        self.rev
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.flows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.flows.is_empty()
    }
    pub fn flows(&self) -> impl DoubleEndedIterator<Item = &Arc<Flow>> {
        self.flows.iter()
    }

    fn position(&self, id: FlowId) -> Option<usize> {
        let at = self.flows.partition_point(|f| f.id < id);
        (self.flows.get(at)?.id == id).then_some(at)
    }

    pub fn get(&self, id: FlowId) -> Option<&Arc<Flow>> {
        self.position(id).map(|i| &self.flows[i])
    }

    pub fn update(&mut self, id: FlowId, f: impl FnOnce(&mut Flow)) {
        let Some(at) = self.position(id) else { return };
        let flow = Arc::make_mut(&mut self.flows[at]);
        let before = flow.stored_bytes();
        f(flow);
        flow.rev += 1;
        self.bytes = self.bytes + flow.stored_bytes() - before;
        self.rev += 1;
    }

    pub fn insert(&mut self, flow: Flow) {
        self.bytes += flow.stored_bytes();
        // Ids are handed out by several threads, so arrivals may be slightly out of order.
        let at = self.flows.partition_point(|f| f.id < flow.id);
        self.flows.insert(at, Arc::new(flow));
        self.rev += 1;
        self.enforce_limits();
    }

    /// Removes everything except pinned flows, for one source or for all.
    pub fn clear(&mut self, source: Option<&str>) {
        // Requests of the API client are not on this list, and it still waits for them.
        let keep = |f: &Flow| f.pinned || f.source.key.as_ref() == crate::proxy::API_SOURCE || source.is_some_and(|s| f.source.key.as_ref() != s);
        self.flows.retain(|f| keep(f));
        self.bytes = self.flows.iter().map(|f| f.stored_bytes()).sum();
        self.crashes.retain(|c| source.is_some_and(|s| c.source.as_ref() != s));
        self.rev += 1;
    }

    pub fn remove(&mut self, id: FlowId) {
        if let Some(f) = self.position(id).and_then(|at| self.flows.remove(at)) {
            self.bytes -= f.stored_bytes();
            self.rev += 1;
        }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Started(flow) => {
                if flow.scheme == "https" && flow.method != "CONNECT" {
                    // Decryption works for this host now, so it no longer needs attention.
                    // A browser trusts a certificate for every host or for none.
                    let all = flow.source.kind == SourceKind::Browser;
                    self.rejected.retain(|(s, h)| *s != flow.source.key || (!all && *h != flow.host));
                }
                self.live.see(&flow);
                self.insert(*flow);
            }
            Event::RequestBody { id, body } => self.update(id, |f| {
                if f.path.contains("graphql") {
                    let decoded = crate::body::decode(&body, &f.req_headers);
                    f.operation = graphql_operation(&decoded.data);
                }
                f.req_body = body;
            }),
            Event::Response { id, status, reason, headers, timing, conn } => {
                if status == 401
                    && let Some(f) = self.get(id).cloned()
                {
                    self.live.refused(&f.url, &f.req_headers);
                }
                self.update(id, |f| {
                f.status = Some(status);
                f.reason = reason;
                f.res_headers = headers;
                f.timing = timing;
                f.conn = ConnDetails { client_http: std::mem::take(&mut f.conn.client_http), ..conn };
                f.state = FlowState::Streaming;
                });
            }
            Event::ResponseProgress { id, body } => self.update(id, |f| f.res_body = body),
            Event::ResponseDone { id, body, trailers, total } => self.update(id, |f| {
                f.res_body = body;
                f.res_trailers = trailers;
                f.timing.total = Some(total);
                if !matches!(f.state, FlowState::Tunnel(_)) {
                    f.state = FlowState::Done;
                }
            }),
            Event::Failed { id, error, body, total } => self.update(id, |f| {
                if let Some(b) = body {
                    f.res_body = b;
                }
                f.timing.total = Some(total);
                // Cancelling is how a stream is ended in the API client.
                if error == "Cancelled" && f.is_sse() {
                    f.timing.total = (time::OffsetDateTime::now_utc() - f.started).try_into().ok();
                    (f.closed_by_app, f.state) = (true, FlowState::Done);
                    return;
                }
                f.state = FlowState::Failed(error);
            }),
            Event::Ws { id, mut message } => self.update(id, |f| {
                // The newest matter most, so the oldest make room.
                let size: usize = f.ws.iter().map(|m| m.data.len()).sum();
                if f.ws.len() >= MAX_WS_MESSAGES || (size > MAX_WS_BYTES && f.ws.len() > 1) {
                    f.ws.drain(..f.ws.len().div_ceil(10));
                }
                message.seq = f.ws_seen;
                f.ws_seen += 1;
                f.ws.push(message);
            }),
            Event::StreamClosed { id, body, total } => self.update(id, |f| {
                f.res_body = body;
                f.timing.total = Some(total);
                f.closed_by_app = true;
                f.state = FlowState::Done;
            }),
            Event::CertRejected { source, host } => {
                let entry = (source.key, host);
                if !self.rejected.contains(&entry) {
                    self.rejected.push(entry);
                }
                self.rev += 1;
            }
            Event::RequestEdited { id, method, url, headers } => self.update(id, |f| {
                let parts = split_url(&url);
                (f.host, f.port, f.path, f.query) = (parts.host, parts.port, parts.path, parts.query);
                (f.method, f.url, f.req_headers) = (method, url, headers);
            }),
            Event::Paused(p) => {
                self.paused.push(*p);
                self.rev += 1;
            }
            Event::Unpaused(id) => {
                self.paused.retain(|p| p.id != id);
                self.rev += 1;
            }
            Event::RuleChanged(c) => {
                self.rule_changes.push(c);
                self.rev += 1;
            }
            Event::Screenshot(png) => {
                self.screenshot = Some(png);
                self.rev += 1;
            }
            Event::StepPicture { step, jpeg } => {
                self.step_pictures.push((step, jpeg));
                self.rev += 1;
            }
            Event::Recording(path) => {
                self.recording = Some(path);
                self.rev += 1;
            }
            Event::Crash(c) => {
                // An app in a crash loop must not fill the memory.
                if self.crashes.len() >= MAX_CRASHES {
                    self.crashes.remove(0);
                }
                self.crashes.push(Arc::new(*c));
                self.rev += 1;
            }
            Event::Phone(phone) => {
                match self.phones.iter_mut().find(|p| p.key == phone.key) {
                    // Reloading the page must not look like a step back.
                    Some(p) => p.step = p.step.max(phone.step),
                    None => self.phones.push(phone),
                }
                self.rev += 1;
            }
            Event::Notice(n) => {
                // Errors are logged where they are shown.
                if !n.error {
                    log::info!("{}", n.text);
                }
                self.notices.push(n);
                self.rev += 1;
            }
        }
        if self.bytes > self.max_bytes {
            self.enforce_limits();
        }
    }

    pub fn enforce_limits(&mut self) {
        while self.flows.len() > self.max_flows {
            let Some(at) = self.flows.iter().position(|f| !f.pinned) else { break };
            if let Some(f) = self.flows.remove(at) {
                self.bytes -= f.stored_bytes();
            }
        }
        if self.bytes <= self.max_bytes {
            return;
        }
        // Free a little extra so this does not run again on the very next event.
        let target = self.max_bytes / 10 * 9;
        for flow in self.flows.iter_mut().filter(|f| !f.pinned && f.stored_bytes() > 0) {
            if self.bytes <= target {
                break;
            }
            self.bytes -= flow.stored_bytes();
            let f = Arc::make_mut(flow);
            for b in [&mut f.req_body, &mut f.res_body] {
                if !b.raw.is_empty() {
                    b.raw = Default::default();
                    b.evicted = true;
                }
            }
            f.ws.clear();
            f.rev += 1;
        }
        self.rev += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(id: FlowId, size: usize) -> Flow {
        let mut f = Flow::new(id, Source::new("s", "S", SourceKind::Shared), "GET", "http://x/");
        f.res_body = Body { raw: vec![0; size].into(), wire_len: size as u64, ..Default::default() };
        f
    }

    #[test]
    fn keeps_order_and_limits() {
        let mut s = Store { max_flows: 3, max_bytes: 250, ..Default::default() };
        for id in [2, 1, 3] {
            s.insert(flow(id, 100));
        }
        assert_eq!(s.flows().map(|f| f.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(s.bytes() <= 250);
        assert!(s.get(1).unwrap().res_body.evicted, "oldest body goes first");
        assert_eq!(s.get(1).unwrap().res_body.wire_len, 100);
        s.update(2, |f| f.pinned = true);
        s.insert(flow(4, 0));
        s.insert(flow(5, 0));
        assert_eq!(s.flows().map(|f| f.id).collect::<Vec<_>>(), [2, 4, 5]);
        s.clear(None);
        assert_eq!((s.len(), s.bytes()), (1, s.get(2).unwrap().stored_bytes()));
    }

    #[test]
    fn updates_do_not_touch_snapshots() {
        let mut s = Store::default();
        s.insert(flow(1, 0));
        let snap = s.get(1).unwrap().clone();
        s.apply(Event::Failed { id: 1, error: "x".into(), body: None, total: Default::default() });
        assert_eq!(snap.state, FlowState::Pending);
        assert_eq!(s.get(1).unwrap().state, FlowState::Failed("x".into()));
    }

    #[test]
    fn keeps_the_newest_messages() {
        let mut s = Store::default();
        s.insert(Flow::new(1, Source::new("a", "a", SourceKind::Android), "GET", "https://x.dev/"));
        for i in 0..MAX_WS_MESSAGES + 10 {
            let data = i.to_string().into();
            s.apply(Event::Ws { id: 1, message: WsMessage { seq: 0, at: time::OffsetDateTime::now_utc(), direction: WsDirection::Received, opcode: 1, data, len: 1, name: String::new(), event_id: String::new() } });
        }
        let f = s.get(1).unwrap();
        assert!(f.ws.len() <= MAX_WS_MESSAGES && f.ws_seen == MAX_WS_MESSAGES as u64 + 10);
        let last = f.ws.last().unwrap();
        assert_eq!((last.seq, &last.data[..]), (5009, &b"5009"[..]));
        assert_eq!(f.ws[0].seq, f.ws_seen - f.ws.len() as u64);
    }

    #[test]
    fn clears_one_source_only() {
        let mut s = Store::default();
        for (id, key) in [(1, "a"), (2, "b"), (3, "a")] {
            s.insert(Flow::new(id, Source::new(key, key, SourceKind::Android), "GET", "https://x.dev/"));
        }
        s.update(3, |f| f.pinned = true);
        s.clear(Some("a"));
        assert_eq!(s.flows().map(|f| f.id).collect::<Vec<_>>(), [2, 3]);
        s.clear(None);
        assert_eq!(s.len(), 1);
    }
}
