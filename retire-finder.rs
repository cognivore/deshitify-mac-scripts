#!/usr/bin/env rust-script
//! Retire Finder and Spotlight on a Mac that has replacements for both.
//!
//!   ./retire-finder.rs --launcher MCMonad --file-manager "Commander One"
//!   ./retire-finder.rs --check         # change nothing; report what holds
//!
//! 1. Finder gets a Quit menu item, and "Reveal in Finder" goes to your file manager.
//! 2. A launch agent quits Finder now and again at every login.
//! 3. Spotlight stops indexing every volume. This one asks for your password.
//!
//! You need another launcher first: with Spotlight's index gone, Spotlight can
//! no longer find your apps. McMonad's launcher can, as it reads the application
//! folders itself. The script stops unless you name an installed one.
//!
//! README.md says what you lose, what stays, and how to undo it.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const USAGE: &str = "\
Retire Finder and Spotlight on a Mac that has replacements for both.

  retire-finder --launcher APP --file-manager APP    do it, checking each step
  retire-finder --check                              change nothing; report what holds

APP is an installed app's name or bundle identifier. For example:

  retire-finder --launcher MCMonad --file-manager \"Commander One\"

You need the launcher because Spotlight can't find your apps without its index.";

const FINDER: &str = "com.apple.finder";
const AGENT: &str = "io.github.cognivore.finder-retired";

/// These look apps up in Spotlight's index, so they stop working with it.
const NEEDS_SPOTLIGHT: [&str; 1] = ["com.runningwithcrayons.Alfred"];

/// Prints the bundle identifier of an app given by name or identifier.
const FIND_APP: &str = r"
ObjC.import('AppKit');
function run(argv) {
  const mac = $.NSWorkspace.sharedWorkspace;
  let path = mac.fullPathForApplication(argv[0]);
  if (path.isNil()) {
    const url = mac.URLForApplicationWithBundleIdentifier(argv[0]);
    if (url.isNil()) return '';
    path = url.path;
  }
  const bundle = $.NSBundle.bundleWithPath(path);
  return bundle.isNil() ? '' : ObjC.unwrap(bundle.bundleIdentifier) || '';
}
";

/// Asks an application to quit, as its own Quit item would, once it has
/// finished launching. At login the agent may well start before Finder does.
const QUIT: &str = r"
ObjC.import('AppKit');
function run(argv) {
  const found = () => $.NSRunningApplication.runningApplicationsWithBundleIdentifier(argv[0]);
  const pause = () => $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(1));
  let asked = false;
  for (let second = 0; second < 120; second++) {
    const apps = found();
    if (Number(apps.count) === 0) { if (asked) return 'quit'; }
    else if (apps.objectAtIndex(0).finishedLaunching) { apps.objectAtIndex(0).terminate; asked = true; }
    pause();
  }
  if (asked) throw new Error(argv[0] + ' was asked to quit for two minutes and is still running');
  return 'never started';
}
";

/// What went wrong, for the person at the terminal.
#[derive(Debug)]
struct Failure {
    needed: String,
    saw: String,
    next: &'static str,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "needed: {}\n        saw:    {}\n        next:   {}",
            self.needed, self.saw, self.next
        )
    }
}

/// The person whose Finder this is, never root.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Person {
    uid: u32,
    home: PathBuf,
}

impl Person {
    /// Parses a `master.passwd` line, as printed by `id -P`.
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.trim().split(':').collect();
        let [_, _, uid, _, _, _, _, _, home, _] = fields[..] else {
            return None;
        };
        let uid = uid.parse().ok().filter(|uid| *uid != 0)?;
        home.starts_with('/').then(|| Self {
            uid,
            home: home.into(),
        })
    }
    fn session(&self) -> String {
        format!("gui/{}", self.uid)
    }
    fn agent(&self) -> String {
        format!("{}/{AGENT}", self.session())
    }
    fn agent_file(&self) -> String {
        self.home
            .join(format!("Library/LaunchAgents/{AGENT}.plist"))
            .display()
            .to_string()
    }
}

