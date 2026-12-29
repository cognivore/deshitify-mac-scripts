#!/usr/bin/env rust-script
//! Turn off Siri, Siri AI, Apple Intelligence and their user launch agents on macOS.
//!
//!   ./retire-siri.rs            # do it, checking each step
//!   ./retire-siri.rs --check    # change nothing; report what holds
//!
//! 1. Turns off Siri, Siri AI / Apple Intelligence opt-in, voice trigger, menu bar icon,
//!    dictation, Siri data sharing, iCloud sync, Look Up suggestions and Screenshot Visual
//!    Intelligence active state in user defaults.
//! 2. Disables the Ask Siri (164), Type to Siri (176), Ask Siri about selected area (261,
//!    Cmd+Shift+6) and Ask Siri about active window (263, Cmd+Shift+Space) keyboard
//!    shortcuts and reloads them.
//! 3. Disables Screenshot Visual Intelligence / "Ask Siri" in Screenshots via macOS feature
//!    flag overrides in `/Library/Preferences/FeatureFlags/Domain/` (takes effect on reboot;
//!    this is the only step that asks for your password, and only when those feature flag
//!    domains exist on this macOS version and are not already set).
//! 4. Disables every Siri, Siri AI, CoreSpeech, VoiceShortcuts, Apple Intelligence and
//!    suggestions LaunchAgent present on this Mac in your `gui/<uid>` launchd domain.
//!    Works with SIP enabled and needs no `sudo`.
//! 5. Stops running Siri processes in your current session. With SIP enabled, macOS blocks
//!    unloading already-loaded `KeepAlive` agents mid-session (such as `com.apple.campo` /
//!    `Siri AI.app` and `com.apple.corespeechd`), so they stay away starting at your next
//!    reboot.
//!
//! README.md says what you lose, what stays, and how to undo it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const USAGE: &str = "\
Turn off Siri, Siri AI, Apple Intelligence, Screenshot Visual Intelligence and
their user launch agents on macOS.

  retire-siri           do it, checking each step
  retire-siri --check   change nothing; report what holds

Don't put sudo in front: only the Screenshot Visual Intelligence feature-flag
step asks for your password (and skips it if already set or absent on older
macOS). Works with System Integrity Protection (SIP) enabled. Reboot afterwards
so feature-flag overrides take effect and already-loaded KeepAlive agents
(such as Siri AI.app / com.apple.campo and com.apple.corespeechd) stay unloaded,
then run `retire-siri --check` to confirm.

Note on macOS 27+: Siri AI.app (com.apple.campo) also hosts the Spotlight
search bar. Have another launcher ready (such as McMonad) if you use Cmd+Space.";

const DEFAULTS: &str = "/usr/bin/defaults";
const PLUTIL: &str = "/usr/bin/plutil";
const LAUNCHCTL: &str = "/bin/launchctl";
const SUDO: &str = "/usr/bin/sudo";
const ACTIVATE_SETTINGS: &str =
    "/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings";
const SYSTEM_LAUNCH_AGENTS: &str = "/System/Library/LaunchAgents";
const SYSTEM_FEATURE_FLAGS: &str = "/System/Library/FeatureFlags/Domain";
const LOCAL_FEATURE_FLAGS_ROOT: &str = "/Library/Preferences/FeatureFlags";
const LOCAL_FEATURE_FLAGS: &str = "/Library/Preferences/FeatureFlags/Domain";
const FEATURE_FLAGS_PASSWORD: &str =
    "        Turning off Screenshot Visual Intelligence needs the password for %u: ";

/// System feature flags that embed "Ask Siri" / Visual Intelligence into macOS Screenshots
/// (`screencaptureui` and `/usr/sbin/screencapture`) and gate `com.apple.visualintelligenced`.
/// Only domains present in `/System/Library/FeatureFlags/Domain` on this Mac are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FeatureFlag {
    domain: &'static str,
    feature: &'static str,
}

impl FeatureFlag {
    fn system_plist(self) -> String {
        format!("{SYSTEM_FEATURE_FLAGS}/{}.plist", self.domain)
    }

    fn override_plist(self) -> String {
        format!("{LOCAL_FEATURE_FLAGS}/{}.plist", self.domain)
    }

    fn label(self) -> String {
        format!("{}/{}", self.domain, self.feature)
    }
}

const SCREENSHOT_FEATURE_FLAGS: &[FeatureFlag] = &[
    FeatureFlag {
        domain: "ScreenCapture",
        feature: "VisualIntelligence",
    },
    FeatureFlag {
        domain: "VisualIntelligence",
        feature: "MacScreenCapture",
    },
    FeatureFlag {
        domain: "Tamale",
        feature: "DaemonEnabled",
    },
];

/// Known Siri, Siri AI, CoreSpeech, VoiceShortcuts, Apple Intelligence and suggestions
/// LaunchAgents under `/System/Library/LaunchAgents`. Only agents whose `.plist` exists
/// on this Mac are targeted, so the script works across macOS versions.
const SIRI_AGENTS: &[&str] = &[
    // Core Siri & Siri AI
    "com.apple.Siri.agent",
    "com.apple.SiriNCService",
    "com.apple.campo",
    "com.apple.assistantd",
    "com.apple.assistant_service",
    "com.apple.assistant_cdmd",
    "com.apple.corespeechd",
    "com.apple.siriactionsd",
    "com.apple.siriknowledged",
    "com.apple.siriinferenced",
    "com.apple.sirittsd",
    "com.apple.SiriTTSTrainingAgent",
    "com.apple.siriappintentsd",
    "com.apple.siriusergroundingd",
    // Apple Intelligence & Siri suggestions / dictation
    "com.apple.intelligenceflowd",
    "com.apple.intelligencecontextd",
    "com.apple.intelligenceplatformd",
    "com.apple.intelligencetasksd",
    "com.apple.generativeexperiencesd",
    "com.apple.GenerativeFunctions.agentstored",
    "com.apple.visualintelligenced",
    "com.apple.suggestd",
    "com.apple.parsecd",
    "com.apple.parsec-fbf",
    "com.apple.speechmaintenanced",
    "com.apple.DictationIM",
];

/// GUI Siri bundles asked to terminate cleanly before `launchctl kill`.
/// `com.apple.Siri.agent` has `KeepAlive = { SuccessfulExit = false }`, so a
/// clean quit once `Assistant Enabled` is false lets it stay stopped immediately.
const SIRI_GUI_BUNDLES: &[&str] = &["com.apple.Siri", "com.apple.siri.launcher"];

const OPT_IN_DOMAIN: &str = "com.apple.CloudSubscriptionFeatures.optIn";
const SYMBOLIC_HOTKEYS_DOMAIN: &str = "com.apple.symbolichotkeys";
const SIRI_DOMAIN: &str = "com.apple.Siri";

