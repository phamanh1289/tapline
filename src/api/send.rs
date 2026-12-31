//! Sending a saved request and taking in what comes back, for the window and for assistants.

use crate::i18n::tr;
use super::*;
use crate::model::{FlowId, FlowState};
use crate::proxy::Engine;
use crate::store::Store;
use parking_lot::Mutex;
use shape::Drift;
use std::sync::Arc;

const MAX_REDIRECTS: u8 = 10;

/// Fills in everything, or says in one sentence what is missing.
pub fn prepare(lib: &Library, r: &Request, saved: Option<Id>, store: &Mutex<Store>) -> Result<RequestSpec, String> {
    let (spec, missing) = resolve(r, &lib.auth_for(saved), &lib.variables(), &store.lock().live)?;
    let (app, own): (Vec<&str>, Vec<&str>) = missing.iter().map(String::as_str).partition(|m| m.starts_with("$app."));
    if !own.is_empty() {
        return Err(tr!("No value for {}. Add it to the environment", own.join(", ")));
    }
    if !app.is_empty() {
        let names: Vec<_> = app.iter().map(|m| &m[5..]).collect();
        return Err(tr!("No app has sent {} to this server yet. Turn on the device, use the app once, then send again", names.join(", ")));
    }
    Ok(spec)
}

/// How long a run listens to a stream that does not end by itself.
pub const LISTEN: std::time::Duration = std::time::Duration::from_secs(10);

/// A request on its way, through all of its redirects.
pub struct Call {
    pub id: FlowId,
    pub spec: RequestSpec,
    pub hops: u8,
    /// It has shown up in the store.
    pub seen: bool,
    /// Ends a stream of events after this long, where something waits for the result.
    pub listen: Option<std::time::Duration>,
    pub started: std::time::Instant,
}

impl Call {
    pub fn start(engine: &Engine, spec: RequestSpec) -> Result<Self, String> {
        Ok(Self { id: engine.send_api(spec.clone())?, spec, hops: 0, seen: false, listen: None, started: std::time::Instant::now() })
    }

    /// The latest state, and whether it is final.
    pub fn poll(&mut self, engine: &Engine, store: &Mutex<Store>, follow: bool) -> (Option<Arc<Flow>>, bool) {
        let Some(flow) = store.lock().get(self.id).cloned() else {
            // Gone after it was there: dropped to stay within the memory limit.
            return (None, self.seen);
        };
        self.seen = true;
        if !matches!(flow.state, FlowState::Done | FlowState::Failed(_)) {
            if self.listen.is_some_and(|t| self.started.elapsed() > t) && flow.is_sse() {
                engine.cancel(self.id);
            }
            return (Some(flow), false);
        }
        store.lock().remove(self.id);
        if follow
            && self.hops < MAX_REDIRECTS
            && let Some(next) = redirect(&self.spec, &flow)
            && let Ok(id) = engine.send_api(next.clone())
        {
            (self.id, self.spec, self.hops, self.seen) = (id, next, self.hops + 1, false);
            return (Some(flow), false);
        }
        (Some(flow), true)
    }
}

#[derive(Clone, Default)]
pub struct Finished {
    pub outcomes: Vec<Outcome>,
    pub captured: Vec<(String, Option<String>)>,
    /// How the response differs from what it used to look like.
    pub drift: Vec<Drift>,
}

impl Finished {
    /// Without checks of its own, a request is fine when the server says so.
    pub fn ok(&self, flow: &Flow) -> bool {
        let answered = if self.outcomes.is_empty() { flow.status.is_some_and(|s| s < 400) } else { self.outcomes.iter().all(|o| o.ok) };
        answered && self.drift.is_empty()
    }
}

/// Saves variables from the response, runs the checks, compares the structure and adds to the history.
pub fn finish(lib: &mut Library, r: &Request, saved: Option<Id>, flow: &Flow) -> Finished {
    let millis = flow.timing.total.unwrap_or_default().as_millis() as u64;
    lib.remember(Sent { request: r.clone(), at: flow.started.unix_timestamp(), status: flow.status, millis });
    let mut out = Finished::default();
    let Some(status) = flow.status else { return out };
    let answer = Answer::new(flow);
    for c in r.captures.iter().filter(|c| !c.variable.trim().is_empty()) {
        let value = answer.get(c.part, &c.name);
        if let Some(v) = &value {
            lib.set_variable(c.variable.trim(), v);
        }
        out.captured.push((c.variable.trim().to_owned(), value));
    }
    let vars = lib.variables();
    for c in &r.checks {
        let mut f = Filler { variables: &vars, missing: Default::default(), app: None };
        let value = f.fill(&c.value);
        out.outcomes.push(answer.check(c, &value));
    }
    // Errors have a structure of their own.
    if (200..300).contains(&status)
        && !flow.res_body.truncated
        && let Some(json) = &answer.json
        && let Some(known) = saved.and_then(|id| lib.request(id))
    {
        let new = shape::of(json);
        out.drift = shape::drift(&known.shape, &new);
        if out.drift.is_empty() {
            known.shape = shape::adopt(&known.shape, &new);
        }
    }
    out
}

/// Takes the structure of this response as the one to expect.
pub fn accept(lib: &mut Library, saved: Id, flow: &Flow) {
    if let (Some(json), Some(r)) = (Answer::new(flow).json, lib.request(saved)) {
        r.shape = shape::adopt(&r.shape, &shape::of(&json));
    }
}

/// Something an assistant did.
#[derive(Clone)]
pub enum Change {
    /// Into the collection and folder of these names, created when missing. The id is set.
    Save { collection: String, folder: String, request: Request },
    Remove(Id),
    Answered { request: Request, flow: Arc<Flow> },
}

impl Change {
    pub fn apply(&self, lib: &mut Library) {
        match self {
            Self::Save { collection, folder, request } => {
                if let Some(r) = lib.request(request.id) {
                    *r = request.clone();
                    return;
                }
                let at = match lib.collections.iter().find(|c| c.name.eq_ignore_ascii_case(collection)) {
                    Some(c) => c.id,
                    None => lib.add_collection(Folder { name: collection.clone(), ..Default::default() }),
                };
                let sub = lib.new_id();
                let Some(c) = lib.folder(at) else { return };
                if folder.is_empty() {
                    return c.requests.push(request.clone());
                }
                let i = c.folders.iter().position(|f| f.name.eq_ignore_ascii_case(folder)).unwrap_or_else(|| {
                    c.folders.push(Folder { id: sub, name: folder.clone(), ..Default::default() });
                    c.folders.len() - 1
                });
                c.folders[i].requests.push(request.clone());
            }
            Self::Remove(id) => lib.remove(*id),
            Self::Answered { request, flow } => drop(finish(lib, request, Some(request.id), flow)),
        }
    }
}

/// The library as assistants see it. The window owns the real one: it publishes its state
/// here and picks up the changes made meanwhile.
#[derive(Default)]
pub struct Board {
    pub lib: Library,
    pub pending: Vec<Change>,
}

impl Board {
    pub fn change(&mut self, c: Change) {
        c.apply(&mut self.lib);
        self.pending.push(c);
    }
}

pub type Shared = Arc<Mutex<Board>>;

/// An id that cannot meet one handed out by the window at the same moment.
pub fn outside_id() -> Id {
    use std::hash::{BuildHasher, Hasher};
    let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
    // Fits the numbers JSON can carry exactly.
    (1 << 52) | (random >> 12)
}
