# deshitify-mac-scripts

*AI-generated text: originally Claude Opus 5.6; `retire-siri` added with Gemini.*

Scripts to turn off unwanted macOS services without disabling System Integrity Protection (SIP):

- **`retire-finder`** — turns off Finder and Spotlight indexing on a Mac that has replacements for both, and keeps Finder away after a reboot.
- **`retire-siri`** — turns off Siri, Siri AI (`Siri AI.app`), Apple Intelligence, Screenshot Visual Intelligence ("Ask Siri" in Screenshots), Siri shortcuts/suggestions, and all Siri user launch agents.

---

## `retire-siri`

Turns off Siri, Siri AI (`com.apple.campo`), Apple Intelligence opt-in, Screenshot Visual Intelligence ("Ask Siri" / `Press ⌘ for Visual Intelligence` in Screenshots), Siri keyboard shortcuts, dictation, Siri suggestions, and every Siri-related user launch agent present on the Mac. Works with SIP enabled.

### Run it

With [Nix](https://nixos.org/download/) (flakes enabled):

```sh
nix run github:cognivore/deshitify-mac-scripts#retire-siri
```

With [Homebrew](https://brew.sh):

```sh
brew install rust-script
git clone https://github.com/cognivore/deshitify-mac-scripts
cd deshitify-mac-scripts
./retire-siri.rs
```

Don't put `sudo` in front: the script asks for your password only at the Screenshot Visual Intelligence feature-flag step (and skips it if already set or absent on older macOS).

It does five things, and prints `OK` or `FAIL` for each:

1. Sets Siri, voice trigger, menu bar icon, lock-screen Siri, Type to Siri, dictation, Siri iCloud sync, Siri data sharing, Look Up suggestions, Screenshot Visual Intelligence active state (`com.apple.screencapture visual-intelligence-active`) and Apple Intelligence opt-in (including your Apple Account DSID key) to off in user defaults.
2. Disables the Ask Siri (`164`), Type to Siri (`176`), Ask Siri about selected area (`261`, `Cmd+Shift+6`) and Ask Siri about active window (`263`, `Cmd+Shift+Space`) symbolic hotkeys and reloads keyboard shortcuts.
3. Disables Screenshot Visual Intelligence (`ScreenCapture/VisualIntelligence`, `VisualIntelligence/MacScreenCapture`, and `Tamale/DaemonEnabled`) via world-readable XML feature-flag overrides in `/Library/Preferences/FeatureFlags/Domain/`. This affects everyone who uses the Mac and removes "Ask Siri" / `Press ⌘ for Visual Intelligence` from Screenshots after a reboot.
4. Runs `launchctl disable` on every Siri, Siri AI, CoreSpeech, VoiceShortcuts, Apple Intelligence and suggestions LaunchAgent present in `/System/Library/LaunchAgents` for your `gui/<uid>` domain.
5. Stops running Siri processes in the current session.

**Reboot afterwards.** A reboot applies the Screenshot Visual Intelligence feature-flag overrides and clears already-loaded `KeepAlive` agents (`com.apple.campo` / `Siri AI.app` and `com.apple.corespeechd`), which macOS refuses to unload mid-session while SIP is enabled. Step 5 reports them honestly until then. After rebooting, `launchd` skips every disabled agent completely.

To verify afterwards (or inspect before changing anything), use `--check`:

```sh
nix run github:cognivore/deshitify-mac-scripts#retire-siri -- --check
```

### What you lose

- Siri, "Siri" / "Hey Siri" voice trigger, Type to Siri, the Siri menu bar icon, and Siri keyboard shortcuts (including Screenshot "Ask Siri" shortcuts `Cmd+Shift+6` and `Cmd+Shift+Space`).
- "Ask Siri" / Visual Intelligence inside Screenshots (`Cmd+Shift+4` / `Cmd+Shift+5` and pressing `⌘` during capture); regular screenshots and screen recordings keep working normally.
- Apple Intelligence features (Siri AI, Writing Tools, Visual Intelligence, Genmoji, Image Playground).
- macOS Dictation (`corespeechd`, `DictationIM`, `speechmaintenanced`).
- Siri Suggestions (`suggestd`, `siriinferenced`) and Look Up / Spotlight web suggestions (`parsecd`; local Dictionary keeps working).
- Siri Shortcuts / VoiceShortcuts background triggers (`siriactionsd`).
- **On macOS 27+:** Apple merged Spotlight's search bar into `Siri AI.app` (`com.apple.campo`), so disabling `com.apple.campo` also removes the built-in Spotlight bar. Have another launcher ready (such as [McMonad](https://github.com/cognivore/mcmonad)'s) if you use `Cmd+Space`.

### What stays

- `/System/Applications/Siri.app`, `/System/Applications/Siri AI.app` and `/System/Library/CoreServices/Siri.app` remain on the read-only Signed System Volume.
- `com.apple.corespeechd_system` remains in the SIP-protected `system` launchd domain (it sits idle once your user-session `com.apple.corespeechd` is disabled).
- Accessibility speech synthesis (`say`, VoiceOver) is untouched.
- Major macOS updates can re-enable defaults or introduce new launch agents; re-run `--check` after updating.

### Undo it

Re-enable the launch agents (only the ones present on your Mac take effect):

```sh
for agent in \
  com.apple.Siri.agent com.apple.SiriNCService com.apple.campo \
  com.apple.assistantd com.apple.assistant_service com.apple.assistant_cdmd \
  com.apple.corespeechd com.apple.siriactionsd com.apple.siriknowledged \
  com.apple.siriinferenced com.apple.sirittsd com.apple.SiriTTSTrainingAgent \
  com.apple.siriappintentsd com.apple.siriusergroundingd \
  com.apple.intelligenceflowd com.apple.intelligencecontextd \
  com.apple.intelligenceplatformd com.apple.intelligencetasksd \
  com.apple.generativeexperiencesd com.apple.GenerativeFunctions.agentstored \
  com.apple.visualintelligenced com.apple.suggestd com.apple.parsecd \
  com.apple.parsec-fbf com.apple.speechmaintenanced com.apple.DictationIM
do
  launchctl enable "gui/$(id -u)/$agent"
done
```

Clear the preferences and reload shortcuts, then log out and back in (or reboot), and re-enable Siri, Apple Intelligence or Siri's keyboard shortcut in System Settings if you want them back:

```sh
defaults delete com.apple.assistant.support "Assistant Enabled"
defaults delete com.apple.assistant.support "Dictation Enabled"
defaults delete com.apple.assistant.public "Dictation Enabled"
defaults delete com.apple.assistant.backedup "Cloud Sync Enabled"
defaults delete com.apple.Siri StatusMenuVisible
defaults delete com.apple.Siri UserHasDeclinedEnable
defaults delete com.apple.Siri VoiceTriggerUserEnabled
defaults delete com.apple.Siri LockscreenEnabled
defaults delete com.apple.Siri TypeToSiriEnabled
defaults delete com.apple.Siri GMSignedUp
defaults delete com.apple.Siri KeyboardShortcutSAE
defaults delete com.apple.Siri KeyboardShortcutPreSAE
defaults delete com.apple.lookup.shared LookupSuggestionsDisabled
defaults delete com.apple.HIToolbox AppleDictationAutoEnable
defaults delete com.apple.screencapture visual-intelligence-active
defaults delete com.apple.CloudSubscriptionFeatures.optIn
sudo defaults delete /Library/Preferences/FeatureFlags/Domain/ScreenCapture.plist VisualIntelligence
sudo defaults delete /Library/Preferences/FeatureFlags/Domain/VisualIntelligence.plist MacScreenCapture
sudo defaults delete /Library/Preferences/FeatureFlags/Domain/Tamale.plist DaemonEnabled
/System/Library/PrivateFrameworks/SystemAdministration.framework/Resources/activateSettings -u
```

---

## `retire-finder`

`retire-finder` turns off Finder and Spotlight on a Mac that has replacements for both, and keeps Finder away after a reboot.

### First, get another launcher

**Once this has run, Spotlight can't find your apps any more.** Install another launcher and open a few apps with it before you start.

It has to be one that doesn't use Spotlight's index, because the script turns that index off:

| Launcher | Works without Spotlight's index? |
| --- | --- |
| [McMonad](https://github.com/cognivore/mcmonad)'s launcher (`Option+P`) | Yes, it reads the application folders itself. It comes with a whole tiling window manager and needs macOS Tahoe or later. |
| Alfred | No, [it finds apps through the same index](https://alfredapp.com/help/troubleshooting/indexing). The script refuses it. |
| Raycast | [File search needs the index](https://manual.raycast.com/file-search). We haven't tested whether it still finds apps. |

You also need another file manager, such as Commander One. The script asks for both by name and stops, changing nothing, if either isn't installed. It can't tell whether your launcher really works without the index, so check that yourself.

### Run it

With [Nix](https://nixos.org/download/) (flakes enabled):

```sh
nix run github:cognivore/deshitify-mac-scripts -- --launcher MCMonad --file-manager "Commander One"
```

With [Homebrew](https://brew.sh):

```sh
brew install rust-script
git clone https://github.com/cognivore/deshitify-mac-scripts
cd deshitify-mac-scripts
./retire-finder.rs --launcher MCMonad --file-manager "Commander One"
```

Use the names of your own apps. Don't put `sudo` in front: the script asks for your password at the one step that needs it.

It does three things, and prints `OK` or `FAIL` for each:

1. Adds a Quit item to Finder's menu and sends "Reveal in Finder" to your file manager.
2. Quits Finder, and installs a small launch agent that quits it again at every login.
3. Turns off Spotlight indexing on every volume. This affects everyone who uses the Mac.

To see what holds without changing anything, for example after a reboot, use `--check` on its own:

```sh
nix run github:cognivore/deshitify-mac-scripts -- --check
```

### What you lose

- Icons on the desktop, because Finder draws them.
- Search in Mail and in Finder, and in any other app that uses Spotlight's index.

### What stays

- **Finder can come back.** Opening a plain folder (`open some-folder`), the Trash or AirDrop starts it, and macOS won't let another app take that over. It stays until you quit it or next log in.
- **Command+Space still opens Spotlight.** Turn that off in System Settings > Keyboard > Keyboard Shortcuts > Spotlight, and give the keys to your launcher if you like. If your launcher's own shortcut opens Spotlight, look for a rule in a key remapper such as Karabiner.

### Undo it

```sh
launchctl bootout gui/$(id -u)/io.github.cognivore.finder-retired
rm ~/Library/LaunchAgents/io.github.cognivore.finder-retired.plist
defaults delete -g NSFileViewer
defaults delete com.apple.finder QuitMenuItem
sudo mdutil -a -i on
open -a Finder
```

Spotlight then rebuilds its index, which can take a while.

---

## Tested on

macOS 27.3 on Apple silicon, with McMonad and Commander One. Not tested yet: a reboot, Intel Macs and older versions of macOS.

## Change it

`nix develop` gives you the tools. `nix flake check` runs the formatter, the linter and the tests for every script, which use a pretend Mac and touch nothing on yours.
