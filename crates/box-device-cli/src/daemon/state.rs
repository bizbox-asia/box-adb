//! Daemon state: warm sessions, device cache and per-device helpers.

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use box_adb::{AdbClient, DeviceInfo, ForwardLease, resolve_target};
use box_client::{RemoteClient, UiUpdate};
use box_proto::{UiDeltaV2, UiSnapshotV2};
use box_ui::mirror::UiMirror;
use box_ui::{UiNode, dump_ui_via_adb};

/// How long a daemon UI snapshot is served from RAM before refetching.
const UI_CACHE_TTL: Duration = Duration::from_millis(1000);
/// Event checks are cheap but still an agent roundtrip: at most one per interval.
const UI_EVENT_CHECK_INTERVAL: Duration = Duration::from_millis(250);

struct UiCacheEntry {
    mirror: UiMirror,
    stored: Instant,
    source: &'static str,
}

/// Whether an event check is due, keeping agent roundtrips off the hot path.
fn event_check_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= UI_EVENT_CHECK_INTERVAL)
}

const EVENT_VIEW_TEXT_CHANGED: u32 = 0x10;
const EVENT_WINDOW_STATE_CHANGED: u32 = 0x20;
const EVENT_WINDOW_CONTENT_CHANGED: u32 = 0x800;
const EVENT_VIEW_SCROLLED: u32 = 0x1000;
const EVENT_WINDOWS_CHANGED: u32 = 0x400000;

/// Events that change the window structure. Content/text/scroll events are
/// far too frequent to invalidate on; the 1 s TTL and the delta path cover
/// them without turning every dump into a full walk.
fn events_invalidate(events: &[box_proto::UiEventBin]) -> bool {
    events.iter().any(|event| {
        matches!(
            event.event_type,
            EVENT_WINDOW_STATE_CHANGED | EVENT_WINDOWS_CHANGED
        )
    })
}

/// Serials whose device entry disappeared or changed state/transport since
/// the previous watcher update; their cached UI is no longer trustworthy.
fn stale_serials(previous: &[DeviceInfo], next: &[DeviceInfo]) -> Vec<String> {
    previous
        .iter()
        .filter(|old| {
            next.iter()
                .find(|new| new.serial == old.serial)
                .is_none_or(|new| new.state != old.state || new.transport != old.transport)
        })
        .map(|old| old.serial.clone())
        .collect()
}

pub(crate) struct WarmSession {
    remote: RemoteClient,
    _lease: ForwardLease,
}

pub(crate) struct DaemonState {
    pub(crate) adb: AdbClient,
    devices_cache: Arc<RwLock<Vec<DeviceInfo>>>,
    cache_ready: Arc<AtomicBool>,
    pub(crate) sessions: Mutex<HashMap<String, WarmSession>>,
    ui_mirrors: Arc<Mutex<BTreeMap<String, UiCacheEntry>>>,
    ui_event_seq: Mutex<BTreeMap<String, u64>>,
    ui_event_checked: Mutex<BTreeMap<String, Instant>>,
    pub(crate) shutdown: Arc<AtomicBool>,
}

