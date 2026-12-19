//! Release discovery only. No code or instructions from the response are executed.
//! One scheduler serves every window, including sessions that run for days.
use crate::events::{EventProxy, UserEvent};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const RELEASES: &str = "https://github.com/murtaghj/ridge/releases";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const START_DELAY: Duration = Duration::from_secs(60);
const UNAVAILABLE: &str = "Couldn’t reach GitHub. Try again later.";
const INVALID: &str = "Couldn’t verify the release information.";

fn stable(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn release_tag(status: u16, location: Option<&str>) -> Result<Version, &'static str> {
    if status != 302 {
        return Err(INVALID);
    }
    location
        .and_then(|url| url.strip_prefix(RELEASES))
        .and_then(|path| path.strip_prefix("/tag/"))
        .and_then(stable)
        .ok_or(INVALID)
}

fn fetch() -> Result<Version, &'static str> {
    // The public latest-release link avoids GitHub API quotas on shared
    // networks. Read only the redirect header. Never follow it, consult gh
    // credentials or display an arbitrary remote string in the terminal.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(12)))
        .user_agent("Ridge-Update-Check")
        .build()
        .into();
    let response = agent
        .head(format!("{RELEASES}/latest"))
        .call()
        .map_err(|_| UNAVAILABLE)?;
    release_tag(
        response.status().as_u16(),
        response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok()),
    )
}

fn newer(v: &Version) -> bool {
    static CURRENT: std::sync::LazyLock<Version> = std::sync::LazyLock::new(|| {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version")
    });
    *v > *CURRENT
}

fn notes(version: &Version) -> String {
    format!("{RELEASES}/tag/v{version}")
}

