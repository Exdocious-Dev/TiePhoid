//! Installing Tiephoid on this computer: the program in a folder the user
//! picks, the `.tieproj` file association (double-click a project to open it),
//! menu / desktop shortcuts, and (Windows) an entry in the installed apps list
//! to uninstall it. No installer program: the app's Install dialog (Help >
//! Install Tiephoid...) gathers the choices (a `Plan`, the licence accepted)
//! and `tiephoid --install <plan>` does it.
//!
//! * Windows, for everyone: `C:\Program Files\Tiephoid` by default; needs
//!   administrator rights, so the app asks Windows to run `--install`
//!   elevated (the usual permission prompt). Just for me: no rights needed,
//!   `%LOCALAPPDATA%\Programs\Tiephoid` by default, registered for this user.
//! * Linux: for the current user, no root: `~/.local/bin` by default, a
//!   `.desktop` menu entry, the `application/x-tiephoid-project` file type
//!   and an icon.
//!
//! The install leaves a record beside the program (`tiephoid-install.txt`):
//! what was chosen, so uninstalling undoes exactly that. Settings and data
//! stay in the user's settings folder (%APPDATA%\Tiephoid or ~/.config/tiephoid),
//! or, when chosen, in a Data folder beside the program (a portable install).
//! Where shared offices are and the user's name are part of those settings.

use std::path::{Path, PathBuf};

/// The licence's version: raised when its terms change, so an update shows
/// the user what changed (LICENCE_CHANGES) before they carry on.
pub const LICENCE_VERSION: u32 = 1;

/// What each licence version changed, in a sentence or two (shown on update:
/// only the versions newer than the one the user accepted).
pub const LICENCE_CHANGES: &[(u32, &str)] = &[(
    1,
    "Tiephoid became free and open source: the GNU General Public License version 3 or later, with additional terms that keep Help > About > Support Tiephoid and the support reminder in every copy, mark changed versions as changed, and grant no right to the Tiephoid name or logo. A notice says the authors are not responsible for hardware failures or lost data.",
)];

/// The changes since licence version `from` (the one the user accepted).
pub fn licence_changes_since(from: u32) -> Vec<(u32, &'static str)> {
    LICENCE_CHANGES.iter().filter(|(v, _)| *v > from).copied().collect()
}

/// Where an install can go: a fixed start the user can't change, and the
/// part after it that they choose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// For this user: in their own folder (no administrator rights).
    JustMe,
    /// For everyone (Windows): under Program Files\Exdocious (administrator rights).
    Everyone,
    /// Anywhere the user picks (their own rights decide).
    Custom,
}

impl Place {
    /// The fixed start of the folder (None for Custom: the whole path is theirs).
    pub fn base(self) -> Option<PathBuf> {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        match self {
            Place::JustMe => {
                if cfg!(windows) {
                    env("USERPROFILE")
                } else {
                    env("HOME")
                }
            }
            Place::Everyone => env("ProgramFiles").map(|p| p.join("Exdocious")),
            Place::Custom => None,
        }
    }

    /// The usual part after the base.
    pub fn default_rest(self) -> &'static str {
        match self {
            Place::JustMe if cfg!(windows) => r"AppData\Local\Programs\Exdocious\Tiephoid",
            Place::JustMe => ".local/share/exdocious/tiephoid",
            Place::Everyone => "Tiephoid",
            Place::Custom => "",
        }
    }
}

/// The folder for `place`: its base and the user's part, which must stay
/// inside the base (no "..", no drive or root of its own).
pub fn place_dir(place: Place, rest: &str) -> Result<PathBuf, String> {
    let rest = rest.trim();
    if place == Place::Custom {
        let p = PathBuf::from(rest);
        if rest.is_empty() || !p.is_absolute() {
            return Err("Type the whole folder (e.g. D:\\Apps\\Tiephoid)".into());
        }
        return Ok(p);
    }
    let base = place.base().ok_or("no base folder")?;
    let r = Path::new(rest);
    if rest.is_empty() {
        return Err("Name a folder for it".into());
    }
    if r.is_absolute() || r.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err("Only a folder inside the one shown (no .., drive or leading slash)".into());
    }
    if rest.chars().any(|c| "<>:\"|?*".contains(c) || c.is_control()) {
        return Err("A folder name can't contain < > : \" | ? *".into());
    }
    Ok(base.join(r))
}

/// "1.2.3" as numbers, for comparing versions.
pub fn version_key(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim().split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// An installed Tiephoid found on this computer.
#[derive(Clone, Debug)]
pub struct Installed {
    pub plan: Plan,
    pub version: String,
    /// The licence version accepted for it (0: none recorded: the full licence is shown).
    pub licence: u32,
}

/// A copy of Tiephoid on this computer: one the system lists as installed,
/// or one left in one of the usual folders.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub dir: PathBuf,
    /// For everyone (Program Files, the machine's installed apps list).
    pub everyone: bool,
    /// Listed in the installed apps (its registration may be all that is left).
    pub registered: bool,
    /// Its program is there.
    pub has_exe: bool,
    /// The version the installed apps list gives for it.
    pub listed_version: Option<String>,
}

/// Every copy of Tiephoid found: where the installed apps list (for everyone,
/// then for this user) points, and the usual folders (also the older ones).
pub fn find_copies() -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let mut add = |dir: PathBuf, everyone: bool, registered: bool, version: Option<String>| {
        let key = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
        if let Some(c) = out.iter_mut().find(|c| key(&c.dir) == key(&dir)) {
            c.registered |= registered;
            c.everyone |= everyone;
            if c.listed_version.is_none() {
                c.listed_version = version;
            }
            return;
        }
        let has_exe = dir.join(exe_name()).is_file();
        let leftovers = has_exe || dir.join(RECORD).is_file() || dir.join(format!("{}.prev", exe_name())).is_file();
        if registered || leftovers {
            out.push(Found { dir, everyone, registered, has_exe, listed_version: version });
        }
    };
    for (everyone, dir, version) in registered_locations() {
        add(dir, everyone, true, version);
    }
    for (everyone, dir) in usual_folders() {
        add(dir, everyone, false, None);
    }
    out
}