#[derive(Debug, Clone)]
struct Ran {
    ok: bool,
    out: String,
    err: String,
}

/// The effects this script has on the machine.
trait Mac {
    fn run(&self, argv: &[&str], stdin: &str) -> Result<Ran, Failure>;
    fn pause(&self);
}

fn must(mac: &impl Mac, argv: &[&str], stdin: &str, next: &'static str) -> Result<String, Failure> {
    let ran = mac.run(argv, stdin)?;
    if ran.ok {
        return Ok(ran.out);
    }
    Err(Failure {
        needed: format!("`{}` to succeed", argv.join(" ")),
        saw: brief(&ran),
        next,
    })
}

fn brief(ran: &Ran) -> String {
    let text = if ran.err.trim().is_empty() {
        &ran.out
    } else {
        &ran.err
    };
    match text.trim() {
        "" => "no output".into(),
        text => text.chars().take(400).collect(),
    }
}

/// The bundle identifier of an installed app that is not one of Apple's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Replacement(String);

/// What a replacement is for, and what to tell someone who has none.
struct Role {
    needed: &'static str,
    next: &'static str,
}

const LAUNCHER: Role = Role {
    needed: "a launcher of your own, because Spotlight can't find apps without its index",
    next: "install one that doesn't use Spotlight's index, such as McMonad's\n                \
           (https://github.com/cognivore/mcmonad), open a few apps with it, then add\n                \
           --launcher and its name, for example --launcher MCMonad",
};
const FILE_MANAGER: Role = Role {
    needed: "a file manager of your own, to take over from Finder",
    next: "install one, such as Commander One, then add --file-manager and its name,\n                \
           for example --file-manager \"Commander One\"",
};

impl Replacement {
    fn find(mac: &impl Mac, name: Option<&str>, role: &Role) -> Result<Self, Failure> {
        let unfit = |saw: String| Failure {
            needed: role.needed.into(),
            saw,
            next: role.next,
        };
        let name = name.ok_or_else(|| unfit("none was named".into()))?;
        let argv = [
            "/usr/bin/osascript",
            "-l",
            "JavaScript",
            "-e",
            FIND_APP,
            name,
        ];
        let ran = mac.run(&argv, "")?;
        if !ran.ok {
            return Err(unfit(format!(
                "macOS could not look up {name:?}: {}",
                brief(&ran)
            )));
        }
        match ran.out.trim() {
            "" => Err(unfit(format!("no installed app called {name:?}"))),
            id if id.starts_with("com.apple.") => {
                Err(unfit(format!("{name:?}, which is part of macOS ({id})")))
            }
            id => Ok(Self(id.into())),
        }
    }
    fn launcher(mac: &impl Mac, name: Option<&str>) -> Result<Self, Failure> {
        let found = Self::find(mac, name, &LAUNCHER)?;
        if NEEDS_SPOTLIGHT.contains(&found.0.as_str()) {
            return Err(Failure {
                needed: LAUNCHER.needed.into(),
                saw: format!("{}, which looks apps up in Spotlight's index", found.0),
                next: LAUNCHER.next,
            });
        }
        Ok(found)
    }
}

fn agent_plist() -> String {
    let script = QUIT
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{AGENT}</string>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>RunAtLoad</key><true/>
<key>ProgramArguments</key><array>
<string>/usr/bin/osascript</string><string>-l</string><string>JavaScript</string>
<string>-e</string><string>{script}</string><string>{FINDER}</string>
</array></dict></plist>
"#
    )
}

/// Volumes `mdutil -s -a` reports, split into those still indexed and the rest.
fn indexing(report: &str) -> (Vec<&str>, Vec<&str>) {
    let mut volume = "an unnamed volume";
    let (mut on, mut off) = (vec![], vec![]);
    for line in report.lines() {
        if line.starts_with('/') {
            volume = line.trim_end().trim_end_matches(':');
        } else if line.contains("disabled") {
            off.push(volume);
        } else if !line.trim().is_empty() {
            on.push(volume); // "enabled", and any wording we do not know
        }
    }
    (on, off)
}

