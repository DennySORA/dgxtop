//! Playback has its own read-only connection. The display can skip ahead
//! while it is loading without ever queueing more than one new viewport.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use dgxtop_core::clock::{NANOS_PER_MILLI, TimeProvider as _};
use dgxtop_core::event::timeline::{Playback, Timeline, Window};
use dgxtop_core::isolated::isolated;
use dgxtop_history::playback::Chart;
use dgxtop_runtime::clock::BootClock;
use dgxtop_store::events::EventFile;

use super::{Beside, Failure};

// A pending incident has a fixed window even as more samples arrive.
const REFRESH: Duration = Duration::from_secs(10);
const RELEASE: Duration = Duration::from_secs(45);

#[derive(Debug, Default)]
struct Request {
    wanted: Option<Window>,
    ready: Option<(Instant, Arc<Playback>)>,
}

#[derive(Debug)]
struct Reader {
    shared: Arc<Mutex<Request>>,
    wake: Sender<()>,
}

pub(super) fn start(path: PathBuf, beside: &mut Beside) -> Result<Arc<dyn Timeline>, Failure> {
    let shared = Arc::new(Mutex::new(Request::default()));
    let (wake, asked) = bounded(1);
    let reader = Reader {
        shared: Arc::clone(&shared),
        wake,
    };
    beside.helper("timeline", move || run(&path, &shared, &asked))?;
    Ok(Arc::new(reader))
}

impl Timeline for Reader {
    fn now_ms(&self) -> i64 {
        i64::try_from(BootClock.now_utc_ns() / i128::from(NANOS_PER_MILLI)).unwrap_or_default()
    }

    fn read(&self, window: Window) -> Option<Arc<Playback>> {
        let mut request = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if request.wanted == Some(window) {
            return None;
        }
        if let Some((when, result)) = &request.ready
            && result.window == window
            && when.elapsed() < REFRESH
        {
            return Some(Arc::clone(result));
        }
        if self.wake.try_send(()) == Err(TrySendError::Disconnected(())) {
            return Some(Arc::new(failed(
                window,
                "Timeline reader stopped".to_owned(),
            )));
        }
        request.wanted = Some(window);
        None
    }
}

fn run(path: &Path, shared: &Mutex<Request>, asked: &Receiver<()>) {
    let mut chart = Chart::default();
    loop {
        match asked.recv_timeout(RELEASE) {
            Ok(()) => (),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                chart = Chart::default();
                shared.lock().unwrap_or_else(PoisonError::into_inner).ready = None;
                continue;
            }
        }
        let window = shared.lock().unwrap_or_else(PoisonError::into_inner).wanted;
        let Some(window) = window else { continue };
        let query = isolated(|| load(path, window, &mut chart, asked));
        let result = query.flatten().unwrap_or_else(|why| {
            chart = Chart::default();
            failed(window, why)
        });
        let mut request = shared.lock().unwrap_or_else(PoisonError::into_inner);
        if request.wanted == Some(window) && asked.is_empty() {
            request.wanted = None;
            request.ready = Some((Instant::now(), Arc::new(result)));
            drop(request);
        } else {
            drop(request);
            chart = Chart::default();
        }
    }
}

fn failed(window: Window, why: String) -> Playback {
    Playback {
        window,
        trouble: Some(why),
        ..Playback::default()
    }
}

fn load(
    path: &Path,
    window: Window,
    chart: &mut Chart,
    asked: &Receiver<()>,
) -> Result<Playback, String> {
    for part in chart.prepare(window) {
        let detailed = chart.details();
        let take = |moment| {
            chart.take(moment);
            asked.is_empty()
        };
        if detailed {
            EventFile::visit(path, part, take)
        } else {
            EventFile::overview(path, part, take)
        }
        .map_err(|why| why.to_string())?;
        if !asked.is_empty() {
            return Ok(Playback::default());
        }
    }
    let mut view = chart.playback();
    view.usage = EventFile::usage(path).ok();
    Ok(view)
}