const DISABLED_SIRI_SHORTCUT_XML: &str = "<dict><key>enabled</key><false/><key>value</key><dict><key>type</key><string>standard</string></dict></dict>";
const DISABLED_SYMBOLIC_HOTKEY_XML: &str = "<dict><key>enabled</key><false/><key>value</key><dict><key>parameters</key><array><integer>65535</integer><integer>65535</integer><integer>0</integer></array><key>type</key><string>standard</string></dict></dict>";

const SIRI_SHORTCUT_KEYS: &[&str] = &["KeyboardShortcutSAE", "KeyboardShortcutPreSAE"];
const SIRI_SYMBOLIC_HOTKEYS: &[(&str, &str)] = &[
    ("164", "Ask Siri"),
    ("176", "Type to Siri"),
    ("261", "Ask Siri about selected area"),
    ("263", "Ask Siri about active window"),
];

/// A scalar `defaults` preference to write and verify.
struct Pref {
    domain: &'static str,
    key: &'static str,
    kind: &'static str,
    write_value: &'static str,
    read_value: &'static str,
}

const SCALAR_PREFS: &[Pref] = &[
    Pref {
        domain: "com.apple.assistant.support",
        key: "Assistant Enabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: "com.apple.assistant.support",
        key: "Dictation Enabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: "com.apple.assistant.support",
        key: "Siri Data Sharing Opt-In Status",
        kind: "-int",
        write_value: "2",
        read_value: "2",
    },
    Pref {
        domain: "com.apple.assistant.public",
        key: "Dictation Enabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: "com.apple.assistant.public",
        key: "Siri Data Sharing Opt-In Status",
        kind: "-int",
        write_value: "2",
        read_value: "2",
    },
    Pref {
        domain: "com.apple.assistant.backedup",
        key: "Cloud Sync Enabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "StatusMenuVisible",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "UserHasDeclinedEnable",
        kind: "-bool",
        write_value: "true",
        read_value: "1",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "VoiceTriggerUserEnabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "LockscreenEnabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "TypeToSiriEnabled",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: SIRI_DOMAIN,
        key: "GMSignedUp",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
    Pref {
        domain: "com.apple.lookup.shared",
        key: "LookupSuggestionsDisabled",
        kind: "-bool",
        write_value: "true",
        read_value: "1",
    },
    Pref {
        domain: "com.apple.HIToolbox",
        key: "AppleDictationAutoEnable",
        kind: "-int",
        write_value: "0",
        read_value: "0",
    },
    Pref {
        domain: "com.apple.screencapture",
        key: "visual-intelligence-active",
        kind: "-bool",
        write_value: "false",
        read_value: "0",
    },
];

/// Asks a running Aqua app bundle to quit cleanly, if it is running.
const TERMINATE_APP: &str = r"
ObjC.import('AppKit');
function run(argv) {
  const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(argv[0]);
  const count = Number(apps.count);
  for (let i = 0; i < count; i++) {
    apps.objectAtIndex(i).terminate;
  }
  return String(count);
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

/// The person whose Siri settings and session these are, never root.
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

    fn service(&self, label: &str) -> String {
        format!("{}/{label}", self.session())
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

/// Parses top-level keys of an XML plist `<dict>` into their boolean values, or `None`
/// for non-boolean values (strings, integers, nested dicts/arrays, etc.).
fn parse_plist_top_level_bools(xml: &str) -> BTreeMap<String, Option<bool>> {
    let mut entries = BTreeMap::new();
    let mut depth: usize = 0;
    let mut pending_key: Option<String> = None;
    let mut rest = xml;

    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        if rest.starts_with("!--") {
            let Some(end) = rest.find("-->") else { break };
            rest = &rest[end + 3..];
            continue;
        }
        if rest.starts_with('?') || rest.starts_with('!') {
            let Some(end) = rest.find('>') else { break };
            rest = &rest[end + 1..];
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = rest[..close].trim();
        rest = &rest[close + 1..];

        let tag_name = tag
            .trim_start_matches('/')
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        let is_closing = tag.starts_with('/');
        let is_self_closing = tag.ends_with('/');

        let mut record = |val| {
            if depth == 1 {
                if let Some(key) = pending_key.take() {
                    entries.insert(key, val);
                }
            }
        };

        match (tag_name, is_closing, is_self_closing) {
            ("dict" | "array", false, false) => {
                record(None);
                depth += 1;
            }
            ("dict" | "array", true, _) => {
                depth = depth.saturating_sub(1);
            }
            ("key", false, false) => {
                let Some(end) = rest.find("</key>") else {
                    break;
                };
                if depth == 1 {
                    pending_key = Some(unescape_xml(&rest[..end]));
                }
                rest = &rest[end + "</key>".len()..];
            }
            ("true", false, true) => record(Some(true)),
            ("false", false, true) => record(Some(false)),
            ("plist", _, _) => {}
            (other, false, false) => {
                record(None);
                let end_tag = format!("</{other}>");
                if let Some(end) = rest.find(&end_tag) {
                    rest = &rest[end + end_tag.len()..];
                }
            }
            (_, false, true) => record(None),
            _ => {}
        }
    }
    entries
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn is_account_dsid(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit())
}

/// Keys in `com.apple.CloudSubscriptionFeatures.optIn` that must be `false`.
/// Leaves `opted_out_buddy` (which is `true` when opted out) untouched.
fn opt_in_keys_to_disable(entries: &BTreeMap<String, Option<bool>>) -> Vec<String> {
    let mut keys = vec!["device".to_string(), "auto_opt_in".to_string()];
    for key in entries.keys() {
        if is_account_dsid(key) {
            keys.push(key.clone());
        }
    }
    keys
}

/// Returns keys in `com.apple.CloudSubscriptionFeatures.optIn` that are missing or not `false`.
fn opt_in_problems(entries: &BTreeMap<String, Option<bool>>) -> Vec<String> {
    let mut problems = Vec::new();
    for key in opt_in_keys_to_disable(entries) {
        if entries.get(&key) != Some(&Some(false)) {
            problems.push(key);
        }
    }
    problems
}

/// Parses `/bin/ls -1 /System/Library/LaunchAgents` into the subset of `SIRI_AGENTS`
/// present on this Mac, keeping deterministic order.
fn parse_present_agents(ls_output: &str) -> Vec<&'static str> {
    let files: BTreeSet<&str> = ls_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    SIRI_AGENTS
        .iter()
        .copied()
        .filter(|label| files.contains(format!("{label}.plist").as_str()))
        .collect()
}

/// Parses `launchctl print-disabled gui/<uid>`.
/// Supports both modern (`=> disabled` / `=> enabled`) and older (`=> true` / `=> false`) macOS.
fn parse_disabled_table(output: &str) -> BTreeMap<String, bool> {
    let mut table = BTreeMap::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some((lhs, rhs)) = trimmed.split_once("=>") else {
            continue;
        };
        let label = lhs.trim();
        let Some(label) = label.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            continue;
        };
        let disabled = match rhs.trim() {
            "disabled" | "true" => true,
            "enabled" | "false" => false,
            _ => continue,
        };
        table.insert(label.to_string(), disabled);
    }
    table
}