const DEFAULTS: &str = "/usr/bin/defaults";
const QUIT_ITEM: [&str; 2] = [FINDER, "QuitMenuItem"];
const FILE_VIEWER: [&str; 2] = ["-g", "NSFileViewer"];

fn set_finder(mac: &impl Mac, file_manager: &Replacement) -> Result<(), Failure> {
    for ([domain, key], kind, value) in [
        (QUIT_ITEM, "-bool", "true"),
        (FILE_VIEWER, "-string", file_manager.0.as_str()),
    ] {
        let argv = [DEFAULTS, "write", domain, key, kind, value];
        must(mac, &argv, "", "run this again")?;
    }
    Ok(())
}

fn finder_is_set(mac: &impl Mac) -> Result<String, Failure> {
    const NEXT: &str = "run this without --check";
    let read = |[domain, key]: [&str; 2]| mac.run(&[DEFAULTS, "read", domain, key], "");
    let quit_item = read(QUIT_ITEM)?;
    if !quit_item.ok || quit_item.out.trim() != "1" {
        return Err(Failure {
            needed: "Finder to have a Quit item in its menu".into(),
            saw: brief(&quit_item),
            next: NEXT,
        });
    }
    let viewer = read(FILE_VIEWER)?;
    let named = Some(viewer.out.trim()).filter(|name| viewer.ok && !name.is_empty());
    let Replacement(id) = Replacement::find(mac, named, &FILE_MANAGER)?;
    Ok(format!(
        "Finder has a Quit item; \"Reveal in Finder\" goes to {id}"
    ))
}

const LAUNCHCTL: &str = "/bin/launchctl";

fn agent_is_loaded(mac: &impl Mac, person: &Person) -> Result<bool, Failure> {
    Ok(mac.run(&[LAUNCHCTL, "print", &person.agent()], "")?.ok)
}

fn retire_finder(mac: &impl Mac, person: &Person) -> Result<(), Failure> {
    const NEXT: &str = "nothing else depends on this; fix the cause and run this again";
    let file = person.agent_file();
    let folder = person
        .home
        .join("Library/LaunchAgents")
        .display()
        .to_string();
    must(mac, &["/bin/mkdir", "-p", &folder], "", NEXT)?;
    must(mac, &["/usr/bin/tee", &file], &agent_plist(), NEXT)?;
    must(mac, &["/usr/bin/plutil", "-lint", &file], "", NEXT)?;
    if agent_is_loaded(mac, person)? {
        must(mac, &[LAUNCHCTL, "bootout", &person.agent()], "", NEXT)?;
        for _ in 0..20 {
            if !agent_is_loaded(mac, person)? {
                break;
            }
            mac.pause();
        }
    }
    let argv = [LAUNCHCTL, "bootstrap", &person.session(), &file];
    must(mac, &argv, "", NEXT)?;
    for _ in 0..60 {
        if !finder_is_running(mac, person)? {
            break;
        }
        mac.pause();
    }
    Ok(())
}

fn finder_is_running(mac: &impl Mac, person: &Person) -> Result<bool, Failure> {
    let uid = person.uid.to_string();
    let argv = ["/usr/bin/pgrep", "-x", "-u", &uid, "Finder"];
    Ok(mac.run(&argv, "")?.ok)
}

