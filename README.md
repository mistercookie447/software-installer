# Software Installer

A small Windows program with checkboxes that installs what you tick, using winget.
The list is loaded from `https://www.herrhebeler.de/assets/programs.json`. `programs.json` in here is a copy of it
that gets built into the exe, for when there is no internet. Download it again before a new build.

A second program, `install-certificate.exe`, makes Windows trust everything signed with the herrhebeler.de
certificate, or removes it again. It reads the certificate from its own signature, so it only works signed.

Build on Windows: `cargo build --release`, then sign the two programs in `target/release` and copy them
to `static/assets/` in the website's repo. A changed list does not need a new build.

| Entry | Meaning |
| --- | --- |
| `"id": "KDE.Krita"` | winget ID, find it with `winget search krita` |
| `"url": "https://..."` | not in winget, only opens the download page |
| `"direct": "flstudio"` | fixed official installer, defined in `src/list.rs` |
| `"basic": true` | ticked by default |
| `"user": true` | installs per user, without admin rights |
