# Notes for agents: build, engine upgrade, release

Read this before building, upgrading the engine or releasing. `readme.md` has the basic commands. Add here whatever cost you time, so the next agent does not repeat it.

## Rules

- Work on a branch, never on `main`.
- Commit messages hold a description only, with no authorship or co-author trailers.
- `docs/` is the public webpage. Plans and notes go in `DO-NOT-COMMIT/`.
- Never delete or overwrite build output you may need again. `scripts/release-tetron-ladybird.sh` starts with `rm -rf dist`: copy release files to `dist-keep/release-<version>/` (never committed) as soon as each platform is done. `dist/` may also be what the installed test command points at.
- Test with a throwaway profile (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` set to new empty folders). A newer engine migrates the history database, and the older version can not read it afterwards.

## Platforms and order

A release has three builds: linux-amd64, macos-arm64 and linux-arm64 (on an Apple silicon Mac with Docker through colima). The engine build takes hours from cold, so start it early and in the background, with output in a new log file that ends with the exit status:

```sh
scripts/ladybird-build.sh > ../engine-<tag>-<arch>.log 2>&1; echo ENGINE_EXIT $?
```

## Building on the Mac, over ssh

- Keep the Mac awake for the whole job (`caffeinate -ims`, started on the Mac). Otherwise it sleeps between steps and ssh times out.
- A non-interactive shell needs `PATH=/opt/homebrew/bin:$HOME/.cargo/bin:$PATH`.
- linux-arm64: the clone is on the colima VM disk. The VM used 7 CPUs and 20 GiB of memory, with about 25 GB of disk free before the build.
- Do not nest quotes through `ssh` and `colima ssh`, the remote command ends up waiting for input. Write a script and pipe it: `ssh HOST 'colima ssh -- sh -s' < script.sh`. Inside it, give long commands `</dev/null` so they do not read the rest of the script.
- Do not `git pull` in a tree while a build script from it is running.

## Engine upgrade (`ladybird.tag`)

1. Change `ladybird.tag`, then `scripts/ladybird-build.sh`. A patch in `engine-patches/` that no longer applies stops the build: redo it against the new source.
2. Expect new build dependencies (`docker/Dockerfile`). 2026.50.2 needed `libpipewire-0.3-dev` and GNU Make 4.4.
   `markdown.patch` pins comrak and ammonia in `Libraries/LibWeb/Rust/Cargo.toml` and leaves `Cargo.lock` out, because that file changes with every tag: the build adds the entries, and `ladybird-fetch.sh` drops them before it moves to another tag. Its unit tests are in `Libraries/LibWeb/Rust/src/markdown.rs`.
   The patches come off in reverse order of their names and go on in order, so one may build on another.
   `ladybird-fetch.sh` keeps a copy of each applied patch in `ladybird/.git/tetron-patches`, so a patch that changed in a commit comes off as it was applied. In a clone from before those copies (engine built before 0.16.11), put the old version there first: `git show <old commit>:engine-patches/NAME.patch`. Otherwise: `patch does not apply`.
   `missing-icu-data.patch` keeps pages working when `libicudata` is missing or damaged. After an upgrade look for new uses of `verify_icu_success` in `Libraries/LibUnicode`, and run a page with an empty `libicudata` put in the place of the real one (in a copy of the program: the helper programs do not get `LD_LIBRARY_PATH`). Also compare the output with whole data to the version before: `u_init()` fails with our whole ICU too, so it does not tell whether data is missing.
3. Expect API changes in `frontend/`. Check that it still renders text in the right place, that find in page does not dim the page, and `about:settings`.
4. Expect new helper programs and libraries: check what the release scripts include and exclude, and the `soname_map` in `packaging/deb.toml`.
5. Run the release script and `scripts/test-tetron-ladybird-deb.sh`. Look at pages with `scripts/kitty-shot.py`.

## Known build failures

- `skia`: `Command failed: None gen` (linux-arm64). `ladybird/Meta/CMake/vcpkg/user-variables.cmake` held `set(GN None)`, left by an earlier build in the same tree. CMake takes `None` as a path, and the dependencies are built before the file is written again. `scripts/ladybird-build.sh` now drops that line, and `engine-patches/gn-not-found-arm64.patch` stops it being written.
- Rust: `could not rename 'component' file ... Directory not empty`, or `the 'cargo' binary ... is not applicable`. Parallel cargo calls installed the new toolchain at the same time. `scripts/ladybird-build.sh` now installs it first. If it is already broken: `scripts/docker-shell.sh rustup toolchain uninstall <channel>` and build again.
- `libvpx`: `invalid --jobserver-auth`. Needs GNU Make 4.4 (built in `docker/Dockerfile`).

## Release

1. Version is in `ui/Cargo.toml`.
2. Linux (each arch): `scripts/release-tetron-ladybird.sh`, then `scripts/test-tetron-ladybird-deb.sh`. Needs `../tetron-packaging`.
3. macOS: `scripts/release-tetron-ladybird-macos.sh`.
4. Collect all files in `dist-keep/release-<version>/` and check every `.sha256`.
5. Pull request, rebase merge, tag `v<version>`, `gh release create` with 10 files (two `.deb`, two `.zip`, one `.tar.gz`, each with its `.sha256`).
6. Download the release files again and check the sums.
7. `gh workflow run Publish -R tetronos/apt`.
8. Release notes say what the user notices, including anything that stops them going back a version.
