# deshitify-mac-scripts

*AI-generated text: model Claude Opus 5.6; reasoning effort unavailable (not exposed by the harness).*

`retire-finder` turns off Finder and Spotlight on a Mac that has replacements for both, and keeps Finder away after a reboot.

## First, get another launcher

**Once this has run, Spotlight can't find your apps any more.** Install another launcher and open a few apps with it before you start.

It has to be one that doesn't use Spotlight's index, because the script turns that index off:

| Launcher | Works without Spotlight's index? |
| --- | --- |
| [McMonad](https://github.com/cognivore/mcmonad)'s launcher (`Option+P`) | Yes, it reads the application folders itself. It comes with a whole tiling window manager and needs macOS Tahoe or later. |
| Alfred | No, [it finds apps through the same index](https://alfredapp.com/help/troubleshooting/indexing). The script refuses it. |
| Raycast | [File search needs the index](https://manual.raycast.com/file-search). We haven't tested whether it still finds apps. |

You also need another file manager, such as Commander One. The script asks for both by name and stops, changing nothing, if either isn't installed. It can't tell whether your launcher really works without the index, so check that yourself.

## Run it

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

## What you lose

- Icons on the desktop, because Finder draws them.
- Search in Mail and in Finder, and in any other app that uses Spotlight's index.

## What stays

- **Finder can come back.** Opening a plain folder (`open some-folder`), the Trash or AirDrop starts it, and macOS won't let another app take that over. It stays until you quit it or next log in.
- **Command+Space still opens Spotlight.** Turn that off in System Settings > Keyboard > Keyboard Shortcuts > Spotlight, and give the keys to your launcher if you like. If your launcher's own shortcut opens Spotlight, look for a rule in a key remapper such as Karabiner.

## Undo it

```sh
launchctl bootout gui/$(id -u)/io.github.cognivore.finder-retired
rm ~/Library/LaunchAgents/io.github.cognivore.finder-retired.plist
defaults delete -g NSFileViewer
defaults delete com.apple.finder QuitMenuItem
sudo mdutil -a -i on
open -a Finder
```

Spotlight then rebuilds its index, which can take a while.

## Tested on

macOS 27.3 on Apple silicon, with McMonad and Commander One. Not tested yet: a reboot, Intel Macs and older versions of macOS.

## Change it

`nix develop` gives you the tools. `nix flake check` runs the formatter, the linter and the tests, which use a pretend Mac and touch nothing on yours.