pub(crate) fn check_cli() -> i32 {
    match fetch() {
        Ok(v) => {
            println!(
                "Ridge {} installed. Latest release is v{v}.",
                env!("CARGO_PKG_VERSION")
            );
            println!(
                "{}",
                if newer(&v) {
                    "Update available."
                } else {
                    "Up to date."
                }
            );
            println!("{}", notes(&v));
            0
        }
        Err(msg) => {
            eprintln!("ridge: {msg}");
            1
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    paused: bool,
    attempted: Option<u64>,
    succeeded: Option<u64>,
    latest: Option<String>,
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// A concurrently spawning process can hold a duplicate descriptor until
// exec. End our lock with the edit, even if it fails, so a later toggle
// needn't wait for the last descriptor to close.
struct SettingsLock(fs::File);

impl Drop for SettingsLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Settings {
    // A replaced settings or lock file must not block the window on a pipe.
    fn options() -> fs::OpenOptions {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        options
    }

    fn delay(&self, now: u64) -> Duration {
        let Some(at) = self.attempted.filter(|&at| at <= now) else {
            return Duration::ZERO;
        };
        DAY.saturating_sub(Duration::from_secs(now - at))
    }

    fn read(path: &Path) -> io::Result<Self> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(m) if m.is_file() && m.len() <= 2048 => {}
            _ => return Err(io::Error::other("unreadable update settings")),
        }
        use io::Read;
        let file = Self::options().open(path)?;
        let mut bytes = Vec::new();
        file.take(2049).read_to_end(&mut bytes)?;
        if bytes.len() > 2048 {
            return Err(io::Error::other("oversize update settings"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn lock(path: &Path) -> io::Result<SettingsLock> {
        fs::create_dir_all(path.parent().unwrap())?;
        let lock = Self::options()
            .create(true)
            .append(true)
            .open(path.with_extension("lock"))?;
        if !lock.metadata()?.is_file() {
            return Err(io::Error::other("invalid update lock"));
        }
        lock.try_lock()?;
        Ok(SettingsLock(lock))
    }

    // Claim the daily slot before starting a request. A second Ridge process
    // must see the current preference and cannot undo a concurrent opt-out.
    fn edit(path: &Path, edit: impl FnOnce(&mut Self) -> bool) -> io::Result<Self> {
        let _lock = Self::lock(path)?;
        let mut settings = Self::read(path)?;
        if edit(&mut settings) {
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            serde_json::to_writer(tmp.as_file_mut(), &settings)?;
            tmp.persist(path)?;
        }
        Ok(settings)
    }
}

#[derive(Default)]
pub(crate) struct Updates {
    path: Option<PathBuf>,
    settings: Settings,
    next: Option<Instant>,
    wall_due: Option<u64>,
    save_pending: Option<(u64, Version)>,
    started: Option<u64>,
    confirmed: bool,
    last: Option<Version>,
    error: Option<&'static str>,
}

impl Updates {
    pub fn open(home: Option<&Path>) -> Self {
        let Some(home) = home.filter(|p| p.is_absolute()) else {
            return Self::default();
        };
        let path = home.join(".config/ridge/updates.json");
        let mut this = Self {
            path: Some(path.clone()),
            ..Self::default()
        };
        match Settings::read(&path) {
            Ok(settings) => {
                this.last = settings.latest.as_deref().and_then(stable);
                this.settings = settings;
                this.schedule(START_DELAY);
            }
            Err(_) => this.settings_error(),
        }
        this
    }

    fn schedule(&mut self, minimum: Duration) {
        let now = unix_time();
        let wait = self.settings.delay(now).max(minimum);
        self.next = self.daily().then(|| Instant::now() + wait);
        self.wall_due = self.daily().then(|| now.saturating_add(wait.as_secs()));
    }

    // An Instant can stop during sleep. Recheck wall time when the event
    // loop resumes, then claim the daily slot under the cross-process lock.
    pub fn due(&self, now: Instant) -> bool {
        self.next
            .is_some_and(|next| now >= next || self.wall_due.is_some_and(|due| unix_time() >= due))
    }

    fn retry(&mut self) {
        self.next = Some(Instant::now() + Duration::from_secs(2));
        self.wall_due = None;
    }

    fn settings_error(&mut self) {
        self.error = Some("Can’t save settings. Daily checks paused.");
        self.settings.paused = true;
        self.next = None;
        self.wall_due = None;
    }

    pub fn daily(&self) -> bool {
        self.path.is_some() && !self.settings.paused
    }

    pub fn checking(&self) -> bool {
        self.started.is_some()
    }

    pub fn can_schedule(&self) -> bool {
        self.path.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    pub fn available(&self) -> bool {
        self.last.as_ref().is_some_and(newer)
    }

    pub fn notes_url(&self) -> String {
        self.last.as_ref().map_or_else(|| RELEASES.into(), notes)
    }

    pub fn status(&self) -> String {
        if self.checking() {
            "Checking GitHub…".into()
        } else if let Some(message) = self.error {
            message.into()
        } else if let Some(v) = &self.last {
            if newer(v) {
                format!("Ridge {v} is available")
            } else if !self.confirmed {
                format!("Last known release is v{v}")
            } else {
                "You’re up to date".into()
            }
        } else {
            "Check GitHub for a newer release".into()
        }
    }

    pub fn toggle(&mut self) {
        let Some(path) = &self.path else { return };
        let paused = self.daily();
        match Settings::edit(path, |s| {
            s.paused = paused;
            true
        }) {
            Ok(settings) => {
                self.settings = settings;
                self.error = None;
                self.schedule(START_DELAY);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                self.error = Some("Settings busy. Try changing this again.");
            }
            Err(_) => self.settings_error(),
        }
    }

    fn start(&mut self, manual: bool, now: u64) -> bool {
        if self.checking() || (!manual && !self.daily()) {
            return false;
        }
        let mut claimed = manual;
        if let Some(path) = &self.path {
            match Settings::edit(path, |s| {
                if manual || (!s.paused && s.delay(now).is_zero()) {
                    s.attempted = Some(now);
                    claimed = true;
                    true
                } else {
                    false
                }
            }) {
                Ok(settings) => {
                    self.last = settings.latest.as_deref().and_then(stable);
                    self.settings = settings;
                    self.schedule(START_DELAY);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !manual {
                        self.retry();
                        return false;
                    }
                }
                Err(_) => {
                    self.settings_error();
                    if !manual {
                        return false;
                    }
                }
            }
        }
        if claimed {
            self.started = Some(now);
            self.confirmed = false;
            self.error = None;
        }
        claimed
    }

    pub fn check(&mut self, proxy: EventProxy, manual: bool) {
        if !manual && let Some((at, version)) = self.save_pending.take() {
            self.save_result(at, version);
            return;
        }
        if !self.start(manual, unix_time()) {
            return;
        }
        if std::thread::Builder::new()
            .name("ridge-updates".into())
            .spawn(move || {
                proxy.send_user(UserEvent::ReleaseChecked(fetch()));
            })
            .is_err()
        {
            self.finish(Err(UNAVAILABLE));
        }
    }

    pub fn finish(&mut self, result: Result<Version, &'static str>) {
        let Some(started) = self.started.take() else {
            return;
        };
        match result {
            Err(e) => self.error = Some(e),
            Ok(v) => self.save_result(started, v),
        }
    }

    fn save_result(&mut self, started: u64, v: Version) {
        self.save_pending = None;
        self.last = Some(v.clone());
        self.confirmed = true;
        let Some(path) = &self.path else { return };
        match Settings::edit(path, |s| {
            // An unsuccessful attempt tells us nothing about the release.
            if s.succeeded.is_some_and(|previous| previous > started) {
                return false;
            }
            s.succeeded = Some(started);
            s.latest = Some(format!("v{v}"));
            true
        }) {
            Ok(settings) => {
                self.last = settings.latest.as_deref().and_then(stable);
                self.settings = settings;
                self.schedule(START_DELAY);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                self.save_pending = Some((started, v));
                self.retry();
            }
            Err(_) => self.settings_error(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn future() -> Version {
        let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        Version::new(current.major + 1, 0, 0)
    }

    #[test]
    fn accepts_only_an_exact_stable_tag_in_this_repository() {
        let valid = "https://github.com/murtaghj/ridge/releases/tag/v0.10.2";
        let version = release_tag(302, Some(valid)).unwrap();
        assert_eq!(notes(&version), valid);
        assert!(version > stable("v0.9.9").unwrap());
        assert!(!newer(&Version::parse(env!("CARGO_PKG_VERSION")).unwrap()));
        assert_eq!(release_tag(200, Some(valid)), Err(INVALID));
        assert_eq!(release_tag(302, None), Err(INVALID));
        for wrong in [
            "https://github.com/other/ridge/releases/tag/v1.2.3",
            "http://github.com/murtaghj/ridge/releases/tag/v1.2.3",
            "https://github.com.evil.example/murtaghj/ridge/releases/tag/v1.2.3",
            "https://github.com/murtaghj/ridge/releases/latest",
        ] {
            assert_eq!(release_tag(302, Some(wrong)), Err(INVALID));
        }
        for bad_tag in [
            "0.2.0",
            "v0.2",
            "v0.2.0-rc.1",
            "v0.2.0+abc",
            "v1.3.2/?foo",
            "v1.0.0#foo",
            "v01.0.0",
            "v1.0.1\n",
        ] {
            assert_eq!(
                release_tag(302, Some(&format!("{RELEASES}/tag/{bad_tag}"))),
                Err(INVALID)
            );
        }
    }

    #[test]
    fn first_run_is_delayed_and_one_attempt_covers_every_process_even_offline() {
        let home = tempfile::tempdir().unwrap();
        let open = || Updates::open(Some(home.path()));
        let before = Instant::now();
        let mut first = open();
        let mut other = open();
        assert!(first.deadline().unwrap() >= before + START_DELAY);
        assert!(!first.path.as_ref().unwrap().exists());
        let now = unix_time();
        assert!(first.start(false, now));
        assert!(!first.start(true, now));
        assert!(!other.start(false, now));
        first.finish(Err(UNAVAILABLE));
        assert_eq!(first.status(), UNAVAILABLE);
        let mut restart = open();
        assert!(!restart.start(false, now + DAY.as_secs() - 1));
        assert!(restart.start(false, now + DAY.as_secs()));
        assert_eq!(
            restart.settings.delay(now),
            Duration::ZERO,
            "clock moved backward"
        );
    }

    #[test]
    fn opt_out_survives_an_inflight_result_and_a_manual_check() {
        let home = tempfile::tempdir().unwrap();
        let open = || Updates::open(Some(home.path()));
        let mut first = open();
        let mut second = open();
        let now = unix_time();
        assert!(first.start(false, now));
        second.toggle();
        first.finish(Ok(future()));
        assert!(first.available());
        assert_eq!(first.notes_url(), notes(&future()));
        assert!(!first.daily());
        let mut again = open();
        assert_eq!(again.deadline(), None);
        assert!(again.available());
        assert!(!again.start(false, now + DAY.as_secs()));
        assert!(again.start(true, now + 1));
        again.finish(Err(UNAVAILABLE));
        assert!(again.available());
        assert_eq!(again.status(), UNAVAILABLE);
        assert!(again.start(true, now + 2));
        again.finish(Ok(Version::new(0, 0, 0)));
        assert!(!again.available());
        assert_eq!(again.status(), "You’re up to date");
        assert!(!open().daily());
        again.toggle();
        assert!(open().daily());
    }

    #[cfg(unix)]
    #[test]
    fn a_spawning_child_cannot_hold_the_previous_update_lock() {
        let home = tempfile::tempdir().unwrap();
        let mut updates = Updates::open(Some(home.path()));
        updates.toggle();
        let path = updates.path.as_ref().unwrap().clone();
        assert!(Settings::read(&path).unwrap().paused);

        let guard = Settings::lock(&path).unwrap();
        let inherited = guard.0.try_clone().unwrap();
        updates.toggle();
        assert!(Settings::read(&path).unwrap().paused);
        drop(guard);
        updates.toggle();
        assert!(!Settings::read(&path).unwrap().paused);
        drop(inherited);
    }

    #[test]
    fn transient_lock_and_sleep_do_not_disable_daily_checks() {
        let home = tempfile::tempdir().unwrap();
        let mut updates = Updates::open(Some(home.path()));
        let lock = Settings::lock(updates.path.as_ref().unwrap()).unwrap();
        assert!(!updates.start(false, unix_time()));
        assert!(updates.daily() && updates.deadline().is_some());
        drop(lock);
        assert!(updates.start(false, unix_time()));
        updates.finish(Err(UNAVAILABLE));
        updates.wall_due = Some(unix_time());
        assert!(updates.due(Instant::now()));
    }

    #[test]
    fn a_busy_save_retries_without_another_request_or_undoing_opt_out() {
        let home = tempfile::tempdir().unwrap();
        let open = || Updates::open(Some(home.path()));
        let mut first = open();
        let now = unix_time();
        assert!(first.start(false, now));
        open().toggle();
        let lock = Settings::lock(first.path.as_ref().unwrap()).unwrap();
        first.finish(Ok(future()));
        assert!(first.save_pending.is_some());
        drop(lock);
        let (proxy, _rx) = EventProxy::channel();
        first.check(proxy, false);
        assert!(open().available());
        assert!(!first.checking() && !first.daily() && first.deadline().is_none());
    }

    #[test]
    fn later_error_does_not_discard_a_successful_result() {
        let home = tempfile::tempdir().unwrap();
        let open = || Updates::open(Some(home.path()));
        let (mut slow, mut fast) = (open(), open());
        let now = unix_time();
        assert!(slow.start(true, now));
        assert!(fast.start(true, now + 1));
        fast.finish(Err(UNAVAILABLE));
        slow.finish(Ok(future()));
        assert!(open().available());
        assert_eq!(open().settings.attempted, Some(now + 1));
    }

    #[test]
    fn slow_response_cannot_overwrite_a_newer_check() {
        let home = tempfile::tempdir().unwrap();
        let open = || Updates::open(Some(home.path()));
        let mut slow = open();
        let mut fast = open();
        let now = unix_time();
        assert!(slow.start(true, now));
        assert!(fast.start(true, now + 1));
        fast.finish(Ok(future()));
        slow.finish(Ok(Version::new(0, 0, 1)));
        assert!(slow.available());
        assert!(open().available());
    }

    #[test]
    fn private_or_disabled_run_has_no_schedule_or_disk_state() {
        for home in [None, Some(Path::new("relative"))] {
            let mut updates = Updates::open(home);
            updates.toggle();
            assert!(!updates.can_schedule());
            assert!(updates.deadline().is_none());
            assert!(!updates.start(false, 1));
            assert!(updates.start(true, 1));
            updates.finish(Ok(future()));
            assert!(updates.available());
            assert!(updates.path.is_none());
            assert!(updates.deadline().is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_redirected_lock_file_cannot_enable_a_daily_request() {
        let home = tempfile::tempdir().unwrap();
        let mut updates = Updates::open(Some(home.path()));
        let lock = updates.path.as_ref().unwrap().with_extension("lock");
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        let target = home.path().join("target");
        std::os::unix::fs::symlink(&target, &lock).unwrap();
        assert!(!updates.start(false, unix_time()));
        assert!(!target.exists());
        assert!(!updates.daily());
    }

    #[test]
    fn broken_preferences_disable_automatic_requests_and_are_preserved() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".config/ridge/updates.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"broken").unwrap();
        let mut updates = Updates::open(Some(home.path()));
        assert!(!updates.daily());
        assert!(!updates.start(false, unix_time()));
        updates.toggle();
        assert!(!updates.daily());
        assert!(updates.start(true, unix_time()));
        updates.finish(Ok(future()));
        assert!(updates.available());
        assert_eq!(fs::read(path).unwrap(), b"broken");
    }
}