/// Parses `launchctl list` into the set of host `gui/<uid>` job labels currently running.
/// Avoids `pgrep`, which would also match iOS Simulator daemons running under the same user.
fn parse_running_jobs(output: &str) -> BTreeSet<String> {
    let mut running = BTreeSet::new();
    for line in output.lines() {
        let mut cols = line.split_whitespace();
        let (Some(pid), Some(_status), Some(label)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        if pid.parse::<u32>().is_ok_and(|pid| pid > 0) {
            running.insert(label.to_string());
        }
    }
    running
}

fn export_domain_xml(mac: &impl Mac, domain: &str) -> Result<String, Failure> {
    must(
        mac,
        &[DEFAULTS, "export", domain, "-"],
        "",
        "run this again",
    )
}

fn extract_plist_raw(mac: &impl Mac, xml: &str, key_path: &str) -> Result<Option<String>, Failure> {
    let ran = mac.run(&[PLUTIL, "-extract", key_path, "raw", "-o", "-", "-"], xml)?;
    if ran.ok {
        Ok(Some(ran.out.trim().to_string()))
    } else {
        Ok(None)
    }
}

fn set_siri_settings(mac: &impl Mac) -> Result<(), Failure> {
    const NEXT: &str = "run this again";
    for pref in SCALAR_PREFS {
        must(
            mac,
            &[
                DEFAULTS,
                "write",
                pref.domain,
                pref.key,
                pref.kind,
                pref.write_value,
            ],
            "",
            NEXT,
        )?;
    }
    for key in SIRI_SHORTCUT_KEYS {
        must(
            mac,
            &[
                DEFAULTS,
                "write",
                SIRI_DOMAIN,
                key,
                DISABLED_SIRI_SHORTCUT_XML,
            ],
            "",
            NEXT,
        )?;
    }
    let opt_in_xml = export_domain_xml(mac, OPT_IN_DOMAIN)?;
    let entries = parse_plist_top_level_bools(&opt_in_xml);
    for key in opt_in_keys_to_disable(&entries) {
        must(
            mac,
            &[DEFAULTS, "write", OPT_IN_DOMAIN, &key, "-bool", "false"],
            "",
            NEXT,
        )?;
    }
    Ok(())
}

fn siri_settings_are_set(mac: &impl Mac) -> Result<String, Failure> {
    const NEXT: &str = "run this without --check";
    let mut wrong = Vec::new();
    for pref in SCALAR_PREFS {
        let ran = mac.run(&[DEFAULTS, "read", pref.domain, pref.key], "")?;
        if !ran.ok || ran.out.trim() != pref.read_value {
            wrong.push(format!("{} {:?}", pref.domain, pref.key));
        }
    }
    let siri_xml = export_domain_xml(mac, SIRI_DOMAIN)?;
    for key in SIRI_SHORTCUT_KEYS {
        let path = format!("{key}.enabled");
        if extract_plist_raw(mac, &siri_xml, &path)?.as_deref() != Some("false") {
            wrong.push(format!("{SIRI_DOMAIN} {key}"));
        }
    }
    let opt_in_xml = export_domain_xml(mac, OPT_IN_DOMAIN)?;
    let entries = parse_plist_top_level_bools(&opt_in_xml);
    for key in opt_in_problems(&entries) {
        wrong.push(format!("{OPT_IN_DOMAIN} {key}"));
    }
    if wrong.is_empty() {
        return Ok(format!(
            "Siri, voice trigger, menu bar icon, dictation, data sharing and Apple Intelligence opt-in are off ({} preferences verified)",
            SCALAR_PREFS.len() + SIRI_SHORTCUT_KEYS.len() + opt_in_keys_to_disable(&entries).len()
        ));
    }
    Err(Failure {
        needed: "all Siri and Apple Intelligence preferences to be off".into(),
        saw: format!("{} not set as expected: {}", wrong.len(), wrong.join(", ")),
        next: NEXT,
    })
}

fn disable_siri_hotkeys(mac: &impl Mac) -> Result<(), Failure> {
    const NEXT: &str = "run this again";
    for (id, _) in SIRI_SYMBOLIC_HOTKEYS {
        must(
            mac,
            &[
                DEFAULTS,
                "write",
                SYMBOLIC_HOTKEYS_DOMAIN,
                "AppleSymbolicHotKeys",
                "-dict-add",
                id,
                DISABLED_SYMBOLIC_HOTKEY_XML,
            ],
            "",
            NEXT,
        )?;
    }
    if mac.run(&["/bin/test", "-x", ACTIVATE_SETTINGS], "")?.ok {
        must(mac, &[ACTIVATE_SETTINGS, "-u"], "", NEXT)?;
    }
    Ok(())
}

fn siri_hotkeys_are_off(mac: &impl Mac) -> Result<String, Failure> {
    let xml = export_domain_xml(mac, SYMBOLIC_HOTKEYS_DOMAIN)?;
    let mut still_on = Vec::new();
    for (id, name) in SIRI_SYMBOLIC_HOTKEYS {
        let path = format!("AppleSymbolicHotKeys.{id}.enabled");
        if extract_plist_raw(mac, &xml, &path)?.as_deref() != Some("false") {
            still_on.push(format!("{name} ({id})"));
        }
    }
    if still_on.is_empty() {
        return Ok(
            "Ask Siri (164), Type to Siri (176), Screenshot Ask Siri selected area (261) and active window (263) are disabled"
                .into(),
        );
    }
    Err(Failure {
        needed:
            "Siri and Screenshot Ask Siri keyboard shortcuts (164, 176, 261, 263) to be disabled"
                .into(),
        saw: format!("still enabled or unset: {}", still_on.join(", ")),
        next: "run this without --check",
    })
}

fn discover_present_feature_flags(mac: &impl Mac) -> Result<Vec<FeatureFlag>, Failure> {
    let mut present = Vec::new();
    for flag in SCREENSHOT_FEATURE_FLAGS {
        let path = flag.system_plist();
        if mac.run(&["/bin/test", "-f", &path], "")?.ok {
            present.push(*flag);
        }
    }
    Ok(present)
}

fn disable_screenshot_visual_intelligence(
    mac: &impl Mac,
    present_flags: &[FeatureFlag],
) -> Result<(), Failure> {
    if present_flags.is_empty() || screenshot_visual_intelligence_is_off(mac, present_flags).is_ok()
    {
        return Ok(()); // no need to ask for a password
    }
    const NEXT: &str = "enter your administrator password when prompted, then reboot";
    must(
        mac,
        &[
            SUDO,
            "-p",
            FEATURE_FLAGS_PASSWORD,
            "/bin/mkdir",
            "-p",
            LOCAL_FEATURE_FLAGS,
        ],
        "",
        NEXT,
    )?;
    must(
        mac,
        &[
            SUDO,
            "/bin/chmod",
            "0755",
            LOCAL_FEATURE_FLAGS_ROOT,
            LOCAL_FEATURE_FLAGS,
        ],
        "",
        NEXT,
    )?;
    for flag in present_flags {
        let plist = flag.override_plist();
        must(
            mac,
            &[
                SUDO,
                DEFAULTS,
                "write",
                &plist,
                flag.feature,
                "-dict",
                "Enabled",
                "-bool",
                "false",
            ],
            "",
            NEXT,
        )?;
        must(mac, &[SUDO, PLUTIL, "-convert", "xml1", &plist], "", NEXT)?;
        must(mac, &[SUDO, "/bin/chmod", "0644", &plist], "", NEXT)?;
    }
    Ok(())
}

fn screenshot_visual_intelligence_is_off(
    mac: &impl Mac,
    present_flags: &[FeatureFlag],
) -> Result<String, Failure> {
    if present_flags.is_empty() {
        return Ok("not present on this macOS version".into());
    }
    let mut wrong = Vec::new();
    for flag in present_flags {
        let plist = flag.override_plist();
        let readable = mac.run(&["/bin/test", "-r", &plist], "")?.ok;
        if !readable {
            wrong.push(format!("{} (missing or not world-readable)", flag.label()));
            continue;
        }
        let key_path = format!("{}.Enabled", flag.feature);
        let ran = mac.run(
            &[PLUTIL, "-extract", &key_path, "raw", "-o", "-", &plist],
            "",
        )?;
        if !ran.ok || ran.out.trim() != "false" {
            wrong.push(flag.label());
        }
    }
    if wrong.is_empty() {
        let labels: Vec<String> = present_flags.iter().map(|f| f.label()).collect();
        return Ok(format!(
            "disabled in {LOCAL_FEATURE_FLAGS}: {} (reboot to take effect)",
            labels.join(", ")
        ));
    }
    Err(Failure {
        needed: format!(
            "Screenshot Visual Intelligence feature flags disabled and readable in {LOCAL_FEATURE_FLAGS}"
        ),
        saw: format!("not disabled: {}", wrong.join(", ")),
        next: "run this without --check, then reboot",
    })
}

fn discover_present_agents(mac: &impl Mac) -> Result<Vec<&'static str>, Failure> {
    let listing = must(
        mac,
        &["/bin/ls", "-1", SYSTEM_LAUNCH_AGENTS],
        "",
        "check that /System/Library/LaunchAgents is readable and run this again",
    )?;
    let present = parse_present_agents(&listing);
    if present.is_empty() {
        return Err(Failure {
            needed: format!("at least one known Siri launch agent plist in {SYSTEM_LAUNCH_AGENTS}"),
            saw: "none of the expected Siri plists were found".into(),
            next: "check whether this macOS version renamed Apple's Siri launch agents",
        });
    }
    Ok(present)
}

