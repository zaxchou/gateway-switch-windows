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
- For a repeatable standby stress check, run `cargo test --locked standby_soak -- --ignored --nocapture`. This runs 1,000 worker cycles with a nonexistent adapter and prints the test process working set in bytes every 50 cycles. It skips the timer delay, never applies a plan and does not exercise a live gateway. Compare the trend after warmup separately from release executable measurements.
- In an elevated Windows session, `cargo test --locked build_sign_in_definition_without_registering_it -- --ignored` constructs the Task Scheduler definition in memory. It does not register a task. Wine lacks some of these COM methods.
- To regenerate the documentation images, run `cargo test --locked render_documentation -- --ignored` with a display. The app renders synthetic snapshots using RFC 5737 documentation addresses to `target/*.ppm`. Export them as PNGs without metadata. Never substitute screenshots of a real network.
- Before relying on failover, test the actual address changes on a recoverable local Windows PC. Verify both gateway choices, DNS policies, DHCP restoration, a temporary outage, and an unavailable main router. Check unrelated adapters using `ipconfig /all` and `route print -4`. Keep those outputs private.
- For failback, start with the alternate active and both switches enabled. Stop forwarding while keeping the NAS responsive on the LAN. Verify the app stays on the main router until forwarding works for three consecutive polls. Check DNS in both modes and confirm the temporary probe routes disappear. Repeat with a manual switch, failed probe, resume and relaunch while on the main router. Verify that failback never overrides a manual choice.
- With a saved profile and no active watch, try both Failover and Preferences → Start at sign-in → Administrator. Cancel at UAC and in the confirmation dialog and verify the original settings remain. Confirm both options and verify the sign-in task and protected adapter. Check that Failover only preserves Standard or Off and that task registration failure reports partial success.
- Test administrator sign-in on Windows, including after sleep and on battery. Confirm that the task runs once at sign-in, that switching to Off removes it, and that cancelling authorization leaves monitoring inactive.

## Icon assets

Normal builds use the checked-in `gateway.ico` and `assets/icons/glyphs.a8`. The ICO contains 16 PNG frames from 16 to 256 pixels. The sidebar, refresh and About masks use the glyph order in `assets/icons/build.mjs`. They cover 100%, 125%, 150%, 175%, 200%, 250% and 300% scaling.

To regenerate after editing the artwork, run `node assets/icons/build.mjs` with Node.js, Inkscape and ImageMagick 7 on PATH. The script also refreshes the logo in the README banner. Keep the MIT attribution in `THIRD-PARTY.txt` when distributing the app. Set `GWS_DOC_SCALE` to one of the percentages above as an integer to test a particular scale with `render_documentation`. The default is 200.

## Publishing on GitHub

Publish stable releases by default. The attachment workflow checks for a private draft with the pre-release flag set while the assets are being prepared.

1. Wait for the Windows build on the intended main commit to pass. Create a draft using `gh release create "$tag" --draft --prerelease --target "$sha"` with the version tag and full commit SHA.
2. Run `gh workflow run attach.yml --ref main -f run="$run" -f tag="$tag"` with the successful build run ID. Verify the attached ZIP, SHA-256 and version before publication.
3. Publish with `gh release edit "$tag" --draft=false --prerelease=false --latest --notes-file notes.md`. Only use `--prerelease --latest=false` instead when a preview was explicitly requested.
4. Verify the public [latest release](https://github.com/zaxchou/gateway-switch-windows/releases/latest), the tag target and the downloaded file digest. Confirm that the updater with previews disabled sees the new stable version.

## Update package checks

Use a numeric tag such as `v4.2.0`. Keep the Cargo version, the version resource in `icon.rc` and the tag in sync. Attach a single `GatewaySwitch-4.2.0-windows-x64.zip` for that version with `gateway-switch.exe` at the root. Use Store or Deflate. Both the ZIP and the executable must fit within 8 MiB each. GitHub must report a SHA-256 digest for the uploaded asset. Preserve the `--updated` startup handshake across releases.

For the optional offline regression test, set `GWS_FIXTURES` to a writable test directory containing `feed.json` (a GitHub release list with v4.1.3 as its newest entry), `public.zip` (the matching GitHub asset) and its extracted `gateway-switch.exe`. Run `cargo test --locked published_package -- --ignored`. The test checks tampering, version mismatch, backup collisions, rollback and replacement on temporary files.

Before release, verify the upgrade from an earlier updater-enabled build on Windows with normal and administrator startup. Check visible and tray-only restarts, an unwritable folder and a network outage. Confirm that changing update preferences during a download prevents installation.

Back to [简体中文](../README.md) · [English](../README.en.md)