fn finder_is_gone(mac: &impl Mac, person: &Person) -> Result<String, Failure> {
    let installed = mac.run(&["/bin/cat", &person.agent_file()], "")?;
    if !installed.ok || installed.out != agent_plist() || !agent_is_loaded(mac, person)? {
        return Err(Failure {
            needed: format!("the launch agent {AGENT} to be installed and loaded"),
            saw: "it is missing, out of date or not loaded".into(),
            next: "run this without --check",
        });
    }
    // Twice, a few seconds apart: launchd restarts a Finder that died badly.
    for look in 0..2 {
        if finder_is_running(mac, person)? {
            return Err(Failure {
                needed: "Finder to have quit".into(),
                saw: "it is running; something may have opened it since, or it is busy with a copy"
                    .into(),
                next: "choose Finder > Quit Finder; it will also be quit at your next login",
            });
        }
        if look == 0 {
            (0..3).for_each(|_| mac.pause());
        }
    }
    Ok("not running, and the login agent is loaded".into())
}

const MDUTIL: &str = "/usr/bin/mdutil";
const PASSWORD: &str = "        Turning Spotlight off needs the password for %u: ";

fn stop_spotlight(mac: &impl Mac) -> Result<(), Failure> {
    if spotlight_is_off(mac).is_ok() {
        return Ok(()); // no need to ask for a password
    }
    // mdutil can fail for one odd volume and still do the rest: the check decides.
    let argv = ["/usr/bin/sudo", "-p", PASSWORD, MDUTIL, "-a", "-i", "off"];
    mac.run(&argv, "")?;
    for _ in 0..10 {
        if spotlight_is_off(mac).is_ok() {
            break;
        }
        mac.pause();
    }
    Ok(())
}

fn spotlight_is_off(mac: &impl Mac) -> Result<String, Failure> {
    let report = must(mac, &[MDUTIL, "-s", "-a"], "", "run this again")?;
    let (on, off) = indexing(&report);
    if on.is_empty() && !off.is_empty() {
        return Ok(format!("indexing is off on {}", off.join(", ")));
    }
    Err(Failure {
        needed: "indexing to be off on every volume".into(),
        saw: match on[..] {
            [] => "no volumes in mdutil's report".into(),
            _ => format!("it is not off on {}", on.join(", ")),
        },
        next: "run `sudo mdutil -a -i off` and read what it says",
    })
}

#[derive(Debug)]
enum Order {
    Retire { file_manager: Replacement },
    Check,
}

type Outcome = (&'static str, Result<String, Failure>);

/// Runs every step even when one fails: none needs another to have worked.
fn carry_out(mac: &impl Mac, person: &Person, order: &Order) -> [Outcome; 3] {
    let step = |name,
                change: &dyn Fn(&Replacement) -> Result<(), Failure>,
                check: &dyn Fn() -> Result<String, Failure>| {
        println!("  ....  {name}");
        let changed = match order {
            Order::Retire { file_manager } => change(file_manager),
            Order::Check => Ok(()),
        };
        (name, changed.and_then(|()| check()))
    };
    [
        step(
            "Finder settings",
            &|file_manager| set_finder(mac, file_manager),
            &|| finder_is_set(mac),
        ),
        step(
            "Finder gone, now and at login",
            &|_| retire_finder(mac, person),
            &|| finder_is_gone(mac, person),
        ),
        step("Spotlight off", &|_| stop_spotlight(mac), &|| {
            spotlight_is_off(mac)
        }),
    ]
}

#[derive(Debug, PartialEq, Eq)]
enum Request<'a> {
    Help,
    Check,
    Retire {
        launcher: Option<&'a str>,
        file_manager: Option<&'a str>,
    },
}