/// Where Tiephoid has been installed by default (now and before).
fn usual_folders() -> Vec<(bool, PathBuf)> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut v = Vec::new();
    if let Some(d) = Plan::default_dir(true).filter(|_| cfg!(windows)) {
        v.push((true, d));
    }
    if let Some(d) = Plan::default_dir(false) {
        v.push((false, d));
    }
    if cfg!(windows) {
        if let Some(p) = env("ProgramFiles") {
            v.push((true, p.join("Tiephoid")));
        }
        if let Some(p) = env("LOCALAPPDATA") {
            v.push((false, p.join("Programs").join("Tiephoid")));
        }
    }
    v
}

/// The installed copy among `copies`: one whose program is there, the one
/// for everyone first.
pub fn pick_installed(copies: &[Found]) -> Option<&Found> {
    copies.iter().filter(|c| c.has_exe && (c.registered || c.dir.join(RECORD).is_file())).max_by_key(|c| (c.everyone, c.registered))
}

/// The installed Tiephoid, if there is one (see `pick_installed`), and the
/// record beside it.
pub fn find_installed() -> Option<Installed> {
    let copies = find_copies();
    let c = pick_installed(&copies)?;
    let dir = c.dir.clone();
    let text = std::fs::read_to_string(dir.join(RECORD)).ok();
    let field = |k: &str| text.as_deref().and_then(|t| t.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string()));
    let plan = field("plan=").and_then(|a| Plan::from_arg(&a)).unwrap_or_else(|| {
        let mut p = Plan::new(c.everyone);
        p.dir = dir.clone();
        p
    });
    let version = field("version=").or_else(|| c.listed_version.clone()).unwrap_or_else(|| "0.0.0".into());
    let licence = field("licence_version=").and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(Installed { plan, version, licence })
}

/// (for everyone, folder, version) of each installed apps entry.
#[cfg(windows)]
fn registered_locations() -> Vec<(bool, PathBuf, Option<String>)> {
    [true, false]
        .into_iter()
        .filter_map(|everyone| win::read_uninstall_in(everyone, "InstallLocation").map(|d| (everyone, PathBuf::from(d), win::read_uninstall_in(everyone, "DisplayVersion"))))
        .collect()
}
#[cfg(not(windows))]
fn registered_locations() -> Vec<(bool, PathBuf, Option<String>)> {
    installed_location().map(|d| (false, d, None)).into_iter().collect()
}

#[cfg(not(windows))]
fn installed_location() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share"));
    let entry = std::fs::read_to_string(data.join("applications/tiephoid.desktop")).ok()?;
    let exec = entry.lines().find_map(|l| l.strip_prefix("Exec="))?;
    let exe = exec.trim().strip_prefix('"').and_then(|e| e.split('"').next()).unwrap_or(exec.split_whitespace().next()?);
    Path::new(exe).parent().map(Path::to_path_buf)
}

/// What an install does (chosen in the Install dialog).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The folder the program goes in.
    pub dir: PathBuf,
    /// Windows: for everyone on the PC (administrator rights) or just this user.
    pub everyone: bool,
    /// Settings and data in a Data folder beside the program (portable).
    pub data_beside: bool,
    pub start_menu: bool,
    pub desktop: bool,
    /// `.tieproj` projects open in Tiephoid.
    pub associate: bool,
}

/// The record an install leaves beside the program.
const RECORD: &str = "tiephoid-install.txt";

impl Plan {
    /// The usual folder for everyone / just this user.
    pub fn default_dir(everyone: bool) -> Option<PathBuf> {
        let place = if everyone && cfg!(windows) { Place::Everyone } else { Place::JustMe };
        place_dir(place, place.default_rest()).ok()
    }

    pub fn new(everyone: bool) -> Plan {
        let everyone = everyone && cfg!(windows);
        Plan { dir: Plan::default_dir(everyone).unwrap_or_default(), everyone, data_beside: false, start_menu: true, desktop: false, associate: true }
    }

    /// As one command-line argument (key=value;...; the folder last).
    pub fn to_arg(&self) -> String {
        let b = |v: bool| if v { "1" } else { "0" };
        format!("everyone={};data={};menu={};desktop={};assoc={};dir={}", b(self.everyone), b(self.data_beside), b(self.start_menu), b(self.desktop), b(self.associate), self.dir.display())
    }

    pub fn from_arg(a: &str) -> Option<Plan> {
        let (head, dir) = a.split_once(";dir=")?;
        let mut p = Plan::new(false);
        p.dir = PathBuf::from(dir);
        for kv in head.split(';') {
            let (k, v) = kv.split_once('=')?;
            let on = v == "1";
            match k {
                "everyone" => p.everyone = on && cfg!(windows),
                "data" => p.data_beside = on,
                "menu" => p.start_menu = on,
                "desktop" => p.desktop = on,
                "assoc" => p.associate = on,
                _ => {}
            }
        }
        (!p.dir.as_os_str().is_empty()).then_some(p)
    }
}

/// The install this running program belongs to: its record, beside it.
pub fn current() -> Option<Plan> {
    let exe = std::env::current_exe().ok()?;
    let text = std::fs::read_to_string(exe.parent()?.join(RECORD)).ok()?;
    text.lines().find_map(|l| l.strip_prefix("plan=")).and_then(Plan::from_arg)
}

/// Run from where it is (e.g. a flash drive) with its settings beside it:
/// this file beside the program says so.
const PORTABLE: &str = "tiephoid-portable.txt";

