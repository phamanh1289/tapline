# Publishing a version

1. Write the new version in `Cargo.toml`, and add it at the top of `release.json` with its date and what changed, in
   English and Vietnamese. People read these lines in the Updates window. Run `cargo build` once so that `Cargo.lock`
   follows. After changing dependencies, run `scripts/third-party.py`.
2. Commit and push to `main`.
3. On GitHub, open [Actions > Release](https://github.com/phamanh1289/tapline/actions/workflows/release.yml), click
   *Run workflow*, tick *Publish it to everyone when all tests pass*, and run it. Without the tick it builds and tries
   everything, and publishes nothing. Pushing a tag such as `v0.9.1` does the same as the tick.

GitHub tests the code, builds the app for both kinds of Mac, installs and starts it on both, and only then publishes it.
Installed copies find it within six hours, or at once with *Updates*. A release that turned out bad: publish a higher
version. Deleting the release only stops people who have not updated yet.

## Signed by Apple (optional)

Without it the installer works, but a zip downloaded with a browser is stopped by macOS. macOS may also ask again about
the local network after each update, because every version then looks like a new app. With an Apple Developer account, add
these secrets to the repository (*Settings > Secrets and variables > Actions*) and the next release is signed and notarized:

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE_P12` | "Developer ID Application" certificate with its key, exported as .p12, in Base64 |
| `APPLE_CERTIFICATE_PASSWORD` | Password of the .p12 file |
| `APPLE_SIGN_ID` | `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_PASSWORD` | For notarizing. The password is an app-specific one |
