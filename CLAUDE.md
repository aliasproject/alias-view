# Alias View: notes for agents

aliasOS's picture, video and music viewer: Rust, drawn on the CPU straight onto Wayland, no toolkit. Startup speed and an idle that never wakes are the point (README, "How it's fast"): a change that adds a thread, a timer, a dependency or startup time needs numbers in its PR.

## Every key has an accessibility action and a test

- A new key or button goes in the accessibility tree with a name. A control that isn't drawn is a button in "Viewer actions" (`Do` in `src/a11y.rs`), running the same code as the key (`App::perform`).
- Add its row to `ui::KEYS` or `ui::PLAYER_KEYS`, and its action to `every_key_in_the_lists_has_an_action_in_the_tree` (`src/app.rs`), which fails until both are there. Test what it does in `each_action_does_what_its_key_does`, and press it in `tests/a11y.py`.
- Keep a disabled action's click in the tree. libatspi reads a node's interfaces once, so one added later is never seen.

## Run it only in an isolated session

- `cargo build --release && python3 -B tests/a11y.py` opens the real viewer safely: headless compositor, private buses, scratch folders. Extend it to try something in the window.
- **Never open the viewer on the live desktop**, or send the desktop synthetic input.
- **Never use the live accessibility bus.** `dbus-run-session` alone isn't enough: the accessibility launcher it starts replaces the desktop's own socket. `tests/harness/isolate.py` gives the run its own `XDG_RUNTIME_DIR` and checks the desktop's sockets afterwards.
- **Delete really moves files.** Set `ALIAS_VIEW_TEST_SESSION=1` and a scratch `XDG_DATA_HOME`, on the same disk as the test pictures (README, "Test sessions").
- Read the time through `src/clock.rs`, so `ALIAS_FAKE_NOW` holds. Clippy refuses `SystemTime::now` anywhere else.

## Checks

- `make check` (tests, and clippy with warnings as errors), `cargo fmt --check` and `design/build --check`.
- **CI stays on GitHub-hosted runners.** The repo is public, and the org's self-hosted runners take private repos only.
- Build output goes in `~/.cache`, not `/tmp`: set `CARGO_TARGET_DIR` there for a worktree.
