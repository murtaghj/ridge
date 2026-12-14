//! Select a storage profile once, before starting hooks, fonts or panes.
//! A protected or private launch never enters legacy session recovery.
use super::{
    inbox::Inbox,
    persistence::{self, Startup},
    sessions::{self, HistoryEntry, Snapshot},
};
use crate::pane::PaneId;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};
#[cfg(unix)]
use {
    super::encrypted::{self, Database},
    std::rc::Rc,
    zeroize::Zeroizing,
};

pub struct Launch {
    pub(crate) profile: Profile,
    pub(crate) inbox: Inbox,
    pub(crate) startup: io::Result<Startup>,
    pub(crate) history: Vec<HistoryEntry>,
    pub(crate) offer: bool,
}

pub(crate) enum Profile {
    Local {
        #[cfg(unix)]
        _gate: std::fs::File,
    },
    Private,
    #[cfg(unix)]
    Encrypted(Rc<Database>),
}

#[cfg(unix)]
fn no_core_dump() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    // SAFETY: the dumpability flag is process-local and resets on exec.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: both calls use an initialized rlimit. Preserve the hard
        // limit so programs in a pane can still enable their own dumps.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_CORE, &mut limit) != 0 {
                return Err(io::Error::last_os_error());
            }
            limit.rlim_cur = 0;
            if libc::setrlimit(libc::RLIMIT_CORE, &limit) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn prompt(label: &str) -> io::Result<Zeroizing<String>> {
    rpassword::prompt_password(label)
        .map(Zeroizing::new)
        .map_err(|_| io::Error::other("A controlling terminal is required. No data was opened."))
}

#[cfg(unix)]
pub(crate) fn configure(args: &[String]) -> i32 {
    if let [verb, path] = args
        && verb == "backup"
    {
        let backup = || -> io::Result<()> {
            let home =
                std::env::home_dir().ok_or_else(|| io::Error::other("Home directory missing."))?;
            if !encrypted::enabled(&home)? {
                return Err(io::Error::other("No encrypted profile."));
            }
            no_core_dump()?;
            Database::backup(&home, &prompt("Ridge passphrase: ")?, Path::new(path))
        };
        return match backup() {
            Ok(()) => {
                println!("Encrypted backup verified. Keep the original passphrase.");
                0
            }
            Err(err) => {
                eprintln!("ridge: {err}");
                1
            }
        };
    }
    let copy = match args {
        [create] if create == "create" => false,
        [create, opt] if create == "create" && opt == "--import" => true,
        _ => {
            eprintln!("usage: ridge storage create [--import] | backup <new-file>");
            return 2;
        }
    };
    let create = || -> io::Result<()> {
        let home =
            std::env::home_dir().ok_or_else(|| io::Error::other("Home directory missing."))?;
        if encrypted::enabled(&home)? {
            return Err(io::Error::other(
                "Encryption is already enabled. Use ridge --unlock.",
            ));
        }
        no_core_dump()?;
        eprintln!(
            "Quit other Ridge windows first. Future launches will require this passphrase.\nUse at least 15 characters and keep it in your password manager. There is no reset.\nExisting unencrypted files and backups will remain on disk."
        );
        if !copy {
            eprintln!(
                "Starting empty. Cancel now and use --import to copy existing inbox and session data."
            );
        }
        let pass = prompt("New Ridge passphrase: ")?;
        if pass.trim().chars().count() < 15 {
            return Err(io::Error::other("Passphrase too short."));
        }
        if pass != prompt("Confirm passphrase: ")? {
            return Err(io::Error::other("Passphrases differ."));
        }
        Database::create(&home, &pass, copy)
    };
    match create() {
        Ok(()) => {
            println!(
                "Encryption enabled. Run ridge --unlock to start. Older files and backups remain unencrypted."
            );
            0
        }
        Err(err) => {
            eprintln!("ridge: {err}");
            1
        }
    }
}

