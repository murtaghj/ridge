# Developing Ridge

## Keep the core portable

Implement shared behavior once in Rust. Isolate operating-system differences
behind small interfaces so a new platform can reuse the same feature.

- Keep decisions, state transitions and data formats in shared code. Pass
  ordinary Rust values across the platform boundary.
- Put native API calls in `src/platform/` or a focused platform module next
  to the feature. Keep `#[cfg]` switches close to those implementations
  and scope OS-specific dependencies to the relevant target in `Cargo.toml`.
- When a native capability is missing, provide a portable fallback where
  practical. Otherwise make the limitation clear and keep the rest of the
  feature usable. Never weaken a security check to provide a fallback.
- Test shared behavior independently of native APIs. Exercise the fallback
  and check builds on macOS and Linux. See [Testing Ridge](docs/beta-checks.md).

For example, Ridge decides when a tab is working in shared code.
[`TabSpinners`](src/platform/mod.rs) provides native animation where
available. Elsewhere Ridge draws the spinner itself.

[`src/updates.rs`](src/updates.rs) handles release discovery, version
comparison and update preferences for all platforms. When adding an
installer, keep signature verification in shared Rust. Isolate package
installation and relaunch behind the platform interface.
