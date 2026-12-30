# Build and verify on Windows

Use Rust stable with the x64 MSVC toolchain, Visual Studio C++ Build Tools and the Windows SDK. Run in a Developer PowerShell session with `rc.exe` on PATH.

```powershell
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
.\build.ps1
.\target\release\gateway-switch.exe --ui-smoke
```

The release executable is `target\release\gateway-switch.exe`. For GNU builds, install MinGW-w64 with `windres`, add the Rust target `x86_64-pc-windows-gnu`, then run `cargo build --locked --release --target x86_64-pc-windows-gnu`.

## Additional checks

- In an interactive desktop session, exit all existing instances and run `cargo test --locked --test windows -- --ignored`. The test expects at least one visible network adapter. It uses a temporary settings directory and checks profile editing, cancellation, tray behavior and preferences. It does not apply network changes.
- In an elevated Windows session, `cargo test --locked build_sign_in_definition_without_registering_it -- --ignored` constructs the Task Scheduler definition in memory. It does not register a task. Wine lacks some of these COM methods.
- To regenerate the documentation images, run `cargo test --locked render_documentation -- --ignored` with a display. The app renders synthetic snapshots using RFC 5737 documentation addresses to `target/*.ppm`. Export them as PNGs without metadata. Never substitute screenshots of a real network.
- Before relying on failover, test the actual address changes on a recoverable local Windows PC. Verify both gateway choices, DNS policies, DHCP restoration, a temporary outage, and an unavailable main router. Check unrelated adapters using `ipconfig /all` and `route print -4`. Keep those outputs private.
- Test administrator sign-in on Windows, including after sleep and on battery. Confirm that the task runs once at sign-in, that switching to Off removes it, and that cancelling authorization leaves monitoring inactive.

Back to [简体中文](../README.md) · [English](../README.en.md)
