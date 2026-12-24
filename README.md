<p align="center"><img src="design/icon.png" width="128" alt="DevDisk icon"></p>
<h1 align="center">DevDisk</h1>
<p align="center">Clean, uninstall and look after a developer's Mac.</p>
<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="License: AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/macOS-14%2B-lightgrey" alt="macOS 14 or later">
  <a href="CONTRIBUTING.md"><img src="https://img.shields.io/badge/contributions-welcome-brightgreen" alt="Contributions welcome"></a>
</p>

DevDisk finds and removes junk on a Mac: system and user files, developer caches,
project build folders and macOS system files, on every connected drive. It is built with
Tauri 2, Rust and React, by [PretInnov Technologies](https://pretinnov.com/).

> **Early version (0.1.0).** DevDisk removes files and updates software. Read the list it
> shows before you confirm, and keep a backup. It comes with no warranty.

## What it does

| Page | What it does |
|---|---|
| Home | Every drive, and what was found. |
| Assistant | Say what you want ("free up 20 GB", "clean everything except Docker"). It checks, shows a list and asks. |
| System & User | App caches, logs, temporary files, browsers, downloads, installers, administrator tasks. |
| Developer | Package manager caches, Xcode, project build folders, toolchains, AI models, leftovers. |
| Large files, Duplicates, Disk map | Your own files. |
| Apps | Removes an app with everything it left. Shows why each file belongs to it. |
| Updates | What is new from Homebrew, the App Store, npm, pnpm, macOS and for other apps. |
| Startup & permissions | What starts by itself (add, edit, switch, remove) and what apps may use (take back). |
| Status, Repairs, History, Settings | The state of the Mac, repairs, "Put back", preferences. |
| Menu bar icon | Free space, junk found, shortcuts. DevDisk stays there when the window is closed. |

## How it keeps your files safe

- Cleaning always shows the full list first and waits for your confirmation.
- Files usually go to the Trash, and History can put back whatever is still there. Clean
  commands of tools such as npm, administrator tasks and "erase" options delete for good.
- What a running program has open is left alone, and checked again right before removing.
- A Time Machine drive is never searched or cleaned.
- An app's name alone never proves that a file belongs to it. Unproven files are never ticked.
- The background check only measures. It never removes anything.
- AI is optional. It can explain a row or make it stricter, but never ticks a row, names a
  file or starts anything.

**Updates are the one thing DevDisk does without asking.** By default it checks daily and
installs security updates and new versions of tools you installed yourself. It skips
databases, big version steps, anything running and anything that needs a password. Switch it
off under Settings → Updates → "Install without asking".

## Install

There is no ready-made download yet, so build it from source. You need:

- macOS 14 or later (developed on Apple Silicon; not tested on Intel)
- Xcode Command Line Tools: `xcode-select --install`
- [Rust](https://rustup.rs/) and [Node.js](https://nodejs.org/) 24 or later
- [Homebrew](https://brew.sh/) and [Mole](https://github.com/tw93/Mole). DevDisk's setup
  screen can install Mole for you.

```bash
git clone https://github.com/PretInnov-Inc/DevDisk.git
cd DevDisk
npm ci
npm run tauri build -- --bundles app
```

The app is then in `src-tauri/target/release/bundle/macos/DevDisk.app`. Move it to
Applications and give it Full Disk Access in System Settings → Privacy & Security. The build
is not notarized by Apple.

## Contribute

DevDisk gets better with your help, in work or in money.

**With work.** Report a bug, suggest a feature, improve the docs, test on another Mac or
send a pull request. [CONTRIBUTING.md](CONTRIBUTING.md) explains how to start.

**With a donation.** Donations pay for development time, test hardware and an Apple Developer
account for signed downloads. Write to
[pretinnovofficial@gmail.com](mailto:pretinnovofficial@gmail.com?subject=DevDisk%20donation)
and we will send you the details.

A star on GitHub helps other people find the project.

## License

Copyright © 2026 PretInnov Technologies.

DevDisk is open source under the [GNU Affero General Public License v3.0](LICENSE), with the
attribution term in [NOTICE](NOTICE). In short: you may use, change and share it, also at
work. If you distribute it or a changed version, or let people use a changed version over a
network, you must offer them the source under the same license and keep our credit.

### Commercial license

Want to put DevDisk in a closed-source product, or ship it without the AGPL's conditions?
We offer a separate commercial license. See [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md) or
write to [pretinnovofficial@gmail.com](mailto:pretinnovofficial@gmail.com?subject=DevDisk%20commercial%20license).

## Credits

Created and maintained by **[PretInnov Technologies](https://pretinnov.com/)**. If you build
on DevDisk, please credit it like this:

> Based on [DevDisk](https://github.com/PretInnov-Inc/DevDisk) by [PretInnov Technologies](https://pretinnov.com/).

DevDisk relies on [Mole](https://github.com/tw93/Mole) by tw93, which it runs as a separate
program, and on [Tauri](https://tauri.app/), [React](https://react.dev/) and, for the
optional AI features, [LiteLLM](https://github.com/BerriAI/litellm). DevDisk is not
affiliated with these projects.