/// Settings and data beside the program: an install that chose it, or a copy
/// run from where it is (a flash drive). Where they live, then.
#[cfg_attr(test, allow(dead_code))] // (settings use it; tests keep theirs in a temp folder)
pub fn data_beside() -> Option<PathBuf> {
    if let Some(p) = current().filter(|p| p.data_beside) {
        return Some(p.dir.join("Data"));
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    dir.join(PORTABLE).is_file().then(|| dir.join("Data"))
}

/// Run as it is from its own folder, its settings and data in a Data folder
/// beside it (carried over from the user's settings folder the first time).
pub fn run_here_portable() -> Result<PathBuf, String> {
    let dir = std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("no folder")?.to_path_buf();
    let data = dir.join("Data");
    carry_settings(&data)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    crate::app::safe_write::write_atomic(
        dir.join(PORTABLE),
        format!("tiephoid-portable	version=1
Settings and data are kept in the Data folder beside the program.
licence=GPL-3.0-or-later with NOTICE.md (accepted)
since={secs}
"),
    )
    .map_err(|e| format!("{}: {e} (is the drive read-only?)", dir.display()))?;
    Ok(data)
}

/// The user's settings so far copied into `data` (a portable copy starts as
/// they were); nothing is overwritten.
fn carry_settings(data: &Path) -> Result<(), String> {
    std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    if let Some(old) = crate::app::prefs::config_dir().filter(|o| o != data) {
        for name in [crate::app::prefs::PREFS_FILE, crate::app::prefs::OLD_PREFS_FILE, "workspaces.cfg", "dock.cfg"] {
            let (a, b) = (old.join(name), data.join(name));
            if a.is_file() && !b.exists() {
                let _ = std::fs::copy(&a, &b); // settings start fresh if one can't be copied
            }
        }
    }
    Ok(())
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "tiephoid.exe"
    } else {
        "tiephoid"
    }
}

/// Is this running copy an installed one? (Its install record beside it; or,
/// for installs made before there was a record, the old fixed place.)
pub fn is_installed() -> bool {
    if current().is_some() {
        return true;
    }
    let old = if cfg!(windows) { std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Tiephoid")) } else { std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("bin")) };
    let (Ok(me), Some(inst)) = (std::env::current_exe(), old.map(|d| d.join(exe_name()))) else { return false };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    inst.exists() && canon(&me) == canon(&inst)
}

/// How an install asked from the app went.
pub enum Asked {
    Done(Result<String, String>),
    /// Running with administrator rights (the Windows prompt): its outcome
    /// will be written to this file (no message box to click).
    Waiting(PathBuf),
}

/// From the app: install as `plan` says (for everyone, Windows asks for
/// administrator rights first and the outcome comes back in a file; else it
/// is done at once).
/// Install `plan`, first removing the install `old` (a clean reinstall),
/// moving its Data folder along when `migrate`. One administrator prompt
/// covers both when either is for everyone.
pub fn request_replace(plan: &Plan, old: Option<&Plan>, migrate: bool) -> Asked {
    #[cfg(windows)]
    if plan.everyone || old.is_some_and(|o| o.everyone) {
        // This user's own copies and registration, from here (the copy with
        // administrator rights may run as another account).
        if plan.everyone {
            let mine: Vec<Found> = find_copies().into_iter().filter(|c| !c.everyone).collect();
            gather(plan, &mine, true);
        }
        let out = std::env::temp_dir().join(format!("tiephoid-install-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let mut args = format!("--install \"{}\" --result \"{}\"", plan.to_arg(), out.display());
        if let Some(o) = old {
            args += &format!(" --replace \"{}\"", o.to_arg());
            if migrate {
                args += " --migrate";
            }
        }
        return match win::run_elevated(&args) {
            Ok(()) => Asked::Waiting(out),
            Err(e) => Asked::Done(Err(e)),
        };
    }
    Asked::Done(install_replacing(plan, old, migrate))
}

/// A clean reinstall: the old install's registration, shortcuts, program and
/// record go (its Data folder moved to the new place when `migrate`), then
/// `plan` is installed.
pub fn install_replacing(plan: &Plan, old: Option<&Plan>, migrate: bool) -> Result<String, String> {
    // Every other copy goes first (one Tiephoid, in one place).
    // (The one being replaced is handled below, its Data folder as asked.)
    let others: Vec<Found> = find_copies().into_iter().filter(|c| old.is_none_or(|o| o.dir != c.dir)).collect();
    let gathered = gather(plan, &others, true);
    let mut moved = String::new();
    if let Some(o) = old {
        let data = o.dir.join("Data");
        if migrate && o.data_beside && data.is_dir() && o.dir != plan.dir {
            let to = if plan.data_beside { plan.dir.join("Data") } else { user_settings_dir().ok_or("no settings folder")? };
            copy_tree(&data, &to).map_err(|e| format!("moving the settings and data to {}: {e}", to.display()))?;
            let _ = std::fs::remove_dir_all(&data); // copied: the old copy goes (left if it can't be removed)
            moved = format!("\nThe settings and data were moved to {}.", to.display());
        }
        #[cfg(windows)]
        win::unregister(o)?;
        #[cfg(not(windows))]
        unix::unregister()?;
        if o.dir != plan.dir {
            let _ = std::fs::remove_file(o.dir.join(RECORD));
            let exe = o.dir.join(exe_name());
            if std::fs::remove_file(&exe).is_err() {
                #[cfg(windows)]
                win::delete_on_reboot(&exe);
            }
            let _ = std::fs::remove_dir(&o.dir); // only when empty (a Data folder left behind stays)
        }
    }
    install(plan).map(|m| m + &moved + &gathered)
}

/// Brings Tiephoid together in `plan`'s folder: every other copy in `copies`
/// is removed (its installed apps entry, file types and shortcuts when
/// `registry`, its program, a left-behind older program and its record; the
/// folder when that leaves it empty), its Data folder moved to where `plan`
/// keeps settings. Copies for everyone are only touched by an install for
/// everyone (it has the rights). What was done, for the message.
pub fn gather(plan: &Plan, copies: &[Found], registry: bool) -> String {
    let key = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let mut done = Vec::new();
    // This user's own registration goes when installing for everyone (it
    // would win over the machine's), even when its folder is gone.
    #[cfg(windows)]
    if registry && plan.everyone {
        win::unregister_keys(false);
        let (menu, desk) = win::shortcut_dirs(false);
        for (d, on) in [(menu, plan.start_menu), (desk, plan.desktop)] {
            if let (Some(d), true) = (d, on) {
                let _ = std::fs::remove_file(d.join("Tiephoid.lnk"));
            }
        }
    }
    for c in copies.iter().filter(|c| key(&c.dir) != key(&plan.dir)) {
        if c.everyone && !plan.everyone {
            continue;
        }
        if registry && c.registered {
            #[cfg(windows)]
            {
                let mut p = Plan::new(c.everyone);
                p.dir = c.dir.clone();
                // (Its keys go; an install for the same people writes them again after.)
                let _ = win::unregister(&p);
            }
        }
        let data = c.dir.join("Data");
        if data.is_dir() {
            let to = if plan.data_beside { Some(plan.dir.join("Data")) } else { user_settings_dir() };
            if let Some(to) = to {
                if copy_tree(&data, &to).is_ok() {
                    let _ = std::fs::remove_dir_all(&data);
                }
            }
        }
        for f in [exe_name().to_string(), format!("{}.prev", exe_name()), RECORD.to_string(), PORTABLE.to_string()] {
            let p = c.dir.join(&f);
            if p.exists() && std::fs::remove_file(&p).is_err() {
                #[cfg(windows)]
                if plan.everyone {
                    win::delete_on_reboot(&p);
                }
            }
        }
        let _ = std::fs::remove_dir(&c.dir);
        done.push(c.dir.display().to_string());
    }
    // A left-behind older program in the folder itself.
    let _ = std::fs::remove_file(plan.dir.join(format!("{}.prev", exe_name())));
    if done.is_empty() {
        String::new()
    } else {
        format!("\nOther copies were removed (one Tiephoid, in one place): {}.", done.join("; "))
    }
}

/// The usual settings folder (not a portable one).
fn user_settings_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Tiephoid"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))).map(|d| d.join("tiephoid"))
    }
}

/// Copies the folder `from` into `to` (made if needed), files already there kept.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let (a, b) = (e.path(), to.join(e.file_name()));
        if a.is_dir() {
            copy_tree(&a, &b)?;
        } else if !b.exists() {
            std::fs::copy(&a, &b)?;
        }
    }
    Ok(())
}