impl<'a> Request<'a> {
    fn parse(words: &[&'a str]) -> Result<Self, Failure> {
        match words {
            ["--help" | "-h"] => return Ok(Self::Help),
            ["--check"] => return Ok(Self::Check),
            _ => {}
        }
        let (mut launcher, mut file_manager) = (None, None);
        for pair in words.chunks(2) {
            match pair {
                ["--launcher", name] if launcher.is_none() => launcher = Some(*name),
                ["--file-manager", name] if file_manager.is_none() => file_manager = Some(*name),
                _ => {
                    return Err(Failure {
                        needed: "--launcher APP --file-manager APP, or --check on its own".into(),
                        saw: words.join(" "),
                        next: "run this with --help to see an example",
                    })
                }
            }
        }
        Ok(Self::Retire {
            launcher,
            file_manager,
        })
    }
}

/// Settles everything that can stop the script before it changes anything.
fn prepare(mac: &impl Mac, request: &Request) -> Result<(Person, Order), Failure> {
    let line = must(mac, &["/usr/bin/id", "-P"], "", "run this again")?;
    let person = Person::parse(&line).ok_or_else(|| Failure {
        needed: "to be run from your own account".into(),
        saw: "root, or an account without a home folder".into(),
        next: "run it again without sudo; it asks for your password when it needs it",
    })?;
    let Request::Retire {
        launcher,
        file_manager,
    } = request
    else {
        return Ok((person, Order::Check));
    };
    Replacement::launcher(mac, *launcher)?;
    let file_manager = Replacement::find(mac, *file_manager, &FILE_MANAGER)?;
    Ok((person, Order::Retire { file_manager }))
}

struct ThisMac;

impl Mac for ThisMac {
    fn run(&self, argv: &[&str], stdin: &str) -> Result<Ran, Failure> {
        let mut words = argv.iter();
        let output = Command::new(words.next().unwrap_or(&"/usr/bin/false"))
            .args(words)
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                // Our only input is smaller than a pipe holds, so this cannot block.
                let wrote = child
                    .stdin
                    .take()
                    .map_or(Ok(()), |mut pipe| pipe.write_all(stdin.as_bytes()));
                let output = child.wait_with_output()?;
                if stdin.is_empty() {
                    Ok(output)
                } else {
                    wrote.map(|()| output)
                }
            })
            .map_err(|cause| Failure {
                needed: format!("to run `{}`", argv.join(" ")),
                saw: cause.to_string(),
                next: "run this again",
            })?;
        Ok(Ran {
            ok: output.status.success(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
    fn pause(&self) {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ready = Request::parse(&words).and_then(|request| match request {
        Request::Help => Ok(None),
        request => prepare(&ThisMac, &request).map(Some),
    });
    let (person, order) = match ready {
        Ok(Some(ready)) => ready,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(failure) => {
            eprintln!("Stopped; nothing has been changed.\n        {failure}");
            return ExitCode::from(2);
        }
    };
    let outcomes = carry_out(&ThisMac, &person, &order);
    println!();
    for (name, outcome) in &outcomes {
        match outcome {
            Ok(evidence) => println!("  OK    {name}: {evidence}"),
            Err(failure) => println!("  FAIL  {name}\n        {failure}"),
        }
    }
    if outcomes.iter().all(|(_, outcome)| outcome.is_ok()) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// A Mac as these commands leave it, kept apart from the script's own rules.
    struct Pretend {
        account: &'static str,
        prefs: RefCell<BTreeMap<String, String>>,
        files: RefCell<BTreeMap<String, String>>,
        loaded: Cell<bool>,
        finder: Cell<bool>,
        finder_quits: bool,
        indexed: Cell<bool>,
        password_given: bool,
        passwords_asked: Cell<usize>,
        writes: Cell<usize>,
    }

    fn pretend() -> Pretend {
        Pretend {
            account: "someone:********:501:20::0:0:Some One:/Users/someone:/bin/zsh\n",
            prefs: RefCell::default(),
            files: RefCell::default(),
            loaded: Cell::new(false),
            finder: Cell::new(true),
            finder_quits: true,
            indexed: Cell::new(true),
            password_given: true,
            passwords_asked: Cell::new(0),
            writes: Cell::new(0),
        }
    }

    impl Mac for Pretend {
        fn run(&self, argv: &[&str], stdin: &str) -> Result<Ran, Failure> {
            let say = |ok, out: &str| {
                Ok(Ran {
                    ok,
                    out: out.into(),
                    err: String::new(),
                })
            };
            let wrote = || self.writes.set(self.writes.get() + 1);
            match argv {
                ["/usr/bin/id", "-P"] => say(true, self.account),
                ["/usr/bin/osascript", "-l", "JavaScript", "-e", _, name] => say(
                    true,
                    match *name {
                        "Commander One" | "com.eltima.cmd1" => "com.eltima.cmd1\n",
                        "MCMonad" => "com.mcmonad.app\n",
                        "Alfred 5" => "com.runningwithcrayons.Alfred\n",
                        "Finder" => "com.apple.finder\n",
                        "Spotlight" => "com.apple.Spotlight\n",
                        _ => "\n",
                    },
                ),
                ["/usr/bin/defaults", "read", domain, key] => {
                    match self.prefs.borrow().get(&format!("{domain} {key}")) {
                        Some(value) => say(true, &format!("{value}\n")),
                        None => say(false, ""),
                    }
                }
                ["/usr/bin/defaults", "write", domain, key, kind, value] => {
                    wrote();
                    let value = if *kind == "-bool" { "1" } else { value };
                    self.prefs
                        .borrow_mut()
                        .insert(format!("{domain} {key}"), value.into());
                    say(true, "")
                }
                ["/bin/mkdir", "-p", "/Users/someone/Library/LaunchAgents"] => {
                    wrote();
                    say(true, "")
                }
                ["/usr/bin/tee", path] => {
                    wrote();
                    self.files.borrow_mut().insert((*path).into(), stdin.into());
                    say(true, stdin)
                }
                ["/usr/bin/plutil", "-lint", _] => say(true, "OK"),
                ["/bin/cat", path] => match self.files.borrow().get(*path) {
                    Some(text) => say(true, text),
                    None => say(false, ""),
                },
                ["/bin/launchctl", "print", "gui/501/io.github.cognivore.finder-retired"] => {
                    say(self.loaded.get(), "")
                }
                ["/bin/launchctl", "bootout", _] => {
                    wrote();
                    say(self.loaded.replace(false), "")
                }
                ["/bin/launchctl", "bootstrap", "gui/501", path] => {
                    wrote();
                    let fresh =
                        self.files.borrow().contains_key(*path) && !self.loaded.replace(true);
                    self.finder.set(self.finder.get() && !self.finder_quits);
                    say(fresh, "")
                }
                ["/usr/bin/pgrep", "-x", "-u", "501", "Finder"] => say(self.finder.get(), ""),
                ["/usr/bin/sudo", "-p", _, "/usr/bin/mdutil", "-a", "-i", "off"] => {
                    wrote();
                    self.passwords_asked.set(self.passwords_asked.get() + 1);
                    self.indexed.set(self.indexed.get() && !self.password_given);
                    say(self.password_given, "")
                }
                ["/usr/bin/mdutil", "-s", "-a"] => say(
                    true,
                    if self.indexed.get() {
                        "/:\n\tIndexing enabled. \n"
                    } else {
                        "/:\n\tIndexing disabled.\n"
                    },
                ),
                other => panic!("the script ran something this Mac does not know: {other:?}"),
            }
        }
        fn pause(&self) {}
    }

    const RETIRE: [&str; 4] = ["--launcher", "MCMonad", "--file-manager", "Commander One"];

    /// Which steps passed, or why the script stopped before the first.
    fn run(mac: &Pretend, words: &[&str]) -> Result<[bool; 3], String> {
        let (person, order) = Request::parse(words)
            .and_then(|request| prepare(mac, &request))
            .map_err(|failure| failure.to_string())?;
        Ok(carry_out(mac, &person, &order).map(|(_, outcome)| outcome.is_ok()))
    }

    #[test]
    fn everything_is_done_and_can_be_done_again() {
        let mac = pretend();
        assert_eq!(run(&mac, &RETIRE), Ok([true; 3]));
        assert_eq!(run(&mac, &RETIRE), Ok([true; 3]));
        assert_eq!(run(&mac, &["--check"]), Ok([true; 3]));
        assert_eq!(mac.passwords_asked.get(), 1);
    }

    #[test]
    fn check_changes_nothing() {
        let mac = pretend();
        assert_eq!(run(&mac, &["--check"]), Ok([false; 3]));
        assert_eq!(mac.writes.get(), 0);
    }

    #[test]
    fn nothing_changes_without_a_launcher_and_a_file_manager_that_will_do() {
        for (launcher, file_manager, saw) in [
            (None, Some("Commander One"), "none was named"),
            (Some("Typo"), Some("Commander One"), "no installed app"),
            (Some("Spotlight"), Some("Commander One"), "part of macOS"),
            (Some("Alfred 5"), Some("Commander One"), "Spotlight's index"),
            (Some("MCMonad"), None, "none was named"),
            (Some("MCMonad"), Some("Finder"), "part of macOS"),
        ] {
            let mac = pretend();
            let request = Request::Retire {
                launcher,
                file_manager,
            };
            let failure = prepare(&mac, &request).expect_err(saw).to_string();
            assert!(failure.contains(saw), "{failure}");
            assert_eq!(mac.writes.get(), 0);
        }
    }

    #[test]
    fn someone_who_runs_it_bare_is_told_about_launchers() {
        let mac = pretend();
        let told = run(&mac, &[]).expect_err("it must stop");
        assert!(told.contains("a launcher of your own"), "{told}");
        assert!(told.contains("https://github.com/cognivore/mcmonad"));
        assert_eq!(mac.writes.get(), 0);
    }

    #[test]
    fn root_is_sent_back_to_their_own_account() {
        let mac = Pretend {
            account: "root:********:0:0::0:0:System Administrator:/var/root:/bin/sh\n",
            ..pretend()
        };
        assert!(run(&mac, &RETIRE)
            .expect_err("it must stop")
            .contains("without sudo"));
        assert_eq!(mac.writes.get(), 0);
    }

    #[test]
    fn mistyped_options_are_refused() {
        for words in [
            &["--chekc"][..],
            &["--launcher"],
            &["--check", "--launcher", "MCMonad"],
            &["--launcher", "MCMonad", "--launcher", "MCMonad"],
        ] {
            assert!(Request::parse(words).is_err(), "{words:?}");
        }
        assert_eq!(Request::parse(&["--help"]).ok(), Some(Request::Help));
    }

    #[test]
    fn one_failure_is_reported_and_the_rest_still_happen() {
        let stubborn_finder = Pretend {
            finder_quits: false,
            ..pretend()
        };
        assert_eq!(run(&stubborn_finder, &RETIRE), Ok([true, false, true]));
        let no_password = Pretend {
            password_given: false,
            ..pretend()
        };
        assert_eq!(run(&no_password, &RETIRE), Ok([true, true, false]));
    }

    #[test]
    fn finder_opened_again_after_login_is_noticed() {
        let mac = pretend();
        assert_eq!(run(&mac, &RETIRE), Ok([true; 3]));
        mac.finder.set(true);
        assert_eq!(run(&mac, &["--check"]), Ok([true, false, true]));
    }

    #[test]
    fn mdutil_reports_are_read_volume_by_volume() {
        let mixed = "/:\n\tIndexing enabled. \n/Volumes/A B:\n\tIndexing and searching disabled.\n/x:\n\tError: unknown state.\n";
        assert_eq!(indexing(mixed), (vec!["/", "/x"], vec!["/Volumes/A B"]));
        assert_eq!(indexing(""), (vec![], vec![]));
    }

    #[test]
    fn only_an_ordinary_account_is_a_person() {
        let person = Person::parse(pretend().account).expect("an ordinary account");
        assert_eq!((person.uid, person.home), (501, "/Users/someone".into()));
        assert_eq!(Person::parse("someone:501"), None);
    }
}
