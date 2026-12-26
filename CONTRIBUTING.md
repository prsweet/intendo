# Working on Intendo

Start with [docs/intendo](./docs/intendo/README.md): what the app does, which part owns what, how it
looks, and how the code is written. [docs/intendo/maintaining](./docs/intendo/README.md#keeping-up-with-zed) covers the editor that it is built into.

- **Build it** as described in [building.md](./docs/intendo/building.md).
- **Check what you changed** with `./script/check-crates <crate>...`, and try it in the app.
- **Say what was wrong and why this is the fix**, one thing in each pull request.
- **Is it a bug of Zed's?** Intendo is built on [Zed](https://github.com/zed-industries/zed). What
  also goes wrong there is best fixed there, and comes to Intendo with its next update.
- **Use agents if you like**, and stand by every line as if it were your own.

What you contribute is under the licence of the files that you change: GPL-3.0-or-later for most, and
Apache-2.0 where marked.