/// The outcome an elevated install wrote (None while it is still running).
pub fn read_result(file: &Path) -> Option<Result<String, String>> {
    let t = std::fs::read_to_string(file).ok()?;
    let (head, msg) = t.split_once('\n').unwrap_or((t.as_str(), ""));
    let r = if head.trim() == "ok" { Ok(msg.to_string()) } else { Err(msg.to_string()) };
    let _ = std::fs::remove_file(file);
    Some(r)
}

/// From the app: uninstall (an install for everyone asks for administrator rights).
pub fn request_uninstall() -> Result<String, String> {
    #[cfg(windows)]
    if current().is_none_or(|p| p.everyone) {
        win::run_elevated("--uninstall")?;
        return Ok("Uninstalling Tiephoid - answer the Windows prompt to continue".into());
    }
    uninstall()
}

/// The program and its record put in `plan.dir` (the part of an install that
/// is only files: no registration). Settings carried over for a portable one.
fn install_files(plan: &Plan, me: &Path) -> Result<PathBuf, String> {
    let dir = &plan.dir;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let exe = dir.join(exe_name());
    let same = std::fs::canonicalize(me).ok() == std::fs::canonicalize(&exe).ok();
    if !same {
        std::fs::copy(me, &exe).map_err(|e| format!("copying to {}: {e}", exe.display()))?;
    }
    // The speech models folder; under Program Files only the installing user (and
    // administrators) may use it, so they can add versions without administrator rights.
    let models = models_dir_beside(dir);
    let everyone = Place::Everyone.base().is_some_and(|b| dir.starts_with(b));
    if everyone {
        set_up_models(&models, None)?;
    } else {
        std::fs::create_dir_all(&models).map_err(|e| format!("{}: {e}", models.display()))?;
    }
    if plan.data_beside {
        // The user's settings so far come along (a portable install starts as they were).
        carry_settings(&dir.join("Data"))?;
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let record = format!(
        "tiephoid-install\tversion=1\nplan={}\nversion={}\nlicence=GPL-3.0-or-later with NOTICE.md (accepted when installing)\nlicence_version={LICENCE_VERSION}\ninstalled={secs}\n",
        plan.to_arg(),
        env!("CARGO_PKG_VERSION")
    );
    crate::app::safe_write::write_atomic(dir.join(RECORD), record).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(exe)
}

/// `--install <plan>`: copy the program, register the file type, shortcuts
/// and (Windows) the installed apps entry, as the plan says.
pub fn install(plan: &Plan) -> Result<String, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = install_files(plan, &me)?;
    #[cfg(windows)]
    win::register(&exe, plan)?;
    #[cfg(not(windows))]
    unix::register(&exe, plan)?;
    let mut msg = format!("Tiephoid is installed in {}.", plan.dir.display());
    if plan.associate {
        msg += "\n.tieproj projects now open in Tiephoid.";
    }
    if plan.data_beside {
        msg += "\nIts settings and data are kept beside it (Data folder).";
    }
    Ok(msg)
}

/// `--uninstall`: undo what the install did (its record says what): the
/// registration, shortcuts and program. Settings, data and projects are kept.
pub fn uninstall() -> Result<String, String> {
    let plan = current().unwrap_or_else(|| Plan::new(true));
    #[cfg(windows)]
    win::unregister(&plan)?;
    #[cfg(not(windows))]
    unix::unregister()?;
    let exe = plan.dir.join(exe_name());
    let _ = std::fs::remove_file(plan.dir.join(RECORD));
    // A running program file can't be deleted on Windows. For everyone: removed
    // at the next restart (needs the administrator rights it was run with). Just
    // for me: a moment after this program has closed (the system's command
    // shell waits two seconds, then deletes it and its folder when empty).
    if std::fs::remove_file(&exe).is_err() {
        #[cfg(windows)]
        if plan.everyone {
            win::delete_on_reboot(&exe);
        } else {
            use std::os::windows::process::CommandExt;
            let script = format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"", exe.display(), plan.dir.display());
            // (Passed as it is: the shell reads its own quotes.)
            let _ = std::process::Command::new("cmd").arg("/c").raw_arg(&script).creation_flags(0x0800_0000 /* CREATE_NO_WINDOW */).spawn(); // left behind if it can't run: harmless
        }
    }
    // The folder goes when empty (a portable install's Data folder stays).
    #[cfg(windows)]
    if std::fs::remove_dir(&plan.dir).is_err() && !plan.data_beside {
        win::delete_on_reboot(&plan.dir);
    }
    #[cfg(not(windows))]
    let _ = std::fs::remove_dir(&plan.dir);
    Ok("Tiephoid is uninstalled. Your settings and projects were kept.".into())
}

/// Tiephoid's file types and their icons: (extension, type name, what it
/// is, picture). Projects open in Tiephoid; the others are shown with
/// their own icon (they are opened from inside Tiephoid).
const FILE_TYPES: [(&str, &str, &str, crate::icon::FileArt); 11] = {
    use crate::icon::FileArt::*;
    [
        ("tieproj", "project", "Tiephoid Project", Project),
        ("tietemplate", "template", "Tiephoid Template", Template),
        ("tielib", "library", "Tiephoid Library", Library),
        ("tielibl", "library", "Tiephoid Library", Library),
        ("tieoff", "office", "Tiephoid Office", Office),
        ("tietitle", "title", "Tiephoid Title", Title),
        ("tiework", "team", "Tiephoid Team File", Team),
        ("tietake", "team", "Tiephoid Team File", Team),
        ("tienotes", "team", "Tiephoid Team File", Team),
        ("tiesave", "team", "Tiephoid Team File", Team),
        ("tiepref", "settings", "Tiephoid Preferences", Settings),
    ]
};