fn read_disabled_table(mac: &impl Mac, person: &Person) -> Result<BTreeMap<String, bool>, Failure> {
    let session = person.session();
    let out = must(
        mac,
        &[LAUNCHCTL, "print-disabled", &session],
        "",
        "run this again from your logged-in Aqua session",
    )?;
    Ok(parse_disabled_table(&out))
}

fn disable_siri_agents(
    mac: &impl Mac,
    person: &Person,
    present_agents: &[&'static str],
) -> Result<(), Failure> {
    const NEXT: &str = "run this again from your logged-in account (without sudo)";
    let disabled = read_disabled_table(mac, person)?;
    for label in present_agents {
        if disabled.get(*label) == Some(&true) {
            continue;
        }
        let target = person.service(label);
        must(mac, &[LAUNCHCTL, "disable", &target], "", NEXT)?;
    }
    Ok(())
}

fn siri_agents_are_disabled(
    mac: &impl Mac,
    person: &Person,
    present_agents: &[&'static str],
) -> Result<String, Failure> {
    let disabled = read_disabled_table(mac, person)?;
    let not_disabled: Vec<&str> = present_agents
        .iter()
        .copied()
        .filter(|label| disabled.get(*label) != Some(&true))
        .collect();
    if not_disabled.is_empty() {
        return Ok(format!(
            "{} of {} Siri launch agents on this Mac are disabled in {}",
            present_agents.len(),
            present_agents.len(),
            person.session()
        ));
    }
    Err(Failure {
        needed: format!(
            "all {} Siri launch agents on this Mac to be disabled in {}",
            present_agents.len(),
            person.session()
        ),
        saw: format!(
            "{} not disabled: {}",
            not_disabled.len(),
            not_disabled.join(", ")
        ),
        next: "run this without --check",
    })
}

fn running_siri_agents(
    mac: &impl Mac,
    present_agents: &[&'static str],
) -> Result<Vec<&'static str>, Failure> {
    let out = must(
        mac,
        &[LAUNCHCTL, "list"],
        "",
        "run this again from your logged-in Aqua session",
    )?;
    let running = parse_running_jobs(&out);
    Ok(present_agents
        .iter()
        .copied()
        .filter(|label| running.contains(*label))
        .collect())
}

fn stop_siri_processes(
    mac: &impl Mac,
    person: &Person,
    present_agents: &[&'static str],
) -> Result<(), Failure> {
    let running = running_siri_agents(mac, present_agents)?;
    if running.is_empty() {
        return Ok(());
    }
    if running.contains(&"com.apple.Siri.agent") {
        for bundle in SIRI_GUI_BUNDLES {
            let _ = mac.run(
                &[
                    "/usr/bin/osascript",
                    "-l",
                    "JavaScript",
                    "-e",
                    TERMINATE_APP,
                    bundle,
                ],
                "",
            )?;
        }
        mac.pause();
    }
    let still_running = running_siri_agents(mac, present_agents)?;
    for label in &still_running {
        let target = person.service(label);
        // Works if SIP is off; returns error 150 while SIP is enabled.
        let booted_out = mac.run(&[LAUNCHCTL, "bootout", &target], "")?;
        if !booted_out.ok {
            let _ = mac.run(&[LAUNCHCTL, "kill", "SIGTERM", &target], "")?;
        }
    }
    // Give exiting processes a moment and let any mid-session KeepAlive respawn settle.
    for _ in 0..2 {
        mac.pause();
    }
    Ok(())
}

fn siri_processes_are_stopped(
    mac: &impl Mac,
    person: &Person,
    present_agents: &[&'static str],
) -> Result<String, Failure> {
    // Check twice, a couple seconds apart, to catch launchd respawning KeepAlive jobs.
    let mut running = Vec::new();
    for look in 0..2 {
        running = running_siri_agents(mac, present_agents)?;
        if !running.is_empty() {
            break;
        }
        if look == 0 {
            for _ in 0..2 {
                mac.pause();
            }
        }
    }
    if running.is_empty() {
        return Ok(format!(
            "none of the {} Siri launch agents are running",
            present_agents.len()
        ));
    }
    let disabled = read_disabled_table(mac, person)?;
    let all_running_disabled = running
        .iter()
        .all(|label| disabled.get(*label) == Some(&true));
    if all_running_disabled {
        return Err(Failure {
            needed: "no Siri launch agents to be running".into(),
            saw: format!(
                "{} still running in this session ({}) because SIP blocks unloading already-loaded agents mid-session",
                running.len(),
                running.join(", ")
            ),
            next: "log out and log back in (or reboot), then run `retire-siri --check` to confirm none start",
        });
    }
    Err(Failure {
        needed: "no Siri launch agents to be running".into(),
        saw: format!("{} still running: {}", running.len(), running.join(", ")),
        next: "run this without --check, then log out and log back in (or reboot)",
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Order {
    Retire,
    Check,
}

type Outcome = (&'static str, Result<String, Failure>);

/// Verified inputs and discovered Mac targets settled before any mutation.
struct Plan {
    person: Person,
    present_agents: Vec<&'static str>,
    present_flags: Vec<FeatureFlag>,
    order: Order,
}

/// Runs every step even when one fails: none needs another to have worked.
fn carry_out(mac: &impl Mac, plan: &Plan) -> [Outcome; 5] {
    let step = |name,
                change: &dyn Fn() -> Result<(), Failure>,
                check: &dyn Fn() -> Result<String, Failure>| {
        println!("  ....  {name}");
        let changed = match plan.order {
            Order::Retire => change(),
            Order::Check => Ok(()),
        };
        (name, changed.and_then(|()| check()))
    };
    [
        step("Siri settings", &|| set_siri_settings(mac), &|| {
            siri_settings_are_set(mac)
        }),
        step(
            "Siri keyboard shortcuts",
            &|| disable_siri_hotkeys(mac),
            &|| siri_hotkeys_are_off(mac),
        ),
        step(
            "Screenshot Visual Intelligence",
            &|| disable_screenshot_visual_intelligence(mac, &plan.present_flags),
            &|| screenshot_visual_intelligence_is_off(mac, &plan.present_flags),
        ),
        step(
            "Siri launch agents disabled",
            &|| disable_siri_agents(mac, &plan.person, &plan.present_agents),
            &|| siri_agents_are_disabled(mac, &plan.person, &plan.present_agents),
        ),
        step(
            "Siri processes stopped",
            &|| stop_siri_processes(mac, &plan.person, &plan.present_agents),
            &|| siri_processes_are_stopped(mac, &plan.person, &plan.present_agents),
        ),
    ]
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Help,
    Check,
    Retire,
}

impl Request {
    fn parse(words: &[&str]) -> Result<Self, Failure> {
        match words {
            [] => Ok(Self::Retire),
            ["--help" | "-h"] => Ok(Self::Help),
            ["--check"] => Ok(Self::Check),
            _ => Err(Failure {
                needed: "no options, --check, or --help".into(),
                saw: words.join(" "),
                next: "run this with --help to see how to use it",
            }),
        }
    }
}

/// Settles everything that can stop the script before it changes anything.
fn prepare(mac: &impl Mac, request: &Request) -> Result<Plan, Failure> {
    let line = must(mac, &["/usr/bin/id", "-P"], "", "run this again")?;
    let person = Person::parse(&line).ok_or_else(|| Failure {
        needed: "to be run from your own account".into(),
        saw: "root, or an account without a home folder".into(),
        next: "run it again without sudo; it asks for your password only when needed",
    })?;
    let present_agents = discover_present_agents(mac)?;
    let present_flags = discover_present_feature_flags(mac)?;
    let order = match request {
        Request::Retire => Order::Retire,
        Request::Check => Order::Check,
        Request::Help => Order::Check,
    };
    Ok(Plan {
        person,
        present_agents,
        present_flags,
        order,
    })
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
    let plan = match ready {
        Ok(Some(plan)) => plan,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(failure) => {
            eprintln!("Stopped; nothing has been changed.\n        {failure}");
            return ExitCode::from(2);
        }
    };
    let outcomes = carry_out(&ThisMac, &plan);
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

    /// A pretend Mac whose launchd behavior mirrors SIP-enabled (or SIP-disabled) macOS.
    struct Pretend {
        account: &'static str,
        installed_agents: Vec<&'static str>,
        system_feature_flags: Vec<&'static str>,
        keep_alive_agents: BTreeSet<&'static str>,
        sip_enabled: bool,
        password_given: bool,
        passwords_asked: Cell<usize>,
        legacy_print_disabled: bool,
        fail_hotkeys: bool,
        scalar_prefs: RefCell<BTreeMap<(String, String), String>>,
        siri_shortcuts: RefCell<BTreeMap<String, bool>>,
        symbolic_hotkeys: RefCell<BTreeMap<String, bool>>,
        opt_in: RefCell<BTreeMap<String, Option<bool>>>,
        feature_flag_overrides: RefCell<BTreeMap<String, (BTreeMap<String, bool>, bool)>>,
        disabled: RefCell<BTreeMap<String, bool>>,
        running: RefCell<BTreeSet<String>>,
        writes: Cell<usize>,
    }

    fn pretend() -> Pretend {
        let installed: Vec<&'static str> = SIRI_AGENTS
            .iter()
            .copied()
            .filter(|label| *label != "com.apple.SiriNCService")
            .collect();
        let mut opt_in = BTreeMap::new();
        opt_in.insert("17895751118".into(), Some(true));
        opt_in.insert("opted_change_os_version".into(), None);
        opt_in.insert("opted_out_buddy".into(), Some(true));

        let mut siri_shortcuts = BTreeMap::new();
        siri_shortcuts.insert("KeyboardShortcutSAE".into(), true);
        siri_shortcuts.insert("KeyboardShortcutPreSAE".into(), false);

        let mut symbolic_hotkeys = BTreeMap::new();
        symbolic_hotkeys.insert("164".into(), false);
        symbolic_hotkeys.insert("176".into(), true);

        let mut scalar_prefs = BTreeMap::new();
        scalar_prefs.insert(
            (
                "com.apple.assistant.support".into(),
                "Assistant Enabled".into(),
            ),
            "1".into(),
        );
        scalar_prefs.insert((SIRI_DOMAIN.into(), "StatusMenuVisible".into()), "1".into());
        scalar_prefs.insert((SIRI_DOMAIN.into(), "GMSignedUp".into()), "1".into());

        let running: BTreeSet<String> = [
            "com.apple.Siri.agent",
            "com.apple.campo",
            "com.apple.assistantd",
            "com.apple.corespeechd",
            "com.apple.siriactionsd",
            "com.apple.siriknowledged",
            "com.apple.intelligenceflowd",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let keep_alive_agents = ["com.apple.campo", "com.apple.corespeechd"]
            .into_iter()
            .collect();

        Pretend {
            account: "someone:********:501:20::0:0:Some One:/Users/someone:/bin/zsh\n",
            installed_agents: installed,
            system_feature_flags: vec!["ScreenCapture", "VisualIntelligence", "Tamale"],
            keep_alive_agents,
            sip_enabled: true,
            password_given: true,
            passwords_asked: Cell::new(0),
            legacy_print_disabled: false,
            fail_hotkeys: false,
            scalar_prefs: RefCell::new(scalar_prefs),
            siri_shortcuts: RefCell::new(siri_shortcuts),
            symbolic_hotkeys: RefCell::new(symbolic_hotkeys),
            opt_in: RefCell::new(opt_in),
            feature_flag_overrides: RefCell::default(),
            disabled: RefCell::new(BTreeMap::from([(
                "com.apple.Siri.agent".to_string(),
                false,
            )])),
            running: RefCell::new(running),
            writes: Cell::new(0),
        }
    }

    impl Pretend {
        /// Simulates logging out and back in: launchd only starts agents not disabled.
        fn relogin(&self) {
            let disabled = self.disabled.borrow();
            let mut running = self.running.borrow_mut();
            running.clear();
            for label in &self.installed_agents {
                if disabled.get(*label) != Some(&true) && self.keep_alive_agents.contains(label) {
                    running.insert((*label).to_string());
                }
            }
        }

        fn render_opt_in_xml(&self) -> String {
            let mut xml = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n",
            );
            for (k, v) in self.opt_in.borrow().iter() {
                xml.push_str(&format!("\t<key>{k}</key>\n"));
                match v {
                    Some(true) => xml.push_str("\t<true/>\n"),
                    Some(false) => xml.push_str("\t<false/>\n"),
                    None => xml.push_str("\t<string>26.4.1</string>\n"),
                }
            }
            xml.push_str("</dict>\n</plist>\n");
            xml
        }

        fn render_siri_xml(&self) -> String {
            let mut xml = String::from("<plist version=\"1.0\"><dict>");
            for (k, enabled) in self.siri_shortcuts.borrow().iter() {
                let tag = if *enabled { "<true/>" } else { "<false/>" };
                xml.push_str(&format!(
                    "<key>{k}</key><dict><key>enabled</key>{tag}</dict>"
                ));
            }
            xml.push_str("</dict></plist>");
            xml
        }

        fn render_hotkeys_xml(&self) -> String {
            let mut xml =
                String::from("<plist version=\"1.0\"><dict><key>AppleSymbolicHotKeys</key><dict>");
            for (k, enabled) in self.symbolic_hotkeys.borrow().iter() {
                let tag = if *enabled { "<true/>" } else { "<false/>" };
                xml.push_str(&format!(
                    "<key>{k}</key><dict><key>enabled</key>{tag}</dict>"
                ));
            }
            xml.push_str("</dict></dict></plist>");
            xml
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
                ["/bin/ls", "-1", SYSTEM_LAUNCH_AGENTS] => {
                    let mut out = String::from("com.apple.Finder.plist\n");
                    for label in &self.installed_agents {
                        out.push_str(label);
                        out.push_str(".plist\n");
                    }
                    say(true, &out)
                }
                [DEFAULTS, "read", domain, key] => {
                    match self
                        .scalar_prefs
                        .borrow()
                        .get(&((*domain).into(), (*key).into()))
                    {
                        Some(v) => say(true, &format!("{v}\n")),
                        None => say(false, ""),
                    }
                }
                [DEFAULTS, "write", domain, key, kind, value] => {
                    wrote();
                    if *domain == OPT_IN_DOMAIN {
                        self.opt_in
                            .borrow_mut()
                            .insert((*key).into(), Some(*value == "true"));
                    } else {
                        let stored = match (*kind, *value) {
                            ("-bool", "true") => "1",
                            ("-bool", "false") => "0",
                            _ => *value,
                        };
                        self.scalar_prefs
                            .borrow_mut()
                            .insert(((*domain).into(), (*key).into()), stored.into());
                    }
                    say(true, "")
                }
                [DEFAULTS, "write", SIRI_DOMAIN, key, xml] => {
                    wrote();
                    let enabled = xml.contains("<true/>");
                    self.siri_shortcuts
                        .borrow_mut()
                        .insert((*key).into(), enabled);
                    say(true, "")
                }
                [DEFAULTS, "write", SYMBOLIC_HOTKEYS_DOMAIN, "AppleSymbolicHotKeys", "-dict-add", id, xml] =>
                {
                    wrote();
                    if self.fail_hotkeys {
                        return Ok(Ran {
                            ok: false,
                            out: String::new(),
                            err: "simulated defaults write failure".into(),
                        });
                    }
                    let enabled = xml.contains("<true/>");
                    self.symbolic_hotkeys
                        .borrow_mut()
                        .insert((*id).into(), enabled);
                    say(true, "")
                }
                [DEFAULTS, "export", OPT_IN_DOMAIN, "-"] => say(true, &self.render_opt_in_xml()),
                [DEFAULTS, "export", SIRI_DOMAIN, "-"] => say(true, &self.render_siri_xml()),
                [DEFAULTS, "export", SYMBOLIC_HOTKEYS_DOMAIN, "-"] => {
                    say(true, &self.render_hotkeys_xml())
                }
                [PLUTIL, "-extract", key_path, "raw", "-o", "-", "-"] => {
                    let needle = if let Some(rest) = key_path.strip_prefix("AppleSymbolicHotKeys.")
                    {
                        rest.strip_suffix(".enabled").unwrap_or(rest)
                    } else {
                        key_path.strip_suffix(".enabled").unwrap_or(key_path)
                    };
                    let tag = format!("<key>{needle}</key><dict><key>enabled</key>");
                    if let Some(pos) = stdin.find(&tag) {
                        let after = &stdin[pos + tag.len()..];
                        if after.starts_with("<false/>") {
                            say(true, "false\n")
                        } else if after.starts_with("<true/>") {
                            say(true, "true\n")
                        } else {
                            say(false, "")
                        }
                    } else {
                        say(false, "")
                    }
                }
                ["/bin/test", "-x", ACTIVATE_SETTINGS] => say(true, ""),
                ["/bin/test", "-f", path] => {
                    let exists = self
                        .system_feature_flags
                        .iter()
                        .any(|domain| *path == format!("{SYSTEM_FEATURE_FLAGS}/{domain}.plist"));
                    say(exists, "")
                }
                ["/bin/test", "-r", path] => {
                    let readable = self
                        .feature_flag_overrides
                        .borrow()
                        .get(*path)
                        .is_some_and(|(_, world_readable)| *world_readable);
                    say(readable, "")
                }
                [PLUTIL, "-extract", key_path, "raw", "-o", "-", path] => {
                    let feature = key_path.strip_suffix(".Enabled").unwrap_or(key_path);
                    let map = self.feature_flag_overrides.borrow();
                    match map.get(*path) {
                        Some((features, true)) => match features.get(feature) {
                            Some(true) => say(true, "true\n"),
                            Some(false) => say(true, "false\n"),
                            None => say(false, ""),
                        },
                        _ => say(false, ""),
                    }
                }
                [SUDO, "-p", _, "/bin/mkdir", "-p", LOCAL_FEATURE_FLAGS] => {
                    wrote();
                    self.passwords_asked.set(self.passwords_asked.get() + 1);
                    if self.password_given {
                        say(true, "")
                    } else {
                        Ok(Ran {
                            ok: false,
                            out: String::new(),
                            err: "sudo: a password is required".into(),
                        })
                    }
                }
                [SUDO, "/bin/chmod", "0755", LOCAL_FEATURE_FLAGS_ROOT, LOCAL_FEATURE_FLAGS] => {
                    wrote();
                    say(self.password_given, "")
                }
                [SUDO, DEFAULTS, "write", plist, feature, "-dict", "Enabled", "-bool", value] => {
                    wrote();
                    if !self.password_given {
                        return say(false, "");
                    }
                    // Real `defaults write` creates 0600 files until `chmod 0644` runs.
                    let mut map = self.feature_flag_overrides.borrow_mut();
                    let entry = map
                        .entry((*plist).to_string())
                        .or_insert_with(|| (BTreeMap::new(), false));
                    entry.0.insert((*feature).to_string(), *value == "true");
                    entry.1 = false;
                    say(true, "")
                }
                [SUDO, PLUTIL, "-convert", "xml1", _] => {
                    wrote();
                    say(self.password_given, "")
                }
                [SUDO, "/bin/chmod", "0644", plist] => {
                    wrote();
                    if !self.password_given {
                        return say(false, "");
                    }
                    if let Some(entry) = self.feature_flag_overrides.borrow_mut().get_mut(*plist) {
                        entry.1 = true;
                        say(true, "")
                    } else {
                        say(false, "")
                    }
                }
                [ACTIVATE_SETTINGS, "-u"] => {
                    wrote();
                    say(true, "")
                }
                [LAUNCHCTL, "print-disabled", "gui/501"] => {
                    let mut out = String::from("\n\tdisabled services = {\n");
                    for (label, is_disabled) in self.disabled.borrow().iter() {
                        let word = match (self.legacy_print_disabled, *is_disabled) {
                            (false, true) => "disabled",
                            (false, false) => "enabled",
                            (true, true) => "true",
                            (true, false) => "false",
                        };
                        out.push_str(&format!("\t\t\"{label}\" => {word}\n"));
                    }
                    out.push_str("\t}\n");
                    say(true, &out)
                }
                [LAUNCHCTL, "disable", target] => {
                    wrote();
                    let label = target.strip_prefix("gui/501/").expect("gui/501 target");
                    self.disabled.borrow_mut().insert(label.into(), true);
                    say(true, "")
                }
                [LAUNCHCTL, "list"] => {
                    let mut out = String::from("PID\tStatus\tLabel\n");
                    for (idx, label) in self.installed_agents.iter().enumerate() {
                        if self.running.borrow().contains(*label) {
                            out.push_str(&format!("{}\t0\t{label}\n", 700 + idx));
                        } else {
                            out.push_str(&format!("-\t0\t{label}\n"));
                        }
                    }
                    say(true, &out)
                }
                ["/usr/bin/osascript", "-l", "JavaScript", "-e", _, bundle] => {
                    wrote();
                    if *bundle == "com.apple.Siri" {
                        self.running.borrow_mut().remove("com.apple.Siri.agent");
                    }
                    say(true, "1\n")
                }
                [LAUNCHCTL, "bootout", target] => {
                    wrote();
                    let label = target.strip_prefix("gui/501/").expect("gui/501 target");
                    if self.sip_enabled {
                        Ok(Ran {
                            ok: false,
                            out: String::new(),
                            err: "Boot-out failed: 150: Operation not permitted while System Integrity Protection is engaged".into(),
                        })
                    } else {
                        self.running.borrow_mut().remove(label);
                        say(true, "")
                    }
                }
                [LAUNCHCTL, "kill", "SIGTERM", target] => {
                    wrote();
                    let label = target.strip_prefix("gui/501/").expect("gui/501 target");
                    // Under SIP, KeepAlive jobs respawn immediately in the current session.
                    if !(self.sip_enabled && self.keep_alive_agents.contains(label)) {
                        self.running.borrow_mut().remove(label);
                    }
                    say(true, "")
                }
                other => panic!("the script ran something this Mac does not know: {other:?}"),
            }
        }

        fn pause(&self) {}
    }

    fn run(mac: &Pretend, words: &[&str]) -> Result<[Outcome; 5], String> {
        let plan = Request::parse(words)
            .and_then(|request| prepare(mac, &request))
            .map_err(|failure| failure.to_string())?;
        Ok(carry_out(mac, &plan))
    }

    fn statuses(outcomes: &[Outcome; 5]) -> [bool; 5] {
        [
            outcomes[0].1.is_ok(),
            outcomes[1].1.is_ok(),
            outcomes[2].1.is_ok(),
            outcomes[3].1.is_ok(),
            outcomes[4].1.is_ok(),
        ]
    }

    #[test]
    fn everything_is_done_and_verified_after_relogin() {
        let mac = pretend();
        let first = run(&mac, &[]).expect("retire runs");
        // Under SIP, KeepAlive agents remain until the next login, and step 5 says so honestly.
        assert_eq!(statuses(&first), [true, true, true, true, false]);
        assert_eq!(mac.passwords_asked.get(), 1);
        let step5_err = first[4].1.as_ref().unwrap_err().to_string();
        assert!(step5_err.contains("com.apple.campo"), "{step5_err}");
        assert!(step5_err.contains("com.apple.corespeechd"), "{step5_err}");
        assert!(step5_err.contains("log out and log back in"), "{step5_err}");

        // opted_out_buddy must stay true; DSID, device, and auto_opt_in must become false.
        assert_eq!(
            mac.opt_in.borrow().get("opted_out_buddy"),
            Some(&Some(true))
        );
        assert_eq!(mac.opt_in.borrow().get("17895751118"), Some(&Some(false)));
        assert_eq!(mac.opt_in.borrow().get("device"), Some(&Some(false)));
        assert_eq!(mac.opt_in.borrow().get("auto_opt_in"), Some(&Some(false)));

        // Screenshot Ask Siri hotkeys (261 and 263) and visual-intelligence-active must be off.
        assert_eq!(mac.symbolic_hotkeys.borrow().get("261"), Some(&false));
        assert_eq!(mac.symbolic_hotkeys.borrow().get("263"), Some(&false));
        assert_eq!(
            mac.scalar_prefs
                .borrow()
                .get(&(
                    "com.apple.screencapture".into(),
                    "visual-intelligence-active".into()
                ))
                .map(String::as_str),
            Some("0")
        );

        // After logging out and back in / rebooting, launchd starts none of the disabled agents.
        mac.relogin();
        let check = run(&mac, &["--check"]).expect("check runs");
        assert_eq!(statuses(&check), [true, true, true, true, true]);

        // Re-running is idempotent, succeeds completely, and does not ask for a password again.
        let again = run(&mac, &[]).expect("second retire runs");
        assert_eq!(statuses(&again), [true, true, true, true, true]);
        assert_eq!(mac.passwords_asked.get(), 1);
    }

    #[test]
    fn bootout_stops_everything_immediately_when_sip_is_off() {
        let mac = Pretend {
            sip_enabled: false,
            ..pretend()
        };
        let first = run(&mac, &[]).expect("retire runs");
        assert_eq!(statuses(&first), [true, true, true, true, true]);
        assert!(mac.running.borrow().is_empty());
    }

    #[test]
    fn check_changes_nothing() {
        let mac = pretend();
        let check = run(&mac, &["--check"]).expect("check runs");
        assert_eq!(statuses(&check), [false, false, false, false, false]);
        assert_eq!(mac.writes.get(), 0);
        // Unretired Mac's step 5 error tells you to run without --check, not just log out.
        let step5_err = check[4].1.as_ref().unwrap_err().to_string();
        assert!(
            step5_err.contains("run this without --check"),
            "{step5_err}"
        );
    }

    #[test]
    fn root_is_sent_back_to_their_own_account() {
        let mac = Pretend {
            account: "root:********:0:0::0:0:System Administrator:/var/root:/bin/sh\n",
            ..pretend()
        };
        let err = run(&mac, &[]).expect_err("root must be refused");
        assert!(err.contains("without sudo"), "{err}");
        assert_eq!(mac.writes.get(), 0);
    }

    #[test]
    fn mistyped_options_are_refused() {
        for words in [
            &["--chekc"][..],
            &["--force"],
            &["--check", "--help"],
            &["extra"],
        ] {
            assert!(Request::parse(words).is_err(), "{words:?}");
        }
        assert_eq!(Request::parse(&[]).ok(), Some(Request::Retire));
        assert_eq!(Request::parse(&["--check"]).ok(), Some(Request::Check));
        assert_eq!(Request::parse(&["--help"]).ok(), Some(Request::Help));
        assert_eq!(Request::parse(&["-h"]).ok(), Some(Request::Help));
    }

    #[test]
    fn one_failure_is_reported_and_the_rest_still_happen() {
        let bad_hotkeys = Pretend {
            sip_enabled: false,
            fail_hotkeys: true,
            ..pretend()
        };
        assert_eq!(
            statuses(&run(&bad_hotkeys, &[]).expect("runs all steps")),
            [true, false, true, true, true]
        );
        let no_password = Pretend {
            sip_enabled: false,
            password_given: false,
            ..pretend()
        };
        assert_eq!(
            statuses(&run(&no_password, &[]).expect("runs all steps")),
            [true, true, false, true, true]
        );
    }

    #[test]
    fn unreadable_feature_flag_plist_fails_check() {
        let mac = pretend();
        assert_eq!(
            statuses(&run(&mac, &[]).expect("retire runs")),
            [true, true, true, true, false]
        );
        mac.relogin();
        let sc_plist = format!("{LOCAL_FEATURE_FLAGS}/ScreenCapture.plist");
        mac.feature_flag_overrides
            .borrow_mut()
            .get_mut(&sc_plist)
            .expect("written")
            .1 = false;
        let check = run(&mac, &["--check"]).expect("check runs");
        assert_eq!(statuses(&check), [true, true, false, true, true]);
        let err = check[2].1.as_ref().unwrap_err().to_string();
        assert!(err.contains("not world-readable"), "{err}");
    }

    #[test]
    fn older_macos_only_targets_agents_and_flags_present_on_disk() {
        let mac = Pretend {
            installed_agents: vec![
                "com.apple.Siri.agent",
                "com.apple.assistantd",
                "com.apple.corespeechd",
            ],
            system_feature_flags: vec![],
            sip_enabled: false,
            legacy_print_disabled: true,
            running: RefCell::new(
                ["com.apple.Siri.agent", "com.apple.assistantd"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            ),
            ..pretend()
        };
        let outcomes = run(&mac, &[]).expect("runs on older macOS");
        assert_eq!(statuses(&outcomes), [true, true, true, true, true]);
        assert_eq!(mac.passwords_asked.get(), 0);
        assert!(outcomes[2]
            .1
            .as_ref()
            .unwrap()
            .contains("not present on this macOS version"));
        assert!(outcomes[3]
            .1
            .as_ref()
            .unwrap()
            .contains("3 of 3 Siri launch agents"));
        assert!(!mac.disabled.borrow().contains_key("com.apple.campo"));
    }

    #[test]
    fn empty_launch_agents_directory_fails_explicitly() {
        let mac = Pretend {
            installed_agents: vec![],
            ..pretend()
        };
        let err = run(&mac, &["--check"]).expect_err("must fail loudly");
        assert!(err.contains("none of the expected Siri plists"), "{err}");
        assert_eq!(mac.writes.get(), 0);
    }

    #[test]
    fn parses_real_opt_in_plist_and_ignores_nested_keys() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>17895751118</key>
	<true/>
	<key>nested</key>
	<dict>
		<key>999999</key>
		<true/>
	</dict>
	<key>opted_change_os_version</key>
	<string>26.4.1</string>
	<key>opted_out_buddy</key>
	<true/>
</dict>
</plist>"#;
        let parsed = parse_plist_top_level_bools(xml);
        assert_eq!(parsed.get("17895751118"), Some(&Some(true)));
        assert_eq!(parsed.get("nested"), Some(&None));
        assert!(!parsed.contains_key("999999"));
        assert_eq!(parsed.get("opted_change_os_version"), Some(&None));
        assert_eq!(parsed.get("opted_out_buddy"), Some(&Some(true)));
        assert_eq!(
            opt_in_keys_to_disable(&parsed),
            vec!["device", "auto_opt_in", "17895751118"]
        );
        assert_eq!(
            opt_in_problems(&parsed),
            vec!["device", "auto_opt_in", "17895751118"]
        );
        assert!(parse_plist_top_level_bools("<plist><dict/></plist>").is_empty());
    }

    #[test]
    fn parses_modern_and_legacy_launchctl_print_disabled() {
        let sample = r#"
	disabled services = {
		"com.apple.campo" => disabled
		"com.apple.Siri.agent" => enabled
		"com.apple.assistantd" => true
		"com.apple.corespeechd" => false
	}
"#;
        let table = parse_disabled_table(sample);
        assert_eq!(table.get("com.apple.campo"), Some(&true));
        assert_eq!(table.get("com.apple.Siri.agent"), Some(&false));
        assert_eq!(table.get("com.apple.assistantd"), Some(&true));
        assert_eq!(table.get("com.apple.corespeechd"), Some(&false));
    }

    #[test]
    fn parses_launchctl_list_running_jobs_only() {
        let sample = "PID\tStatus\tLabel\n755\t0\tcom.apple.campo\n-\t0\tcom.apple.siriappintentsd\n0\t0\tcom.apple.zero\n";
        let running = parse_running_jobs(sample);
        assert!(running.contains("com.apple.campo"));
        assert!(!running.contains("com.apple.siriappintentsd"));
        assert!(!running.contains("com.apple.zero"));
        assert!(!running.contains("Label"));
    }

    #[test]
    fn only_an_ordinary_account_is_a_person() {
        let person = Person::parse(pretend().account).expect("an ordinary account");
        assert_eq!((person.uid, person.home), (501, "/Users/someone".into()));
        assert_eq!(Person::parse("someone:501"), None);
    }
}