impl DaemonState {
    pub(crate) fn new(adb: AdbClient) -> Self {
        let devices_cache = Arc::new(RwLock::new(Vec::new()));
        let cache_ready = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));
        let ui_mirrors = Arc::new(Mutex::new(BTreeMap::new()));

        // Seed cache immediately if ADB server is reachable.
        if let Ok(initial) = adb.list_devices()
            && let Ok(mut guard) = devices_cache.write()
        {
            *guard = initial;
            cache_ready.store(true, Ordering::Release);
        }

        // Background push-watcher via `host:track-devices` so `devices` reads straight from RAM (<0.1ms).
        let adb_bg = adb.clone();
        let cache_bg = Arc::clone(&devices_cache);
        let ready_bg = Arc::clone(&cache_ready);
        let stop_bg = Arc::clone(&shutdown);
        let mirrors_bg = Arc::clone(&ui_mirrors);
        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match adb_bg.watch_devices() {
                    Ok((rx, handle)) => {
                        let mut previous: Vec<DeviceInfo> = Vec::new();
                        while !stop_bg.load(Ordering::Relaxed) {
                            match rx.recv_timeout(Duration::from_millis(250)) {
                                Ok(list) => {
                                    // A disconnect or state change invalidates the
                                    // cached UI mirror for that device.
                                    if let Ok(mut mirrors) = mirrors_bg.lock() {
                                        for serial in stale_serials(&previous, &list) {
                                            mirrors.remove(&serial);
                                        }
                                    }
                                    previous = list.clone();
                                    if let Ok(mut guard) = cache_bg.write() {
                                        *guard = list;
                                        ready_bg.store(true, Ordering::Release);
                                    }
                                }
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        drop(handle);
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(500));
                    }
                }
            }
        });

        Self {
            adb,
            devices_cache,
            cache_ready,
            sessions: Mutex::new(HashMap::new()),
            ui_mirrors,
            ui_event_seq: Mutex::new(BTreeMap::new()),
            ui_event_checked: Mutex::new(BTreeMap::new()),
            shutdown,
        }
    }

    pub(crate) fn current_devices(&self) -> Result<Vec<DeviceInfo>, String> {
        if self.cache_ready.load(Ordering::Acquire)
            && let Ok(guard) = self.devices_cache.read()
        {
            return Ok(guard.clone());
        }
        let list = self.adb.list_devices().map_err(|e| e.to_string())?;
        if let Ok(mut guard) = self.devices_cache.write() {
            *guard = list.clone();
            self.cache_ready.store(true, Ordering::Release);
        }
        Ok(list)
    }

    pub(crate) fn pick_serial(
        &self,
        explicit: Option<&str>,
        aliases: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let devices = self.current_devices()?;
        let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
        let target = explicit.or(env_serial.as_deref());
        resolve_target(&devices, aliases, target).map_err(|e| e.to_string())
    }

    /// Like [`Self::pick_serial`], but `-d` / `-e` restrict auto-selection.
    pub(crate) fn pick_serial_with_transport(
        &self,
        explicit: Option<&str>,
        aliases: &BTreeMap<String, String>,
        transport: box_adb::HostTransport,
    ) -> Result<String, String> {
        let devices = self.current_devices()?;
        let env_serial = env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty());
        let target = explicit.or(env_serial.as_deref());
        box_adb::resolve_target_with_transport(&devices, aliases, target, transport)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn with_warm_remote<T, F>(&self, serial: &str, mut f: F) -> Result<T, String>
    where
        F: FnMut(&mut RemoteClient) -> Result<T, String>,
    {
        let mut sessions = self.sessions.lock().map_err(|_| "session lock poisoned".to_owned())?;
        if let Some(sess) = sessions.get_mut(serial) {
            match f(&mut sess.remote) {
                Ok(val) => return Ok(val),
                Err(_) => {
                    sessions.remove(serial);
                }
            }
        }
        let (remote, lease) = crate::connect_remote(&self.adb, serial)?;
        sessions.insert(
            serial.to_owned(),
            WarmSession {
                remote,
                _lease: lease,
            },
        );
        let sess = sessions.get_mut(serial).unwrap();
        let res = f(&mut sess.remote);
        if res.is_err() {
            sessions.remove(serial);
        }
        res
    }

    /// Cached envelope-v2 snapshot: RAM mirror first, agent on miss, XML last.
    pub(crate) fn fast_ui_snapshot(&self, serial: &str, refresh: bool) -> Result<UiSnapshotV2, String> {
        if refresh {
            self.ui_invalidate(serial);
        }
        self.ui_events_invalidate(serial);
        if let Some(snapshot) = self.ui_cached(serial) {
            return Ok(snapshot);
        }
        // Incremental update first: the agent only re-walks what changed.
        if let Some(base_seq) = self.ui_mirror_seq(serial) {
            let update = self.with_warm_remote(serial, |remote| {
                remote.get_ui_delta(base_seq).map_err(|e| format!("{e:?}"))
            });
            match update {
                Ok(UiUpdate::Delta(delta)) => {
                    if let Ok(snapshot) = self.apply_ui_delta(serial, &delta) {
                        return Ok(snapshot);
                    }
                }
                Ok(UiUpdate::Snapshot(snapshot)) => {
                    self.ui_store(serial, snapshot.clone());
                    return Ok(snapshot);
                }
                Err(_) => {}
            }
        }
        let fetched = self.with_warm_remote(serial, |remote| {
            remote
                .get_ui_snapshot_v2(false)
                .or_else(|_| remote.get_ui_tree_bin_v2())
                .map_err(|e| format!("{e:?}"))
        });
        match fetched {
            Ok(snapshot) => {
                self.ui_store(serial, snapshot.clone());
                Ok(snapshot)
            }
            Err(error) => {
                self.ui_invalidate(serial);
                Err(error)
            }
        }
    }

    pub(crate) fn fast_ui_nodes(&self, serial: &str) -> Result<Vec<UiNode>, String> {
        if let Ok(snapshot) = self.fast_ui_snapshot(serial, false) {
            return Ok(crate::ui::to_ui_nodes(snapshot.nodes));
        }
        dump_ui_via_adb(&self.adb, serial).map_err(|e| e.to_string())
    }

    /// `(seq, nodes, windows, stale, shm path)` for a device mirror, if any.
    pub(crate) fn ui_mirror_status(
        &self,
        serial: &str,
    ) -> Option<(u64, usize, usize, bool, &'static str, std::path::PathBuf)> {
        let mirrors = self.ui_mirrors.lock().ok()?;
        let entry = mirrors.get(serial)?;
        let snapshot = entry.mirror.last_snapshot()?;
        Some((
            entry.mirror.seq(),
            snapshot.nodes.len(),
            snapshot.windows.len(),
            entry.mirror.is_stale(),
            entry.source,
            entry.mirror.shm_path(),
        ))
    }

    pub(crate) fn ui_invalidate(&self, serial: &str) {
        if let Ok(mut mirrors) = self.ui_mirrors.lock() {
            mirrors.remove(serial);
        }
    }

    /// Keep the last snapshot/seq but stop serving it from cache, so the next
    /// read goes through the agent's delta path.
    fn ui_mark_stale(&self, serial: &str) {
        if let Ok(mut mirrors) = self.ui_mirrors.lock()
            && let Some(entry) = mirrors.get_mut(serial)
        {
            entry.mirror.mark_stale();
        }
    }

    /// Drop the cached mirror when the agent journal reports a structural change.
    ///
    /// Agents without event support return an error; the TTL still applies.
    fn ui_events_invalidate(&self, serial: &str) {
        if self.ui_mirrors.lock().map(|m| !m.contains_key(serial)).unwrap_or(true) {
            return;
        }
        let now = Instant::now();
        let due = self
            .ui_event_checked
            .lock()
            .map(|checked| event_check_due(checked.get(serial).copied(), now))
            .unwrap_or(true);
        if !due {
            return;
        }
        if let Ok(mut checked) = self.ui_event_checked.lock() {
            checked.insert(serial.to_owned(), now);
        }
        let since = self
            .ui_event_seq
            .lock()
            .ok()
            .and_then(|seqs| seqs.get(serial).copied())
            .unwrap_or(0);
        let events = self.with_warm_remote(serial, |remote| {
            remote.get_ui_events(since).map_err(|e| format!("{e:?}"))
        });
        let Ok(events) = events else {
            return;
        };
        if let Some(last) = events.last().map(|event| event.seq)
            && let Ok(mut seqs) = self.ui_event_seq.lock()
        {
            seqs.insert(serial.to_owned(), last);
        }
        if events_invalidate(&events) {
            // Keep the mirror (and its seq) so the next read can apply a cheap
            // delta instead of paying for a full walk.
            self.ui_mark_stale(serial);
        }
    }

    /// Apply an agent delta to the mirror and publish the new snapshot.
    pub(crate) fn apply_ui_delta(
        &self,
        serial: &str,
        delta: &UiDeltaV2,
    ) -> Result<UiSnapshotV2, String> {
        let Ok(mut mirrors) = self.ui_mirrors.lock() else {
            return Err("UI mirror lock poisoned".to_owned());
        };
        let entry = mirrors
            .get_mut(serial)
            .ok_or_else(|| "UI mirror has no snapshot".to_owned())?;
        match entry.mirror.apply(delta) {
            Ok(_) => {
                entry.stored = Instant::now();
                entry.source = "delta";
                let _ = entry.mirror.publish();
                entry
                    .mirror
                    .snapshot()
                    .cloned()
                    .ok_or_else(|| "UI mirror is stale".to_owned())
            }
            Err(error) => {
                if matches!(error, box_ui::mirror::MirrorError::Gap { .. }) {
                    entry.mirror.mark_stale();
                }
                Err(error.to_string())
            }
        }
    }

    fn ui_mirror_seq(&self, serial: &str) -> Option<u64> {
        let mirrors = self.ui_mirrors.lock().ok()?;
        // A stale mirror is still a valid delta base: the agent answers with
        // a full snapshot when it does not know the seq.
        Some(mirrors.get(serial)?.mirror.seq())
    }

    fn ui_cached(&self, serial: &str) -> Option<UiSnapshotV2> {
        let mirrors = self.ui_mirrors.lock().ok()?;
        let entry = mirrors.get(serial)?;
        if entry.stored.elapsed() > UI_CACHE_TTL {
            return None;
        }
        entry.mirror.snapshot().cloned()
    }

    fn ui_store(&self, serial: &str, snapshot: UiSnapshotV2) {
        let Ok(mut mirrors) = self.ui_mirrors.lock() else {
            return;
        };
        let entry = mirrors.entry(serial.to_owned()).or_insert_with(|| UiCacheEntry {
            mirror: UiMirror::new(serial),
            stored: Instant::now(),
            source: "full",
        });
        let seq = entry.mirror.seq() + 1;
        if entry.mirror.install(seq, snapshot).is_ok() {
            entry.stored = Instant::now();
            entry.source = "full";
            let _ = entry.mirror.publish();
        }
    }
}