/// The registry / MIME name of a file type ("project" -> "Project").
#[cfg_attr(not(windows), allow(dead_code))]
fn type_title(kind: &str) -> String {
    let mut c = kind.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

/// The speech models folder of the program in `exe_dir` (every model there can be picked).
pub fn models_dir_beside(exe_dir: &Path) -> PathBuf {
    exe_dir.join("models")
}

/// The models folder made, and (Windows) open to the user with the string SID `sid`,
/// Administrators and the system only: their voices stay theirs, and they can add
/// new versions without administrator rights. Run with administrator rights for
/// a folder under Program Files.
pub fn set_up_models(dir: &Path, sid: Option<&str>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(windows)]
    {
        let sid = match sid {
            Some(s) => s.to_string(),
            None => win::current_user_sid().ok_or("could not tell who you are")?,
        };
        win::private_to(dir, &sid)?;
    }
    #[cfg(not(windows))]
    let _ = sid;
    Ok(())
}

/// Ask for administrator rights (the Windows prompt) to set up the models folder for this user.
pub fn request_models_setup() -> Result<(), String> {
    #[cfg(windows)]
    {
        let sid = win::current_user_sid().ok_or("could not tell who you are")?;
        win::run_elevated(&format!("--setup-models {sid}"))
    }
    #[cfg(not(windows))]
    Err("Make the models folder beside the program writable for your user.".into())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    #[allow(clippy::upper_case_acronyms)] // the Windows API's own name
    type HKEY = *mut c_void;
    const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002u32 as usize as HKEY;
    const HKEY_CURRENT_USER: HKEY = 0x8000_0001u32 as usize as HKEY;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(k: HKEY, sub: *const u16, r: u32, class: *const u16, opt: u32, sam: u32, sa: *const c_void, out: *mut HKEY, disp: *mut u32) -> i32;
        fn RegSetValueExW(k: HKEY, name: *const u16, r: u32, ty: u32, data: *const u8, len: u32) -> i32;
        fn RegCloseKey(k: HKEY) -> i32;
        fn RegDeleteTreeW(k: HKEY, sub: *const u16) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(h: *mut c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
        fn SHChangeNotify(event: i32, flags: u32, a: *const c_void, b: *const c_void);
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: *mut c_void, flags: u32) -> i32;
        fn CoCreateInstance(clsid: *const Guid, outer: *mut c_void, ctx: u32, iid: *const Guid, out: *mut *mut c_void) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(p: *mut c_void, access: u32, out: *mut *mut c_void) -> i32;
        fn GetTokenInformation(t: *mut c_void, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, out: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: *const u16, rev: u32, sd: *mut *mut c_void, len: *mut u32) -> i32;
        fn SetFileSecurityW(path: *const u16, info: u32, sd: *mut c_void) -> i32;
    }

    /// The string SID ("S-1-5-21-...") of the user this program runs as.
    pub fn current_user_sid() -> Option<String> {
        const TOKEN_QUERY: u32 = 8;
        const TOKEN_USER: u32 = 1;
        // SAFETY: the token handle and buffers live through the calls; the SID string is freed with LocalFree.
        unsafe {
            let mut t = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
                return None;
            }
            let mut buf = vec![0u64; 64]; // (8-byte aligned, 512 bytes: TOKEN_USER and its SID)
            let mut len = 0u32;
            let ok = GetTokenInformation(t, TOKEN_USER, buf.as_mut_ptr() as *mut c_void, 512, &mut len);
            CloseHandle(t);
            if ok == 0 {
                return None;
            }
            let sid = *(buf.as_ptr() as *const *mut c_void); // TOKEN_USER.User.Sid
            let mut out: *mut u16 = null_mut();
            if ConvertSidToStringSidW(sid, &mut out) == 0 || out.is_null() {
                return None;
            }
            let mut n = 0;
            while *out.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(out, n));
            LocalFree(out as *mut c_void);
            Some(s)
        }
    }

    /// `dir` and what goes in it: full control for `sid`, Administrators and the
    /// system, nobody else (not inherited from Program Files).
    pub fn private_to(dir: &Path, sid: &str) -> Result<(), String> {
        if !sid.starts_with("S-1-") || !sid[4..].chars().all(|c| c.is_ascii_digit() || c == '-') {
            return Err("not a user id".into());
        }
        const DACL: u32 = 4;
        const PROTECTED_DACL: u32 = 0x8000_0000;
        let sddl = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})");
        // SAFETY: the descriptor is made by the system from the string, used, then freed with LocalFree.
        unsafe {
            let mut sd = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(w(&sddl).as_ptr(), 1, &mut sd, null_mut()) == 0 {
                return Err("could not make the folder's permissions".into());
            }
            let ok = SetFileSecurityW(wp(dir).as_ptr(), DACL | PROTECTED_DACL, sd);
            LocalFree(sd);
            if ok == 0 {
                return Err(format!("could not set who may use {} (administrator rights needed)", dir.display()));
            }
        }
        Ok(())
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn wp(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Run this program again with administrator rights (the Windows prompt).
    pub fn run_elevated(arg: &str) -> Result<(), String> {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        let r = unsafe { ShellExecuteW(null_mut(), w("runas").as_ptr(), wp(&me).as_ptr(), w(arg).as_ptr(), null_mut(), 1) };
        if r <= 32 {
            return Err("Windows did not start the installer (permission refused?)".into());
        }
        Ok(())
    }

    fn set(root: HKEY, key: &str, name: Option<&str>, value: &str) -> Result<(), String> {
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        unsafe {
            let mut k: HKEY = null_mut();
            let r = RegCreateKeyExW(root, w(key).as_ptr(), 0, null_mut(), 0, KEY_WRITE, null_mut(), &mut k, null_mut());
            if r != 0 {
                return Err(format!("registry {key}: error {r} (administrator rights needed)"));
            }
            let v = w(value);
            let n = name.map(w);
            let r = RegSetValueExW(k, n.as_ref().map_or(null_mut(), |n| n.as_ptr()), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
            RegCloseKey(k);
            if r != 0 {
                return Err(format!("registry {key}: error {r}"));
            }
        }
        Ok(())
    }

    /// Start menu and desktop folders, for everyone or for this user.
    pub fn shortcut_dirs(everyone: bool) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
        let env = |k: &str| std::env::var_os(k).map(std::path::PathBuf::from);
        if everyone {
            (env("ProgramData").map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs")), env("PUBLIC").map(|p| p.join("Desktop")))
        } else {
            (env("APPDATA").map(|p| p.join(r"Microsoft\Windows\Start Menu\Programs")), env("USERPROFILE").map(|p| p.join("Desktop")))
        }
    }

    pub fn register(exe: &Path, plan: &super::Plan) -> Result<(), String> {
        let e = exe.display().to_string();
        let root = if plan.everyone { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        // File types, each with its own icon (a resource number in the .exe);
        // projects open in Tiephoid.
        if plan.associate {
            // Installed for everyone: this user's own entries from an earlier
            // install for one would win over these (an old icon), so they go.
            if plan.everyone {
                for (ext, kind, _, _) in super::FILE_TYPES {
                    // SAFETY: the key names are NUL-terminated wide strings alive through the call.
                    unsafe {
                        RegDeleteTreeW(HKEY_CURRENT_USER, w(&format!(r"Software\Classes\.{ext}")).as_ptr());
                        RegDeleteTreeW(HKEY_CURRENT_USER, w(&format!(r"Software\Classes\Tiephoid.{}", super::type_title(kind))).as_ptr());
                    }
                }
            }
            for (ext, kind, name, art) in super::FILE_TYPES {
                let id = format!("Tiephoid.{}", super::type_title(kind));
                set(root, &format!(r"Software\Classes\.{ext}"), None, &id)?;
                set(root, &format!(r"Software\Classes\.{ext}"), Some("Content Type"), &format!("application/x-tiephoid-{kind}"))?;
                set(root, &format!(r"Software\Classes\{id}"), None, name)?;
                set(root, &format!(r"Software\Classes\{id}\DefaultIcon"), None, &format!("\"{e}\",-{}", art.resource()))?;
                if kind == "project" {
                    set(root, &format!(r"Software\Classes\{id}\shell\open\command"), None, &format!("\"{e}\" \"%1\""))?;
                }
            }
        }
        set(root, r"Software\Classes\Applications\tiephoid.exe\shell\open\command", None, &format!("\"{e}\" \"%1\""))?;
        set(root, r"Software\Classes\Applications\tiephoid.exe", Some("FriendlyAppName"), "Tiephoid")?;
        // Installed apps list (uninstall)
        let u = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiephoid";
        set(root, u, Some("DisplayName"), "Tiephoid")?;
        set(root, u, Some("DisplayIcon"), &format!("\"{e}\",0"))?;
        set(root, u, Some("DisplayVersion"), env!("CARGO_PKG_VERSION"))?;
        set(root, u, Some("Publisher"), "Tiephoid")?;
        set(root, u, Some("InstallLocation"), &exe.parent().map(|p| p.display().to_string()).unwrap_or_default())?;
        set(root, u, Some("UninstallString"), &format!("\"{e}\" --uninstall"))?;
        // Start menu and desktop shortcuts (a missing one doesn't stop Tiephoid working).
        let (menu, desk) = shortcut_dirs(plan.everyone);
        if let Some(d) = menu.filter(|_| plan.start_menu) {
            let _ = shortcut(exe, &d.join("Tiephoid.lnk"));
        }
        if let Some(d) = desk.filter(|_| plan.desktop) {
            let _ = shortcut(exe, &d.join("Tiephoid.lnk"));
        }
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        unsafe { SHChangeNotify(0x0800_0000 /* SHCNE_ASSOCCHANGED */, 0, std::ptr::null(), std::ptr::null()) };
        Ok(())
    }

    pub fn unregister(plan: &super::Plan) -> Result<(), String> {
        unregister_keys(plan.everyone);
        let (menu, desk) = shortcut_dirs(plan.everyone);
        for d in [menu, desk].into_iter().flatten() {
            let _ = std::fs::remove_file(d.join("Tiephoid.lnk"));
        }
        Ok(())
    }

    /// The file types, the app entry and the installed apps entry, for
    /// everyone or for this user.
    pub fn unregister_keys(everyone: bool) {
        let root = if everyone { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        unsafe {
            for (ext, kind, _, _) in super::FILE_TYPES {
                RegDeleteTreeW(root, w(&format!(r"Software\Classes\.{ext}")).as_ptr());
                RegDeleteTreeW(root, w(&format!(r"Software\Classes\Tiephoid.{}", super::type_title(kind))).as_ptr());
            }
            for k in [r"Software\Classes\Applications\tiephoid.exe", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiephoid"] {
                RegDeleteTreeW(root, w(k).as_ptr());
            }
            SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null());
        }
    }

    /// A value of the installed apps entry for everyone or for this user.
    pub fn read_uninstall_in(everyone: bool, name: &str) -> Option<String> {
        read_uninstall_roots(&[if everyone { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }], name)
    }

    fn read_uninstall_roots(roots: &[HKEY], name: &str) -> Option<String> {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegGetValueW(k: HKEY, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
        }
        let key = w(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiephoid");
        let val = w(name);
        for &root in roots {
            let mut buf = vec![0u16; 1024];
            let mut len = (buf.len() * 2) as u32;
            // SAFETY: a buffer of `len` bytes; RRF_RT_REG_SZ (2) nul-terminates it.
            let r = unsafe { RegGetValueW(root, key.as_ptr(), val.as_ptr(), 2, null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len) };
            if r == 0 {
                let n = (len as usize / 2).saturating_sub(1).min(buf.len());
                let s = String::from_utf16_lossy(&buf[..n]);
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }

    pub fn delete_on_reboot(p: &Path) {
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        unsafe {
            MoveFileExW(wp(p).as_ptr(), null_mut(), 4 /* MOVEFILE_DELAY_UNTIL_REBOOT */);
        }
    }

    /// A .lnk shortcut through the shell's IShellLinkW / IPersistFile.
    fn shortcut(target: &Path, lnk: &Path) -> Result<(), String> {
        const CLSID_SHELL_LINK: Guid = Guid(0x0002_1401, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        const IID_ISHELL_LINK_W: Guid = Guid(0x0002_14F9, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        const IID_IPERSIST_FILE: Guid = Guid(0x0000_010B, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
        // SAFETY: Win32 path/registry buffers are sized for the call and stay alive through it.
        unsafe {
            CoInitializeEx(null_mut(), 2 /* COINIT_APARTMENTTHREADED */);
            let mut link: *mut c_void = null_mut();
            if CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), 1 /* CLSCTX_INPROC_SERVER */, &IID_ISHELL_LINK_W, &mut link) < 0 {
                return Err("shell link unavailable".into());
            }
            let vt = *(link as *const *const usize);
            let call = |idx: usize| *vt.add(idx);
            let set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute(call(20));
            let set_desc: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 = std::mem::transmute(call(7));
            let set_icon: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(call(17));
            let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = std::mem::transmute(call(0));
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(call(2));
            set_path(link, wp(target).as_ptr());
            set_desc(link, w("Tiephoid video editor").as_ptr());
            set_icon(link, wp(target).as_ptr(), 0);
            let mut pf: *mut c_void = null_mut();
            let mut ok = false;
            if qi(link, &IID_IPERSIST_FILE, &mut pf) >= 0 {
                let pvt = *(pf as *const *const usize);
                let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(*pvt.add(6));
                let prel: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*pvt.add(2));
                ok = save(pf, wp(lnk).as_ptr(), 1) >= 0;
                prel(pf);
            }
            release(link);
            if ok {
                Ok(())
            } else {
                Err("could not save the shortcut".into())
            }
        }
    }
}

#[cfg(not(windows))]
mod unix {
    use std::path::{Path, PathBuf};

    /// The shared-mime-info entry: one MIME type per kind of file, with its globs.
    pub(super) fn mime_xml() -> String {
        let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n");
        let mut kinds: Vec<&str> = super::FILE_TYPES.iter().map(|t| t.1).collect();
        kinds.dedup();
        for kind in kinds {
            let name = super::FILE_TYPES.iter().find(|t| t.1 == kind).map_or("", |t| t.2);
            x += &format!("  <mime-type type=\"application/x-tiephoid-{kind}\">\n    <comment>{name}</comment>\n    <icon name=\"application-x-tiephoid-{kind}\"/>\n");
            for (ext, _, _, _) in super::FILE_TYPES.iter().filter(|t| t.1 == kind) {
                x += &format!("    <glob pattern=\"*.{ext}\"/>\n");
            }
            x += "  </mime-type>\n";
        }
        x + "</mime-info>\n"
    }

    fn data_home() -> Option<PathBuf> {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
    }

    pub fn register(exe: &Path, plan: &super::Plan) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let _ = plan; // (an installed copy always opens .tieproj projects: the menu entry carries the file type)
        let _ = std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755));
        let data = data_home().ok_or("no home folder")?;
        let w = |p: PathBuf, text: &[u8]| -> Result<(), String> {
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
        };
        w(
            data.join("applications/tiephoid.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Tiephoid\nComment=Video editor\nExec=\"{}\" %f\nIcon=tiephoid\nTerminal=false\nCategories=AudioVideo;Video;AudioVideoEditing;\nMimeType=application/x-tiephoid-project;\n",
                exe.display()
            )
            .as_bytes(),
        )?;
        w(data.join("mime/packages/tiephoid.xml"), mime_xml().as_bytes())?;
        w(data.join("icons/hicolor/256x256/apps/tiephoid.png"), &super::png(&crate::icon::icon_pixels(256), 256))?;
        // Each file type's icon (named as its MIME type with "-" for "/").
        for (_, kind, _, art) in super::FILE_TYPES {
            w(data.join(format!("icons/hicolor/256x256/mimetypes/application-x-tiephoid-{kind}.png")), &super::png(&crate::icon::file_icon_pixels(art, 256), 256))?;
        }
        // Refresh the desktop's caches when the tools are there (no error if not).
        // Desktop integration tools: optional, absent on some systems.
        let _ = std::process::Command::new("update-mime-database").arg(data.join("mime")).status();
        let _ = std::process::Command::new("update-desktop-database").arg(data.join("applications")).status();
        let _ = std::process::Command::new("xdg-mime").args(["default", "tiephoid.desktop", "application/x-tiephoid-project"]).status();
        Ok(())
    }

    pub fn unregister() -> Result<(), String> {
        if let Some(data) = data_home() {
            for f in ["applications/tiephoid.desktop", "mime/packages/tiephoid.xml", "icons/hicolor/256x256/apps/tiephoid.png"] {
                let _ = std::fs::remove_file(data.join(f));
            }
            for (_, kind, _, _) in super::FILE_TYPES {
                let _ = std::fs::remove_file(data.join(format!("icons/hicolor/256x256/mimetypes/application-x-tiephoid-{kind}.png")));
            }
            let _ = std::process::Command::new("update-mime-database").arg(data.join("mime")).status();
        }
        Ok(())
    }
}

/// A minimal PNG (stored, uncompressed deflate) of ARGB pixels.
#[cfg(any(test, not(windows)))]
fn png(px: &[u32], n: usize) -> Vec<u8> {
    png_rect(px, n, n)
}

/// A minimal PNG of a w x h ARGB picture.
#[cfg(any(test, not(windows)))]
pub(crate) fn png_rect(px: &[u32], w: usize, h: usize) -> Vec<u8> {
    let n = w;
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut raw = Vec::with_capacity(h * (n * 4 + 1));
    for y in 0..h {
        raw.push(0);
        for x in 0..n {
            let p = px[y * n + x];
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]);
        }
    }
    // zlib: stored blocks of up to 65535 bytes, then adler32.
    let mut z = vec![0x78, 0x01];
    for (i, chunk) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        let len = chunk.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |ty: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = ty.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn png_header_and_size() {
        let px = vec![0xFF00_FF00u32; 16 * 16];
        let p = super::png(&px, 16);
        assert_eq!(&p[1..4], b"PNG");
        assert!(p.len() > 16 * 16 * 4);
    }

    /// Every file type once, each kind with one name and picture, every
    /// picture an icon the .exe holds (groups 2 to 1 + the number of pictures).
    #[test]
    fn file_types_are_consistent() {
        let t = super::FILE_TYPES;
        for (i, a) in t.iter().enumerate() {
            assert!(t[..i].iter().all(|b| b.0 != a.0), "{} twice", a.0);
            assert!(t.iter().filter(|b| b.1 == a.1).all(|b| b.2 == a.2 && b.3 == a.3), "{} differs within its kind", a.1);
            assert!((2..=1 + crate::icon::FILE_ARTS.len() as u16).contains(&a.3.resource()));
        }
        assert_eq!(t[0].0, crate::app::editor::project::EXTENSION);
        assert_eq!(super::type_title("project"), "Project");
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    /// The folder stays inside its fixed start; versions compare as numbers.
    #[test]
    fn places_stay_inside_their_base() {
        let me = Place::JustMe.base().unwrap();
        assert_eq!(place_dir(Place::JustMe, "Apps/Tiephoid").unwrap(), me.join("Apps/Tiephoid"));
        for bad in ["", "..", "../Other", "a/../../b", "/root", "C:\\x", "x:y"] {
            assert!(place_dir(Place::JustMe, bad).is_err(), "{bad}");
        }
        assert!(place_dir(Place::Custom, "relative").is_err());
        assert!(version_key("0.1.10") > version_key("0.1.9"));
        assert!(version_key("0.2.0") > version_key("0.1.99"));
        assert_eq!(licence_changes_since(0).len(), LICENCE_CHANGES.len());
        assert!(licence_changes_since(LICENCE_VERSION).is_empty());
    }

    /// A clean reinstall into a new folder moves the old install's Data folder
    /// there (files and folders inside it), and the old copy goes.
    #[test]
    fn data_moves_with_a_clean_reinstall() {
        let d = std::env::temp_dir().join(format!("tiephoid-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let old = d.join("old").join("Data");
        std::fs::create_dir_all(old.join("sounds")).unwrap();
        std::fs::write(old.join("preferences.cfg"), "theme=neon_light").unwrap();
        std::fs::write(old.join("sounds").join("ding.wav"), "x").unwrap();
        let to = d.join("new").join("Data");
        copy_tree(&old, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("preferences.cfg")).unwrap(), "theme=neon_light");
        assert!(to.join("sounds").join("ding.wav").is_file());
        // Files already in the new place are kept.
        std::fs::write(old.join("preferences.cfg"), "changed").unwrap();
        copy_tree(&old, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("preferences.cfg")).unwrap(), "theme=neon_light");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The installed copy is one with its program: the one for everyone first; a
    /// registration whose folder only holds an older program left behind isn't it.
    #[test]
    fn the_installed_copy_is_the_one_with_its_program() {
        let f = |dir: &str, everyone, registered, has_exe| Found { dir: PathBuf::from(dir), everyone, registered, has_exe, listed_version: None };
        let copies = [f("user", false, true, false), f("pf", true, true, true), f("user2", false, true, true)];
        assert_eq!(pick_installed(&copies).unwrap().dir, PathBuf::from("pf"));
        assert_eq!(pick_installed(&copies[..1]), None);
        assert_eq!(pick_installed(&[copies[0].clone(), copies[2].clone()]).unwrap().dir, PathBuf::from("user2"));
    }

    /// Gathering removes the other copies (program, older program, record) and
    /// brings their Data folder along; a just-me install leaves copies for
    /// everyone alone. (Never with `registry` here: that is the real machine.)
    #[test]
    fn other_copies_are_gathered_into_one_place() {
        let d = std::env::temp_dir().join(format!("tiephoid-gather-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mk = |name: &str, files: &[&str]| {
            let dir = d.join(name);
            std::fs::create_dir_all(dir.join("Data")).unwrap();
            for f in files {
                std::fs::write(dir.join(f), "x").unwrap();
            }
            std::fs::write(dir.join("Data").join(format!("{name}.cfg")), name).unwrap();
            dir
        };
        let exe = exe_name();
        let prev = format!("{exe}.prev");
        let a = mk("a", &[exe, RECORD]);
        let b = mk("b", &[&prev]);
        let pf = mk("pf", &[exe]);
        let mut plan = Plan::new(false);
        plan.dir = d.join("main");
        plan.data_beside = true; // (else the settings would go to the real user folder)
        std::fs::create_dir_all(&plan.dir).unwrap();
        std::fs::write(plan.dir.join(&prev), "x").unwrap();
        let f = |dir: &Path, everyone, has_exe| Found { dir: dir.to_path_buf(), everyone, registered: false, has_exe, listed_version: None };
        let copies = [f(&a, false, true), f(&b, false, false), f(&pf, true, true)];
        let msg = gather(&plan, &copies, false);
        assert!(!a.exists() && !b.exists(), "the user's copies are gone");
        assert!(pf.join(exe).is_file(), "a copy for everyone is left by a just-me install");
        assert!(!plan.dir.join(&prev).exists());
        assert_eq!(std::fs::read_to_string(plan.dir.join("Data").join("a.cfg")).unwrap(), "a");
        assert!(plan.dir.join("Data").join("b.cfg").is_file());
        assert!(msg.contains("Other copies were removed"));
        // For everyone, that copy goes too.
        plan.everyone = true;
        gather(&plan, &copies, false);
        assert!(!pf.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A plan survives the trip through the command line (to the elevated copy).
    #[test]
    fn plans_round_trip() {
        let mut p = Plan::new(false);
        p.dir = PathBuf::from(r"D:\Apps\My Tiephoid; v2");
        p.data_beside = true;
        p.desktop = true;
        p.associate = false;
        assert_eq!(Plan::from_arg(&p.to_arg()), Some(p.clone()));
        assert!(Plan::from_arg("rubbish").is_none());
    }

    /// The file part of an install: the program, its record and (portable) the
    /// Data folder, in the chosen folder.
    /// The models folder made private to the user running this (the test), who can
    /// still put files there; a made-up id is refused.
    #[cfg(windows)]
    #[test]
    fn a_models_folder_is_set_up_for_its_user() {
        let dir = std::env::temp_dir().join(format!("tiephoid-models-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        set_up_models(&dir, None).unwrap();
        std::fs::write(dir.join("v.tiem"), b"x").unwrap();
        assert_eq!(std::fs::read(dir.join("v.tiem")).unwrap(), b"x");
        assert!(set_up_models(&dir, Some("S-1-5-21; rm")).is_err());
        assert!(win::current_user_sid().is_some_and(|s| s.starts_with("S-1-5-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_files_puts_the_program_and_its_record_there() {
        let d = std::env::temp_dir().join(format!("tiephoid-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let src = d.join("download").join(exe_name());
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, b"program").unwrap();
        let mut p = Plan::new(false);
        p.dir = d.join("Chosen place");
        p.data_beside = true;
        let exe = install_files(&p, &src).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"program");
        let rec = std::fs::read_to_string(p.dir.join(RECORD)).unwrap();
        let back = rec.lines().find_map(|l| l.strip_prefix("plan=")).and_then(Plan::from_arg).unwrap();
        assert_eq!(back, p);
        assert!(rec.contains("accepted"));
        assert!(p.dir.join("Data").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }
}
