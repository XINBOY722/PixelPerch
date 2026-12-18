//! Updates from this repository's releases: looked for every ten minutes,
//! fetched, and put in place when the user says so. Nothing is run that isn't
//! signed with the project's own key. The Store copy updates itself elsewhere.

pub mod install;
pub mod offer;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use crate::config::data_dir;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net::{self, Net};
use crate::store::STORE;
use offer::{Found, Offer};

/// The only release feed; every published exe is signed with our key.
const FEED: &str = match option_env!("PIXELPERCH_FEED") {
    Some(f) => f,
    None => "https://github.com/XINBOY722/PixelPerch/releases/latest/download/",
};
const ASSET: &str = "pixelperch.exe";
const EVERY: Duration = Duration::from_secs(10 * 60);
/// After signing in, the network takes a moment.
const FIRST: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Unknown,
    Looking,
    Latest,
    /// Fetched; it can be put in place.
    Ready(Offer),
    Trouble,
}

thread_local! {
    /// The looking thread, and a way to ask it to look now.
    static THREAD: RefCell<Option<Sender<()>>> = const { RefCell::new(None) };
    static TO_APP: RefCell<Option<EventSender>> = const { RefCell::new(None) };
    static STATUS: RefCell<Status> = const { RefCell::new(Status::Unknown) };
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

fn set(now: Status) {
    STATUS.set(now);
}

/// UI thread: start or stop looking, following `general.updates`.
pub fn sync(enabled: bool, tx: &EventSender) {
    TO_APP.set(Some(tx.clone()));
    let was = ENABLED.replace(enabled);
    if STORE || !enabled {
        THREAD.set(None);
        if was {
            set(Status::Unknown);
        }
        return;
    }
    if was && THREAD.with_borrow(|t| t.is_some()) {
        return;
    }
    let (ask, asked) = channel();
    let tx = tx.clone();
    net::spawn("update", move || run(&tx, &asked));
    THREAD.set(Some(ask));
}

/// Where things stand, for the menus and Settings.
pub fn status() -> Status {
    STATUS.with_borrow(Clone::clone)
}

/// The UI thread records what the looking thread found. True when it changed.
pub fn note(now: Status) -> bool {
    let was = STATUS.replace(now.clone());
    was != now
}

/// Whether an update is ready to install (for the dock and tray menus).
pub fn ready() -> bool {
    matches!(status(), Status::Ready(_))
}

/// The user wants to know now (from Settings).
pub fn check_now() {
    if STORE || !ENABLED.get() {
        return;
    }
    let sent = THREAD.with_borrow(|t| t.as_ref().is_some_and(|ask| ask.send(()).is_ok()));
    if sent && !matches!(status(), Status::Ready(_)) {
        set(Status::Looking);
        if let Some(tx) = TO_APP.with_borrow(Clone::clone) {
            tx.send(AppEvent::Update(Status::Looking));
        }
    }
}

/// What to say after looking: a fetched update stays there without a network.
fn after(found: Option<Status>, ready: &Option<Offer>) -> Status {
    match (found, ready) {
        (Some(s @ Status::Ready(_)), _) => s,
        (_, Some(o)) => Status::Ready(o.clone()),
        (Some(s), None) => s,
        (None, None) => Status::Trouble,
    }
}

fn run(tx: &EventSender, asked: &Receiver<()>) {
    let mut ready: Option<Offer> = None;
    let mut wait = FIRST;
    loop {
        let next = asked.recv_timeout(wait);
        if next == Err(RecvTimeoutError::Disconnected) {
            return;
        }
        wait = EVERY;
        let found = look(&ready)
            .inspect_err(|e| log::debug(&format!("update: {e}")))
            .ok();
        let now = after(found, &ready);
        if let Status::Ready(o) = &now {
            ready = Some(o.clone());
        }
        tx.send(AppEvent::Update(now));
    }
}

/// A fetched exe still there, if it is the one of `offer`.
fn fetched(offer: &Offer) -> Option<Vec<u8>> {
    std::fs::read(data_dir().join("update").join(ASSET))
        .ok()
        .filter(|f| offer.matches(f))
}

/// Looks at the newest release, and fetches its exe if it is newer.
fn look(ready: &Option<Offer>) -> Result<Status, String> {
    let net = Net::new().map_err(|e| e.to_string())?;
    let json = net
        .json(&format!("{FEED}update.json"))
        .map_err(|e| e.to_string())?
        .ok_or("no release to be found")?;
    let offer = match offer::read(json, offer::current()) {
        Found::Latest => return Ok(Status::Latest),
        Found::Refused => return Err("the release isn't signed by the project".into()),
        Found::Newer(o) => o,
    };
    if ready.as_ref() == Some(&offer) && fetched(&offer).is_some() {
        return Ok(Status::Ready(offer));
    }
    let file = net
        .bytes(&format!("{FEED}{ASSET}"))
        .map_err(|e| e.to_string())?
        .ok_or("the release has no exe")?;
    if !offer.matches(&file) {
        return Err("the exe isn't the one the release speaks of".into());
    }
    let folder = data_dir().join("update");
    std::fs::create_dir_all(&folder)
        .and_then(|_| std::fs::write(folder.join(ASSET), file))
        .map_err(|e| e.to_string())?;
    Ok(Status::Ready(offer))
}

/// From the menu: install the fetched update. The caller then quits; the
/// helper that starts here waits for that and puts the new exe in place.
pub fn install() -> Result<(), String> {
    let Status::Ready(offer) = status() else {
        return Err("there is no update".into());
    };
    install::stage_and_spawn(&offer)
}

/// `--apply-update <dir> <new exe> <version> <sha256>`: helper mode.
pub fn job(args: &[String]) -> Option<i32> {
    let i = args.iter().position(|a| a == "--apply-update")?;
    let dir = PathBuf::from(args.get(i + 1)?);
    let file = PathBuf::from(args.get(i + 2)?);
    let version = args.get(i + 3)?.clone();
    let sha256 = args.get(i + 4)?.clone();
    Some(install::apply(&dir, &file, &version, &sha256))
}

/// At startup: the backup from a finished update can go now.
pub fn finish() {
    if STORE {
        return;
    }
    let _ = install::finish();
}