impl Launch {
    pub fn prepare(arg: Option<&str>) -> io::Result<Self> {
        if arg == Some("--private") {
            return Ok(Self {
                profile: Profile::Private,
                inbox: Inbox::default(),
                startup: Ok(Startup::default()),
                history: vec![],
                offer: false,
            });
        }
        let home =
            std::env::home_dir().ok_or_else(|| io::Error::other("Home directory missing."))?;
        #[cfg(unix)]
        let gate = encrypted::gate(&home, false)?;
        #[cfg(unix)]
        if arg == Some("--unlock") || encrypted::enabled(&home)? {
            if !encrypted::enabled(&home)? {
                return Err(io::Error::other(
                    "No encrypted profile. Run ridge storage create first.",
                ));
            }
            no_core_dump()?;
            #[cfg(target_os = "macos")]
            if arg != Some("--unlock") && std::fs::File::open("/dev/tty").is_err() {
                return crate::platform::macos::unlock_profile(|pass| Self::unlock(&home, pass));
            }
            return Self::unlock(&home, &prompt("Ridge passphrase: ")?);
        }
        #[cfg(not(unix))]
        if arg == Some("--unlock") {
            return Err(io::Error::other("Encryption unavailable."));
        }
        let history = sessions::load_history(&sessions::history_path(&home));
        let startup = persistence::load_session(&home);
        let offer = sessions::ended_badly(&home);
        Ok(Self {
            profile: Profile::Local {
                #[cfg(unix)]
                _gate: gate,
            },
            inbox: Inbox::open(&home),
            startup,
            history,
            offer,
        })
    }

    #[cfg(unix)]
    fn unlock(home: &Path, pass: &str) -> io::Result<Self> {
        let (db, data) = Database::unlock(home, pass)?;
        let db = Rc::new(db);
        Ok(Self {
            inbox: Inbox::encrypted(db.clone(), data.log),
            profile: Profile::Encrypted(db),
            startup: Ok(Startup {
                snapshot: data.snapshot,
                backup: None,
            }),
            history: data.history,
            offer: data.running,
        })
    }
}

impl Profile {
    pub(crate) fn local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }
    pub(crate) fn private(&self) -> bool {
        matches!(self, Self::Private)
    }

    pub(crate) fn remember(
        &self,
        home: &Path,
        entry: &HistoryEntry,
        history: &mut Vec<HistoryEntry>,
    ) -> io::Result<Option<PathBuf>> {
        match self {
            Self::Local { .. } => persistence::remember(home, entry, history),
            Self::Private => Ok(None),
            #[cfg(unix)]
            Self::Encrypted(db) => {
                let updated = sessions::push_history(history.clone(), entry.clone());
                db.remember(&updated)?;
                *history = updated;
                Ok(None)
            }
        }
    }

    pub(crate) fn save(
        &self,
        home: &Path,
        snapshot: &Snapshot,
        text: &[(PaneId, u64, String)],
    ) -> io::Result<()> {
        match self {
            Self::Local { .. } => sessions::save(&sessions::sessions_path(home), snapshot),
            Self::Private => Ok(()),
            #[cfg(unix)]
            Self::Encrypted(db) => db.save(snapshot, text),
        }
    }

    pub(crate) fn load_text(&self, home: &Path, id: u64) -> Option<String> {
        match self {
            Self::Local { .. } => sessions::load_scrollback(home, id),
            Self::Private => None,
            #[cfg(unix)]
            Self::Encrypted(db) => db.load_text(id).unwrap_or_else(|_| {
                log::warn!("Could not load encrypted scrollback.");
                None
            }),
        }
    }

    pub(crate) fn write_text(
        &self,
        home: &Path,
        seen: &mut HashMap<PaneId, u64>,
        changed: Vec<(PaneId, u64, String)>,
        open: &[u64],
    ) -> io::Result<()> {
        match self {
            Self::Local { .. } => {
                persistence::write_scrollback(home, seen, changed)?;
                sessions::prune_scrollback(home, open);
            }
            Self::Private => {}
            #[cfg(unix)]
            Self::Encrypted(db) => {
                db.write_text(&changed, open)?;
                seen.extend(changed.into_iter().map(|(id, n, _)| (id, n)));
            }
        }
        Ok(())
    }

    pub(crate) fn clean(&self, home: &Path) {
        match self {
            Self::Local { .. } => sessions::mark_clean(home),
            Self::Private => {}
            #[cfg(unix)]
            Self::Encrypted(db) => {
                if db.clean().is_err() {
                    log::warn!("Could not mark the encrypted session clean.");
                }
            }
        }
    }
}
