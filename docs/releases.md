# Making a release

Use the package version in `Cargo.toml` as the source of truth. The CLI,
About Ridge and the macOS bundle all read it. The Claude add-on has its
own version for changes to installed hooks.

## Choose the next version

Ridge follows [Semantic Versioning](https://semver.org/). During the
`0.x` beta, use patch releases for compatible fixes and minor releases
for features or breaking changes. Call out breaking changes and migration
steps in the release notes. For example, after `v0.1.0` a fixes-only
release would be `v0.1.1` and the next feature release would be `v0.2.0`.

At `1.0.0`, the CLI, configuration format and documented integration
interfaces become stable. After that, increment the major version for
incompatible changes, the minor version for compatible features and the
patch version for compatible fixes.

## Tag the tested source

1. Update the package version in `Cargo.toml`. Run `cargo check`, verify
   that the Ridge entry in `Cargo.lock` matches and review the diff.
2. Include both files with the release changes. Once the commit is on
   `main`, check that the macOS and Linux jobs passed for that exact
   commit and complete the [beta checks](beta-checks.md).
3. On a clean checkout of that commit, fetch the published tags and
   preview the tag. Compare the printed commit with the tested one.

   ```sh
   git fetch origin --tags
   scripts/tag-release.py
   ```

4. Run `scripts/tag-release.py --create` to create an annotated tag locally.
   The helper accepts plain `major.minor.patch` releases, verifies the
   lockfile and rejects reused or lower versions. It only sees tags
   available locally.
5. Review the tag and push just that tag. Substitute the version printed
   by the helper for this example.

   ```sh
   git show --no-patch v0.1.1
   git push origin refs/tags/v0.1.1
   ```

Never move a published tag. Fix an issue in a new patch release.
Creating a tag records the source revision. Publishing a GitHub Release
with downloads and release notes is a separate step.

For a stable release, mark the published release as latest on GitHub.
Run `ridge update check` and confirm that the tag and release notes
match the intended version. Ridge reads the redirect from the repository's
public latest-release link. Only a stable `vMAJOR.MINOR.PATCH` tag in
this repository can light the update indicator. A draft or a prerelease
should never be marked as latest.

The checker only announces releases. Automatic installation will need
signed packages, signature verification and a way to recover the
previous installation before Ridge can offer it.
