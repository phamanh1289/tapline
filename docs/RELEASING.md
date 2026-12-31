# Publishing a version

1. Write the new version in `Cargo.toml` and in `release.json`, with a line about what changed in English and Vietnamese.
   Run `cargo build` once so that `Cargo.lock` follows. After changing dependencies, run `scripts/third-party.py`.
2. Commit and push to `main`. *Test* must be green on GitHub.
3. Push a tag with the same version:

   ```sh
   git tag v0.9.1 && git push origin v0.9.1
   ```

GitHub builds the app for both kinds of Mac and publishes it. Installed copies find it within six hours, or at once with
*About Tapline > Look for updates*. A release that turned out bad: publish a higher version. Deleting the release only
stops people who have not updated yet.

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