#[cfg(test)]
mod invalidation_tests {
    use super::{event_check_due, events_invalidate, stale_serials};
    use box_adb::{DeviceInfo, DeviceState};

    fn device(serial: &str, state: DeviceState) -> DeviceInfo {
        DeviceInfo {
            serial: serial.to_owned(),
            state,
            product: None,
            model: None,
            device: None,
            transport: "usb".to_owned(),
            transport_id: None,
        }
    }

    #[test]
    fn event_checks_are_rate_limited() {
        use super::event_check_due;
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert!(event_check_due(None, now));
        assert!(!event_check_due(Some(now), now));
        assert!(event_check_due(Some(now - Duration::from_millis(250)), now));
        assert!(!event_check_due(Some(now - Duration::from_millis(100)), now));
    }

    #[test]
    fn invalidates_on_tree_changing_accessibility_events() {
        use box_proto::UiEventBin;
        let event = |event_type: u32| UiEventBin {
            event_type,
            ..UiEventBin::default()
        };
        assert!(events_invalidate(&[event(0x20)]));
        assert!(events_invalidate(&[event(0x400000)]));
        // Content churn must not drop the cache; TTL + delta handle it.
        assert!(!events_invalidate(&[event(0x800)]));
        assert!(!events_invalidate(&[event(0x1000)]));
        assert!(!events_invalidate(&[event(0x10)]));
        assert!(!events_invalidate(&[event(0x1)]));
        assert!(!events_invalidate(&[]));
    }

    #[test]
    fn invalidates_only_removed_or_changed_devices() {
        let a = device("A", DeviceState::Device);
        let b = device("B", DeviceState::Device);
        assert!(stale_serials(&[a.clone(), b.clone()], &[a.clone(), b.clone()]).is_empty());

        let removed = stale_serials(&[a.clone(), b.clone()], &[b.clone()]);
        assert_eq!(removed, ["A"]);

        let offline = device("A", DeviceState::Offline);
        assert_eq!(stale_serials(&[a.clone()], &[offline]), ["A"]);

        let wifi = DeviceInfo { transport: "wifi".to_owned(), ..a.clone() };
        assert_eq!(stale_serials(&[a], &[wifi]), ["A"]);

        let new = device("C", DeviceState::Device);
        assert!(stale_serials(&[], &[new]).is_empty(), "new devices have no cached mirror");
    }
}
