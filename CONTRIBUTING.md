# Contributing to KleanSys

Bug reports, ideas and pull requests are welcome.

## Report a bug

[Open an issue](https://github.com/Tarikul01/kleansys/issues/new) with:

- your distribution and version, and whether you use the `.deb` or the AppImage;
- what you did, what you expected and what happened;
- the output in the terminal drawer, if a cleanup failed.

Remove private file names before you post. If KleanSys deleted something it should have kept, say so in
the title: those bugs come first.

## Set up

Install Node.js, Rust and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then:

```sh
git clone https://github.com/Tarikul01/kleansys.git
cd kleansys
npm ci
npm run tauri dev
```

`npm run dev` alone serves only the interface, without the system features.

## Check your change

```sh
npm run typecheck
cd src-tauri
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Without Rust installed, run the last four in Docker from the project folder:

```sh
scripts/docker-build.sh bash -c 'cd src-tauri && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace'
```

## Rules for cleaning code

KleanSys deletes files, so these are not negotiable:

- Offer only data that a program can recreate. Mark anything that may hold user data `Risk::Danger`.
- Never send file paths from the interface to the backend.
- Root work must be a typed `PrivAction` that `plan` validates. Add a test that a bad request is refused.
- Test on sample files, not on your own home folder.

[Architecture](docs/ARCHITECTURE.md) explains the design and how to add a cleaner item.

## Send a pull request

Keep each pull request to one change, describe what it does and how you tested it, and add a screenshot
if the interface changes. By contributing, you agree that your work is released under the
[MIT License](LICENSE).

## Publish a release (maintainers)

1. Set the new version in `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and
   `src-tauri/helper/Cargo.toml`, and in the version badge in `README.md`.
2. Run `npm install --package-lock-only` and `scripts/docker-build.sh` to update both lock files, then
   commit and push.
3. Tag that commit and push the tag, for example:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

The [release workflow](.github/workflows/release.yml) then runs the checks, builds the `.deb` and AppImage,
and publishes them with checksums. It stops if the tag does not match the app version.
