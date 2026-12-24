# Contributing to DevDisk

Thank you for helping. Bug reports, ideas, documentation, tests on other Macs and code are all
welcome. If you would rather give money, see [Contribute](README.md#contribute) in the README.

## Before you start

- **Bug or idea:** open an [issue](https://github.com/PretInnov-Inc/DevDisk/issues). Remove
  private paths and names from logs and screenshots.
- **Security problem, or DevDisk removed something it should not have:** follow
  [SECURITY.md](SECURITY.md).
- **Larger change:** open an issue first, so we can agree on the approach.

## Develop

[Install](README.md#install) lists what you need.

```bash
npm ci
npm run tauri dev
```

## Check

```bash
npx tsc --noEmit
npm test
cd src-tauri && cargo test --lib
```

Some Rust tests read the Mac they run on and expect Homebrew or a fan, so they can fail on
another machine. Say so in the pull request if that happens. Four tests are ignored by
default: two use the real Trash with throwaway files, one prints the uninstall plans and one
the updates of your Mac. None of the four removes your own files or installs anything.

## Rules that must not break

A change that breaks one of these will not be merged:

- `src-tauri/src/actions/guard.rs` alone decides what may be removed; `actions/mod.rs` alone removes user files.
- `src-tauri/src/system/admin.rs` alone removes system files, by task id. It never accepts a path.
- What a running program has open is left alone, checked again right before removing (`inventory/in_use.rs`).
- A backup drive is never searched or cleaned (`inventory/artifacts.rs`, `volume_role`).
- An app's name alone never proves that a file is its own (`uninstall/owner.rs`). Unproven files are never ticked.
- `sfltool dumpbtm` shows an administrator prompt, so it runs only when the user asks (`system/startup.rs`).
- The background check only measures. It never removes anything (`background.rs`).
- The one thing done without asking is installing updates, and only what `updates/policy.rs` allows: no databases, no big version steps, nothing that is running, nothing that needs a password.
- Before an update nobody watches, Homebrew is asked what else it would change. If the answer is unclear or touches any of the above, nothing is installed (`updates/mod.rs`).
- Homebrew always runs with `HOMEBREW_NO_INSTALL_CLEANUP=1`: an update must never turn into a cleaning.
- AI can explain a row or make it stricter. It never ticks a row, names a file or starts anything.
- A live run always shows the full list first (`src/components/Dialogs.tsx`).

## Where things are

- `src/lib/junk.ts`: turns every scan into one list of sections. Add a new kind of junk here.
- `src/lib/once.ts`: makes sure nothing is listed twice.
- `src/lib/intent.ts`: what a typed message means. Add phrases here, with a line in `intent.test.ts`.
- `src/lib/scans.tsx`: scan results and ticks, shared by all pages.
- `src/styles.css`, `src/components/ui.tsx`, `Icon.tsx`: the design. Yellow always means "can go".
- `src-tauri/src/uninstall/`: finding apps, whose file is whose, removing.
- `src-tauri/src/updates/`: `sources.rs` asks what is new, `policy.rs` decides what goes by itself, `mod.rs` installs.
- `src-tauri/src/background.rs`: menu bar icon, its panel, opening at login, notices.
- `src-tauri/src/ai/litellm.rs`: the providers and DevDisk's own copy of LiteLLM. Add a provider to the table there.
- `design/make_icon.py`: draws the app icon.

## Pull requests

1. Fork the repository and make a branch.
2. Keep the change to one topic. Add a test when you change what may be removed or updated.
3. Run the checks above.
4. Open the pull request and tick the [Contributor License Agreement](CLA.md) box. You keep
   the copyright to your work; the agreement lets us offer DevDisk under the AGPL and under
   commercial licenses.
