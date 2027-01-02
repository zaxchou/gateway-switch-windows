# Gateway Switch Windows

## Delivery

- For completed changes in the maintainer's checkout of `zaxchou/gateway-switch-windows`, run the relevant checks, commit only the intended files, and push to `origin/main` without waiting for a separate push request. Follow any explicit instructions for the current task that change this workflow.
- Verify the remote first. Preserve other work, never force-push, and keep local settings, private addresses, credentials and machine-specific output out of the public repository.
- For app releases, keep the Cargo version, Windows version resource, tag and README download links in sync. Follow [the build and verification guide](docs/build.md). Use the successful Windows build for the pushed commit and the existing draft attachment workflow. Verify the package and SHA-256 before publication. Documentation-only changes do not need a release.
- Publish app versions as stable GitHub Releases and mark them Latest by default. Only publish a pre-release if the maintainer requests one. The temporary pre-release flag required by the draft attachment workflow must be cleared when publishing a stable release. Verify the public latest release and the stable-only update feed.
- Verify the remote commit and CI result. For releases, also check the public download and update feed. Report the links and any checks that could not be completed.
